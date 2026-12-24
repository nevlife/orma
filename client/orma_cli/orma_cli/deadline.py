"""Early deadline miss detection for chains (design 20.14), after Toba, Baruah and Azumi, "Enhancing
Deadline Miss Early Detection for DAG Tasks with Variable Probabilistic Thresholds" (ACM TECS 2026),
on the chain steps of `orma analyze` (analysis/chains.csv). Stage k runs from the publish on
topics[k] to the publish on topics[k + 1]; its time holds the transport, the wait and the run. An
instance that never reached a topic is a miss; with `overdue` (design 20.22) the first stage it did
not start alarms when its constraint passes. With `joint` the stages that several chains share before
they split are judged together, after equation 11 of Toba and Azumi, "Deadline Miss Early Detection
Method for DAG Tasks Considering Variable Execution Time" (ECRTS 2024)."""

import csv
import json
from bisect import bisect_right
from fractions import Fraction
from itertools import accumulate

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


def rests(hists):
    """Per stage, the distribution of the time from its start to the chain's end."""
    rest, left = {0: 1}, []
    for h in reversed(hists):
        rest = convolve(h, rest)
        left.append(rest)
    left.reverse()
    return left


def constraints(deadline_ns, bin_ns, hists, ths):
    """Per stage, the latest start after the source's publish at which the stages left meet the
    deadline with the stage's threshold: the largest plaxity whose plaxity-cdf reaches it (eqs. 8
    to 10, section 5.3), which is the deadline less that quantile of the time left."""
    return [deadline_ns - quantile(r, th) * bin_ns for r, th in zip(rests(hists), ths)]


def shared(chains):
    """Per chain and stage k, the chains in the same mode with the same topics up to topics[k]
    that go on from there: the same start, and the paths it splits into at or after it."""
    return [
        [
            [
                d
                for d, o in enumerate(chains)
                if o["mode"] == c["mode"]
                and o["topics"][: k + 1] == c["topics"][: k + 1]
                and len(o["topics"]) > k + 1
            ]
            for k in range(len(c["topics"]) - 1)
        ]
        for c in chains
    ]


def joint_constraint(bin_ns, ends, th):
    """The latest start at which the product over `ends`, each (deadline, distribution of the time
    left), of the probability that the time left meets its deadline reaches `th`: equation 11, the
    paths taken as independent. The product falls only where one factor does, at a deadline less a
    bin of its distribution; at the earliest of these every factor is 1."""
    paths = []
    for d, r in ends:
        bins = sorted(r)
        paths.append((d, bins, list(accumulate(r[b] for b in bins))))
    for t in sorted({d - b * bin_ns for d, bins, _ in paths for b in bins}, reverse=True):
        p = Fraction(1)
        for d, bins, cum in paths:
            i = bisect_right(bins, (d - t) // bin_ns)
            p *= Fraction(cum[i - 1] if i else 0, cum[-1])
        if p >= th:
            return t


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


def model(chains, deadlines_ns, rows, bin_ns, policy, joint=False):
    """Per chain, from `rows`, its complete instances, the stage histograms, the thresholds and the
    constraints. With `joint` a stage that other chains share (`shared`) takes the largest of their
    thresholds, so that its constraint is no later than any of theirs alone, and the joint one."""
    hists = [[histogram(s, bin_ns) for s in zip(*(stage_times(r) for r in rs))] for rs in rows]
    ths = [thresholds(policy, h) for h in hists]
    left = [rests(h) for h in hists]
    limits = [
        [d - quantile(r, th) * bin_ns for r, th in zip(rs, t)]
        for d, rs, t in zip(deadlines_ns, left, ths)
    ]
    if not joint:
        return hists, ths, limits
    paths = [(c["mode"], c["topics"]) for c in chains]
    for i, p in enumerate(paths):
        if p in paths[:i]:
            raise ValueError(
                f"chains {chains[paths.index(p)]['name']} and {chains[i]['name']} are one path"
            )
    out_ths, out_limits = [list(t) for t in ths], [list(x) for x in limits]
    for c, groups in enumerate(shared(chains)):
        for k, group in enumerate(groups):
            if len(group) > 1:
                th = max(ths[d][k] for d in group)
                ends = [(deadlines_ns[d], left[d][k]) for d in group]
                out_ths[c][k], out_limits[c][k] = th, joint_constraint(bin_ns, ends, th)
    return hists, out_ths, out_limits


def load(path, chain, deadline_ns):
    """The complete instances and the incomplete ones, as `(source time, steps)`. An incomplete
    instance whose deadline comes after the file's last publish is left out: the recording may
    have ended before it could go on."""
    stages = len(chain["topics"]) - 1
    found = read_instances(path, chain["name"], chain["mode"], stages)
    complete = [(t, s) for t, s in found.items() if None not in s]
    if not complete:
        raise ValueError(f"{path}: chain {chain['name']} has no complete instance")
    end = max(t + max([ns for ns in s if ns is not None], default=0) for t, s in found.items())
    incomplete = [(t, s) for t, s in found.items() if None in s and t + deadline_ns <= end]
    return complete, incomplete


def build(args):
    """`orma deadline build`: the constraints from every complete instance, as a chains file for
    `orma record --chain-file`. With `--joint`, `joint` in the file, the stages that several of the
    chains share are judged together (`model`)."""
    policy = parse_threshold(args.threshold)
    chains, deadlines = args.chains, args.deadlines_ns
    loaded = [load(args.csv, c, d) for c, d in zip(chains, deadlines)]
    rows = [[s for _, s in complete] for complete, _ in loaded]
    hists, ths, limits = model(chains, deadlines, rows, args.bin_ns, policy, args.joint)
    alone = model(chains, deadlines, rows, args.bin_ns, policy)[2] if args.joint else None
    written = []
    for chain, deadline_ns, lim in zip(chains, deadlines, limits):
        deadline = {"deadline_ns": deadline_ns, "constraints_ns": lim}
        deadline["overdue"] = not args.no_overdue
        written.append(dict(chain, deadline=deadline))
    counts = [len(r) for r in rows]
    ths_out = [[float(t) for t in th] for th in ths]
    one = len(chains) == 1
    out = {
        "chains": written,
        "threshold": args.threshold,
        "bin_ns": args.bin_ns,
        "instances": counts[0] if one else counts,
        "thresholds": ths_out[0] if one else ths_out,
    }
    if args.joint:
        out["joint"] = True
    with open(args.output, "w") as f:
        json.dump(out, f, indent=2)
        f.write("\n")
    groups = shared(chains)
    for c, (chain, (_, incomplete)) in enumerate(zip(written, loaded)):
        topics = chain["topics"]
        share = len(incomplete) / (counts[c] + len(incomplete))
        print(
            f"{chain['name']}: {counts[c]} complete instances, "
            f"{len(incomplete)} incomplete ({share:.1%}) left out"
        )
        head = f"{'stage':>5} {'n':>7} {'mean ms':>9} {'max ms':>9} {'threshold':>9} {'start by ms':>11}"
        print(head + (f" {'per-path ms':>11}" if alone else "") + "  topics")
        for k, (h, th, limit) in enumerate(zip(hists[c], ths[c], limits[c])):
            top = max(h) * args.bin_ns
            avg = float(mean(h)) * args.bin_ns
            row = f"{k:>5} {sum(h.values()):>7} {ms(avg):>9} {ms(top):>9} {float(th):>9.4f} {ms(limit):>11}"
            if not alone:
                print(f"{row}  {topics[k]} -> {topics[k + 1]}")
                continue
            others = [chains[d]["name"] for d in groups[c][k] if d != c]
            with_others = f", joint with {', '.join(others)}" if others else ""
            print(f"{row} {ms(alone[c][k]):>11}  {topics[k]} -> {topics[k + 1]}{with_others}")
        if share > INCOMPLETE_WARN and not args.no_overdue:
            print(
                f"warning: {share:.1%} of the instances did not reach the last topic, and with "
                f"overdue each of them alarms or misses; if the chain is not meant to go on from every "
                f"publish of {topics[0]}, give --no-overdue or a source topic it does go on from"
            )
    print(f"wrote {args.output}")
    return 0


def evaluate_sources(sources, deadlines_ns, limits):
    """`evaluate` per source of chains that share their first topic, given as the steps of each: a
    miss when one of them misses, an alarm at the first of their alarms. A true alarm's lead is to
    the first time a check at the ends sees a miss, a late end or the deadline of a missing one."""
    out = {"tp": 0, "fp": 0, "tn": 0, "fn": 0, "leads": [], "after": 0}
    for runs in sources:
        missed = [
            (d if s[-1] is None else s[-1], d)
            for s, d in zip(runs, deadlines_ns)
            if s[-1] is None or s[-1] > d
        ]
        alarms = [a[1] for a in map(first_alarm, runs, limits) if a]
        out[("tp" if missed else "fp") if alarms else ("fn" if missed else "tn")] += 1
        if alarms and missed:
            out["leads"].append(min(seen for seen, _ in missed) - min(alarms))
            out["after"] += min(alarms) > min(d for _, d in missed)
    return out


def read_limits(path):
    """The chains, deadlines, label and constraints of a `build` file. One without `joint`, as
    before it, holds constraints per path."""
    try:
        with open(path) as f:
            spec = json.load(f)
        chains = [{k: c[k] for k in ("name", "topics", "mode")} for c in spec["chains"]]
        deadlines = [c["deadline"]["deadline_ns"] for c in spec["chains"]]
        limits = [c["deadline"]["constraints_ns"] for c in spec["chains"]]
        label = spec["threshold"] + (" joint" if spec.get("joint") else "")
    except (OSError, KeyError, TypeError) as e:
        raise ValueError(f"{path}: not a file of orma deadline build: {e!r}") from None
    for c, x in zip(chains, limits):
        if len(x) != len(c["topics"]) - 1:
            raise ValueError(f"{path}: chain {c['name']} has {len(x)} constraints")
    return chains, deadlines, label, limits


HEADS = ("TP", "FP", "TN", "FN", "acc", "prec", "recall", "F", "lead p50", "lead min", "after D")


def cells(r):
    leads = sorted(r["leads"])
    out = [r["tp"], r["fp"], r["tn"], r["fn"]]
    out += ["-" if m is None else f"{m:.3f}" for m in metrics(r)]
    out += [ms(leads[(len(leads) - 1) // 2]), ms(leads[0])] if leads else ["-", "-"]
    return out + [r["after"]]


def evaluation(args):
    """`orma deadline eval`: per chain, build on the first `--train` share of its complete instances
    and check the rest, once per threshold and with `--joint` once more judged together; or check
    them all with the constraints of a `build` file, `--limits`. Chains in one mode that share their
    first topic are checked by source too."""
    if args.limits:
        chains, deadlines, label, limits = read_limits(args.limits)
        variants = [(label, limits)]
    else:
        chains, deadlines = args.chains, args.deadlines_ns
        policies = [(text, parse_threshold(text)) for text in args.thresholds]
    loaded = [load(args.csv, c, d) for c, d in zip(chains, deadlines)]
    cuts = [0] * len(chains) if args.limits else [int(len(x) * args.train) for x, _ in loaded]
    if not args.limits:
        for (complete, _), cut in zip(loaded, cuts):
            if not 0 < cut < len(complete):
                raise ValueError(
                    f"--train {args.train} leaves no instance on one side of {len(complete)}"
                )
        train = [[s for _, s in complete[:cut]] for (complete, _), cut in zip(loaded, cuts)]
        variants = []
        for text, policy in policies:
            variants.append((text, model(chains, deadlines, train, args.bin_ns, policy)[2]))
            if args.joint:
                limits = model(chains, deadlines, train, args.bin_ns, policy, True)[2]
                variants.append((f"{text} joint", limits))
    width = max([14] + [len(text) for text, _ in variants])
    checked = []
    for c, (chain, deadline_ns) in enumerate(zip(chains, deadlines)):
        complete, incomplete = loaded[c]
        cut = cuts[c]
        test = [s for _, s in complete[cut:]]
        # The incomplete ones in the span the complete ones are checked in.
        later = [(t, s) for t, s in incomplete if not cut or t > complete[cut - 1][0]]
        checked.append(dict(complete[cut:] + later))
        misses = sum(1 for s in test if s[-1] > deadline_ns)
        name, mode = chain["name"], chain["mode"]
        if args.limits:
            print(f"{name} ({mode}): {len(complete)} complete instances, limits of {args.limits}")
        else:
            print(f"{name} ({mode}): {len(complete)} complete instances, built on the first {cut}")
        print(f"checked on {len(test)}: {misses} end after the {ms(deadline_ns)} ms deadline")
        span = f", {len(later)} of them after the first {cut}" if cut else ""
        print(f"{len(incomplete)} incomplete instances{span}: misses, checked apart below")
        print(
            f"{'threshold':<{width}} {' '.join(f'{h:>8}' for h in HEADS)}  start by ms; first alarms"
        )
        for text, limits in variants:
            r = evaluate(test, deadline_ns, limits[c])
            limits_ms = " ".join(ms(x) for x in limits[c])
            row = " ".join(f"{x:>8}" for x in cells(r))
            print(f"{text:<{width}} {row}  {limits_ms}; {r['stages']}")
        if not later:
            continue
        print("incomplete: an alarm (overdue where a stage did not start) is a TP, none a FN")
        heads = ("TP", "FN", "recall", "ahead p50", "ahead min")
        print(f"{'threshold':<{width}} {' '.join(f'{h:>9}' for h in heads)}  first alarms")
        for text, limits in variants:
            r = evaluate([s for _, s in later], deadline_ns, limits[c])
            ahead = sorted(r["ahead"])
            row = [r["tp"], r["fn"], f"{r['tp'] / len(later):.3f}"]
            row += [ms(ahead[(len(ahead) - 1) // 2]), ms(ahead[0])] if ahead else ["-", "-"]
            print(f"{text:<{width}} {' '.join(f'{x:>9}' for x in row)}  {r['stages']}")
    trees = {}
    for c, chain in enumerate(chains):
        trees.setdefault((chain["mode"], chain["topics"][0]), []).append(c)
    for (_, topic), group in trees.items():
        if len(group) < 2:
            continue
        times = sorted(set.intersection(*(set(checked[c]) for c in group)))
        names = ", ".join(chains[c]["name"] for c in group)
        print(
            f"by source of {topic} ({names}), {len(times)} checked in all: a miss when one of them "
            f"misses or does not end, an alarm at the first of theirs"
        )
        print(f"{'threshold':<{width}} {' '.join(f'{h:>8}' for h in HEADS)}")
        sources = [[checked[c][t] for c in group] for t in times]
        for text, limits in variants:
            r = evaluate_sources(sources, [deadlines[c] for c in group], [limits[c] for c in group])
            print(f"{text:<{width}} {' '.join(f'{x:>8}' for x in cells(r))}")
    return 0
