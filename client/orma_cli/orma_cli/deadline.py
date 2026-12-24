"""Early deadline miss detection for chains (design 20.14), after Toba, Baruah and Azumi, "Enhancing
Deadline Miss Early Detection for DAG Tasks with Variable Probabilistic Thresholds" (ACM TECS 2026),
on the chain steps of `orma analyze` (analysis/chains.csv). Stage k runs from the publish on
topics[k] to the publish on topics[k + 1]; its time holds the transport, the wait and the run. An
instance that never reached a topic is a miss; with `overdue` (design 20.22) the first stage it did
not start alarms when its constraint passes."""

import csv
import json
from fractions import Fraction

WEIGHTS = ("job", "time")
# Above this share of incomplete instances an overdue chain alarms often for frames that are not
# meant to go on, such as a fast source that a slower stage samples.
INCOMPLETE_WARN = 0.05


def parse_threshold(text):
    """`TH`, one threshold on every stage, or `MIN-MAX:job` or `MIN-MAX:time`, the thresholds that
    rise with the remaining workload (equations 13 to 18), as (min, max, weight or None)."""
    spec, colon, weight = text.partition(":")
    lo, dash, hi = spec.partition("-")
    try:
        lo = Fraction(lo)
        hi = Fraction(hi) if dash else lo
    except (ValueError, ZeroDivisionError):
        lo = hi = None
    variable = bool(dash) and weight in WEIGHTS
    fixed = not dash and not colon
    if lo is None or not (variable or fixed) or not 0 < lo <= hi <= 1 or (variable and lo == hi):
        raise ValueError(
            f"threshold {text!r}: give TH or MIN-MAX:job or MIN-MAX:time, 0 < MIN < MAX <= 1"
        )
    return lo, hi, weight or None


def read_instances(path, name, mode, stages):
    """Per source publish of chain `name`, by the source's time, each step's latency from it in ns
    or None when it did not come. A lineage step that came more than once keeps the earliest. Step
    0 is the source's own publish; files from before it have none, and an instance that reached no
    later topic is not there."""
    found = {}
    with open(path, newline="") as f:
        for row in csv.DictReader(f):
            if row["chain"] != name:
                continue
            if row["mode"] != mode:
                raise ValueError(f"{path}: chain {name} is {row['mode']} there, not {mode}")
            step = int(row["step"])
            if not 0 <= step <= stages:
                raise ValueError(f"{path}: chain {name} has step {step}; the chain has {stages}")
            steps = found.setdefault(int(row["t_source_ns"]), [None] * stages)
            if step == 0:
                continue
            ns = int(row["latency_ns"])
            if steps[step - 1] is None or ns < steps[step - 1]:
                steps[step - 1] = ns
    return dict(sorted(found.items()))


def stage_times(steps):
    return [b - a for a, b in zip([0] + steps[:-1], steps)]


def histogram(samples, bin_ns):
    """Counts by bin. A time in ((b - 1) * bin, b * bin] goes to bin b, the upper end, as the
    paper's intervals do (section 2.2); a zero time goes to bin 1."""
    counts = {}
    for ns in samples:
        b = max(1, -(-ns // bin_ns))
        counts[b] = counts.get(b, 0) + 1
    return counts


def convolve(a, b):
    """Equation 1 on counts: the time of two stages taken as independent."""
    out = {}
    for x, n in a.items():
        for y, m in b.items():
            out[x + y] = out.get(x + y, 0) + n * m
    return out


def quantile(counts, th):
    """The smallest bin whose cumulative count reaches `th` of the total. Integer counts and a
    Fraction keep it exact, so `th` 1 gives the largest bin."""
    need = th * sum(counts.values())
    cum = 0
    for b in sorted(counts):
        cum += counts[b]
        if cum >= need:
            return b


def mean(counts):
    return Fraction(sum(b * n for b, n in counts.items()), sum(counts.values()))


def thresholds(policy, hists):
    """Each stage's threshold. A variable one starts at MIN on the entry stage (eq. 15) and closes
    w_k / rem_k of what remains to MAX at stage k (eq. 18 with w_k = 1; eq. 17 for rem), so the
    exit stage gets MAX (eq. 16). A chain of one stage gets MAX."""
    lo, hi, weight = policy
    if weight is None:
        return [lo] * len(hists)
    w = [Fraction(1) if weight == "job" else mean(h) for h in hists]
    rem = [sum(w[k:]) for k in range(len(w))]
    out = [lo]
    for k in range(1, len(w)):
        out.append(out[-1] + (hi - out[-1]) * w[k] / rem[k])
    return out if len(w) > 1 else [hi]


def constraints(deadline_ns, bin_ns, hists, ths):
    """Per stage, the latest start after the source's publish at which the stages left meet the
    deadline with the stage's threshold: the largest plaxity whose plaxity-cdf reaches it (eqs. 8
    to 10, section 5.3), which is the deadline less that quantile of the time left."""
    rest, left = {0: 1}, []
    for h in reversed(hists):
        rest = convolve(h, rest)
        left.append(rest)
    left.reverse()
    return [deadline_ns - quantile(r, th) * bin_ns for r, th in zip(left, ths)]


def first_alarm(steps, limits):
    """The first stage whose start came after its constraint, and that start, or None. A start
    that never came is overdue: its alarm is at the first time after the constraint (0 below 0),
    as orma-collectd raises it."""
    for k, (start, limit) in enumerate(zip([0] + steps[:-1], limits)):
        if start is None:
            return k, max(limit, 0) + 1
        if start > limit:
            return k, start
    return None


def evaluate(instances, deadline_ns, limits):
    """TP, FP, TN, FN (section 5.2), the stage each alarm came at, and per true alarm its lead
    before the chain's end, where a check at the end would see the miss, and whether it came after
    the deadline had passed. An instance without an end is a miss; its true alarm's lead is to the
    deadline instead, in `ahead`."""
    out = {"tp": 0, "fp": 0, "tn": 0, "fn": 0, "leads": [], "ahead": [], "after": 0}
    out["stages"] = [0] * len(limits)
    for steps in instances:
        end = steps[-1]
        miss = end is None or end > deadline_ns
        alarm = first_alarm(steps, limits)
        out[("tp" if miss else "fp") if alarm else ("fn" if miss else "tn")] += 1
        if alarm:
            out["stages"][alarm[0]] += 1
            if miss:
                lead = ("leads", end) if end is not None else ("ahead", deadline_ns)
                out[lead[0]].append(lead[1] - alarm[1])
                out["after"] += alarm[1] > deadline_ns
    return out


def metrics(r):
    """Accuracy, precision, recall, F-measure (equations 19 to 22); None with a zero divisor."""

    def ratio(a, b):
        return a / b if b else None

    precision = ratio(r["tp"], r["tp"] + r["fp"])
    recall = ratio(r["tp"], r["tp"] + r["fn"])
    total = r["tp"] + r["fp"] + r["tn"] + r["fn"]
    f = None if not precision or not recall else 2 * precision * recall / (precision + recall)
    return ratio(r["tp"] + r["tn"], total), precision, recall, f


def ms(ns):
    return f"{ns / 1e6:.3f}"


def model(rows, deadline_ns, bin_ns, policy):
    hists = [histogram(s, bin_ns) for s in zip(*(stage_times(r) for r in rows))]
    ths = thresholds(policy, hists)
    return hists, ths, constraints(deadline_ns, bin_ns, hists, ths)


def load(args):
    """The complete instances and the incomplete ones, as `(source time, steps)`. An incomplete
    instance whose deadline comes after the file's last publish is left out: the recording may
    have ended before it could go on."""
    chain = args.chain
    stages = len(chain["topics"]) - 1
    found = read_instances(args.csv, chain["name"], chain["mode"], stages)
    complete = [(t, s) for t, s in found.items() if None not in s]
    if not complete:
        raise ValueError(f"{args.csv}: chain {chain['name']} has no complete instance")
    end = max(t + max([ns for ns in s if ns is not None], default=0) for t, s in found.items())
    incomplete = [(t, s) for t, s in found.items() if None in s and t + args.deadline_ns <= end]
    return complete, incomplete


def build(args):
    """`orma deadline build`: the constraints from every complete instance, as a chains file for
    `orma record --chain-file`."""
    complete, incomplete = load(args)
    policy = parse_threshold(args.threshold)
    rows = [s for _, s in complete]
    hists, ths, limits = model(rows, args.deadline_ns, args.bin_ns, policy)
    deadline = {"deadline_ns": args.deadline_ns, "constraints_ns": limits}
    deadline["overdue"] = not args.no_overdue
    chain = dict(args.chain, deadline=deadline)
    out = {
        "chains": [chain],
        "threshold": args.threshold,
        "bin_ns": args.bin_ns,
        "instances": len(complete),
        "thresholds": [float(t) for t in ths],
    }
    with open(args.output, "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    topics = chain["topics"]
    share = len(incomplete) / (len(complete) + len(incomplete))
    print(
        f"{chain['name']}: {len(complete)} complete instances, "
        f"{len(incomplete)} incomplete ({share:.1%}) left out"
    )
    print(
        f"{'stage':>5} {'n':>7} {'mean ms':>9} {'max ms':>9} {'threshold':>9} {'start by ms':>11}  topics"
    )
    for k, (h, th, limit) in enumerate(zip(hists, ths, limits)):
        top = max(h) * args.bin_ns
        avg = float(mean(h)) * args.bin_ns
        row = f"{k:>5} {sum(h.values()):>7} {ms(avg):>9} {ms(top):>9} {float(th):>9.4f} {ms(limit):>11}"
        print(f"{row}  {topics[k]} -> {topics[k + 1]}")
    if share > INCOMPLETE_WARN and not args.no_overdue:
        print(
            f"warning: {share:.1%} of the instances did not reach the last topic, and with "
            f"overdue each of them alarms or misses; if the chain is not meant to go on from every "
            f"publish of {topics[0]}, give --no-overdue or a source topic it does go on from"
        )
    print(f"wrote {args.output}")
    return 0


def evaluation(args):
    """`orma deadline eval`: build on the first `--train` share of the complete instances and
    check the rest, once per threshold."""
    policies = [(text, parse_threshold(text)) for text in args.thresholds]
    complete, incomplete = load(args)
    cut = int(len(complete) * args.train)
    if not 0 < cut < len(complete):
        raise ValueError(f"--train {args.train} leaves no instance on one side of {len(complete)}")
    train, test = [s for _, s in complete[:cut]], [s for _, s in complete[cut:]]
    # The incomplete ones in the span the complete ones are checked in.
    later = [s for t, s in incomplete if t > complete[cut - 1][0]]
    misses = sum(1 for s in test if s[-1] > args.deadline_ns)
    name, mode = args.chain["name"], args.chain["mode"]
    print(f"{name} ({mode}): {len(complete)} complete instances, built on the first {cut}")
    print(f"checked on {len(test)}: {misses} end after the {ms(args.deadline_ns)} ms deadline")
    print(
        f"{len(incomplete)} incomplete instances, {len(later)} of them after the first {cut}: "
        f"misses, checked apart below"
    )
    heads = (
        "TP",
        "FP",
        "TN",
        "FN",
        "acc",
        "prec",
        "recall",
        "F",
        "lead p50",
        "lead min",
        "after D",
    )
    print(f"{'threshold':<14} {' '.join(f'{h:>8}' for h in heads)}  start by ms; first alarms")
    for text, policy in policies:
        _, _, limits = model(train, args.deadline_ns, args.bin_ns, policy)
        r = evaluate(test, args.deadline_ns, limits)
        leads = sorted(r["leads"])
        cells = [r["tp"], r["fp"], r["tn"], r["fn"]]
        cells += ["-" if m is None else f"{m:.3f}" for m in metrics(r)]
        cells += [ms(leads[(len(leads) - 1) // 2]), ms(leads[0])] if leads else ["-", "-"]
        cells.append(r["after"])
        limits_ms = " ".join(ms(x) for x in limits)
        print(f"{text:<14} {' '.join(f'{c:>8}' for c in cells)}  {limits_ms}; {r['stages']}")
    if not later:
        return 0
    print("incomplete: an alarm (overdue where a stage did not start) is a TP, none a FN")
    heads = ("TP", "FN", "recall", "ahead p50", "ahead min")
    print(f"{'threshold':<14} {' '.join(f'{h:>9}' for h in heads)}  first alarms")
    for text, policy in policies:
        _, _, limits = model(train, args.deadline_ns, args.bin_ns, policy)
        r = evaluate(later, args.deadline_ns, limits)
        ahead = sorted(r["ahead"])
        cells = [r["tp"], r["fn"], f"{r['tp'] / len(later):.3f}"]
        cells += [ms(ahead[(len(ahead) - 1) // 2]), ms(ahead[0])] if ahead else ["-", "-"]
        print(f"{text:<14} {' '.join(f'{c:>9}' for c in cells)}  {r['stages']}")
    return 0
