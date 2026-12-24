"""`orma deadline`: the convolution, thresholds and constraints worked by hand, threshold 1 as the
worst case, the instances read from chains.csv, the outcome counts, the two commands, and chains
that split judged together against a brute-force count."""

import itertools
import json
import random
from fractions import Fraction

import pytest
from conftest import HERE, ORMA
from orma_cli import deadline
from orma_cli.cli import main

MS = 1_000_000
CHAIN = "c=/a,/b,/c:first"


@pytest.mark.parametrize(
    "text, policy",
    [
        ("1.0", (1, 1, None)),
        ("0.95", (Fraction(19, 20), Fraction(19, 20), None)),
        ("0.8-1.0:job", (Fraction(4, 5), 1, "job")),
        ("0.7-0.9:time", (Fraction(7, 10), Fraction(9, 10), "time")),
    ],
)
def test_thresholds_parse(text, policy):
    assert deadline.parse_threshold(text) == policy


@pytest.mark.parametrize(
    "text",
    ["0", "1.1", "x", "", "0.8-1.0", "0.8:job", "0.8-1.0:mean", "0.9-0.8:job", "0.8-0.8:time"],
)
def test_bad_thresholds_are_refused(text):
    with pytest.raises(ValueError, match="threshold"):
        deadline.parse_threshold(text)


def test_times_go_to_the_upper_end_of_their_bin():
    assert deadline.histogram([0, 1, 1000, 1001, 2000], 1000) == {1: 3, 2: 2}


def test_two_stages_by_hand():
    """Stage 0 is 1 or 2 ms, stage 1 is 1 ms three times in four and 3 ms once. Together: 2 and
    3 ms 3/8 each, 4 and 5 ms 1/8 each, so P(<= 4 ms) = 7/8. Deadline 10 ms."""
    s0 = deadline.histogram([1 * MS, 2 * MS], MS)
    s1 = deadline.histogram([1 * MS, 1 * MS, 1 * MS, 3 * MS], MS)
    assert deadline.convolve(s0, s1) == {2: 3, 3: 3, 4: 1, 5: 1}
    hists = [s0, s1]
    at = Fraction(4, 5)
    assert deadline.constraints(10 * MS, MS, hists, [at, at]) == [6 * MS, 7 * MS]
    at = Fraction(3, 4)
    assert deadline.constraints(10 * MS, MS, hists, [at, at]) == [7 * MS, 9 * MS]
    assert deadline.constraints(10 * MS, MS, hists, [1, 1]) == [5 * MS, 7 * MS]


def test_threshold_one_is_the_deadline_less_the_sum_of_the_worst_times():
    bin_ns = 100_000
    samples = [
        [130_000, 920_000, 410_000, 2_000_000],
        [55_000, 3_100_000, 700_000],
        [10_000, 10_000, 4_440_000, 260_000, 90_000],
    ]
    hists = [deadline.histogram(s, bin_ns) for s in samples]
    worst = [-(-max(s) // bin_ns) * bin_ns for s in samples]
    limits = deadline.constraints(20 * MS, bin_ns, hists, [Fraction(1)] * 3)
    assert limits == [20 * MS - sum(worst[k:]) for k in range(3)]
    looser = deadline.constraints(20 * MS, bin_ns, hists, [Fraction(9, 10)] * 3)
    assert all(a >= b for a, b in zip(looser, limits))


def test_variable_thresholds_rise_with_the_remaining_workload():
    hists = [{1: 1}, {2: 1}, {3: 1}]
    job = deadline.parse_threshold("0.7-1.0:job")
    assert deadline.thresholds(job, hists) == [Fraction(7, 10), Fraction(17, 20), 1]
    time = deadline.parse_threshold("0.7-1.0:time")
    assert deadline.thresholds(time, hists) == [Fraction(7, 10), Fraction(41, 50), 1]
    assert deadline.thresholds(deadline.parse_threshold("0.9"), hists) == [Fraction(9, 10)] * 3
    assert deadline.thresholds(job, hists[:1]) == [1]


def write_csv(path, rows):
    lines = ["chain,mode,step,topic,t_source_ns,latency_ns"]
    lines += [f"{c},{m},{k},topic:ros:/t{k},{t},{ns}" for c, m, k, t, ns in rows]
    path.write_text("\n".join(lines) + "\n")


def test_instances_keep_the_earliest_step_and_mark_the_missing(tmp_path):
    path = tmp_path / "chains.csv"
    rows = [("c", "lineage", 1, 200, 5), ("c", "lineage", 1, 200, 3), ("c", "lineage", 2, 200, 9)]
    rows += [("c", "lineage", 1, 100, 4), ("other", "first", 7, 100, 1)]
    # A source that went no further, and the source rows of the others.
    rows += [("c", "lineage", 0, 300, 0), ("c", "lineage", 0, 200, 0)]
    write_csv(path, rows)
    want = {100: [4, None], 200: [3, 9], 300: [None, None]}
    assert deadline.read_instances(path, "c", "lineage", 2) == want
    assert list(deadline.read_instances(path, "c", "lineage", 2)) == [100, 200, 300]
    with pytest.raises(ValueError, match="is lineage there, not first"):
        deadline.read_instances(path, "c", "first", 2)
    with pytest.raises(ValueError, match="has step 2; the chain has 1"):
        deadline.read_instances(path, "c", "lineage", 1)


def test_outcomes_count_the_first_alarm():
    limits = [0, 6, 9]
    instances = [
        [7, 10, 12],  # stage 1 starts at 7, late, ends late: TP 5 ms before its end
        [7, 8, 9],  # stage 1 late, ends on time: FP
        [2, 10, 11],  # stage 2 starts at 10, late, ends late: TP 1 ms before its end
        [1, 2, 11],  # no alarm, late: FN
        [1, 2, 3],  # TN
    ]
    r = deadline.evaluate(instances, 10, limits)
    assert (r["tp"], r["fp"], r["tn"], r["fn"]) == (2, 1, 1, 1)
    assert (r["stages"], r["leads"], r["after"]) == ([0, 2, 1], [5, 1], 0)
    assert deadline.metrics(r) == (3 / 5, 2 / 3, 2 / 3, pytest.approx(2 / 3))
    never = deadline.evaluate([[1, 2, 3]], 10, limits)
    assert deadline.metrics(never) == (1.0, None, None, None)
    late = deadline.evaluate([[5, 12, 13]], 10, [0, 20, 11])
    assert (late["tp"], late["after"], late["leads"]) == (1, 1, [1])


def test_an_instance_without_an_end_is_a_miss_an_overdue_alarm_finds():
    limits = [0, 6, 9]
    instances = [
        [2, None, None],  # stage 2 never starts: overdue at 9 ms + 1 ns, 1 ns before the deadline
        [None, None, None],  # stage 1 never starts: overdue at 6 ms + 1 ns
        [7, None, None],  # stage 1 starts late: an alarm at the start
        [2, 6, None],  # every stage starts in time, no end: FN
        [2, 9, 10],  # starts on their limits, ends on the deadline: TN
    ]
    instances = [[x and x * MS for x in s] for s in instances]
    r = deadline.evaluate(instances, 10 * MS, [x * MS for x in limits])
    assert (r["tp"], r["fp"], r["tn"], r["fn"]) == (3, 0, 1, 1)
    assert r["stages"] == [0, 2, 1]
    assert (r["leads"], sorted(r["ahead"])) == ([], [MS - 1, 3 * MS, 4 * MS - 1])
    # Below a constraint of 0 the alarm is 1 ns after the source.
    assert deadline.first_alarm([None, None], [0, -5]) == (1, 1)


def test_the_evaluation_agrees_with_the_live_alarms():
    """The verdicts orma-collectd's tests/model.rs holds the live check to."""
    path = ORMA / "daemon" / "orma_collectd" / "tests" / "early_miss.json"
    for case in json.loads(path.read_text()):
        for instance in case["instances"]:
            r = deadline.evaluate(
                [instance["steps_ns"]], case["deadline_ns"], case["constraints_ns"]
            )
            first = next((k for k, n in enumerate(r["stages"]) if n), None)
            assert first == instance["first_alarm"], instance
            assert r["tp"] + r["fn"] == instance["miss"], instance


def chains_csv(tmp_path, dropped=0):
    """Twenty instances of 1+1 ms, then twenty of 1+4 ms that end after a 4 ms deadline; one more
    reached stage 1 only, already 6 ms after its source; `dropped` more reached nothing."""
    rows = []
    for i in range(40):
        second = 1 if i < 20 else 4
        rows += [("c", "first", 0, i * 100, 0), ("c", "first", 1, i * 100, MS)]
        rows.append(("c", "first", 2, i * 100, (1 + second) * MS))
    rows.append(("c", "first", 1, 9999, 6 * MS))
    rows += [("c", "first", 0, 5000 + i, 0) for i in range(dropped)]
    # A source at the end of the file, whose deadline the recording did not reach.
    rows.append(("c", "first", 0, 7 * MS, 0))
    path = tmp_path / "chains.csv"
    write_csv(path, rows)
    return path


def test_build_writes_a_chains_file(tmp_path, capsys):
    out = tmp_path / "c.json"
    argv = ["deadline", "build", str(chains_csv(tmp_path)), "--chain", CHAIN, "--deadline-ms", "4"]
    assert main(argv + ["--bin-us", "1000", "--threshold", "0.5", "-o", str(out)]) == 0
    written = json.loads(out.read_text())
    chain = written["chains"][0]
    assert chain["topics"] == ["/a", "/b", "/c"] and chain["mode"] == "first"
    want = {"deadline_ns": 4 * MS, "constraints_ns": [2 * MS, 3 * MS], "overdue": True}
    assert chain["deadline"] == want
    assert (written["instances"], written["thresholds"]) == (40, [0.5, 0.5])
    text = capsys.readouterr().out
    assert "c: 40 complete instances, 1 incomplete (2.4%) left out" in text
    assert "    1      40     2.500     4.000    0.5000       3.000  /b -> /c" in text
    assert "warning" not in text


def test_build_warns_of_many_incomplete_instances(tmp_path, capsys):
    out = tmp_path / "c.json"
    argv = ["deadline", "build", str(chains_csv(tmp_path, dropped=2)), "--chain", CHAIN]
    argv += ["--deadline-ms", "4", "--threshold", "0.5", "-o", str(out)]
    assert main(argv) == 0
    lines = capsys.readouterr().out.splitlines()
    assert lines[0] == "c: 40 complete instances, 3 incomplete (7.0%) left out"
    assert lines[-2] == (
        "warning: 7.0% of the instances did not reach the last topic, and with overdue each of "
        "them alarms or misses; if the chain is not meant to go on from every publish of /a, give "
        "--no-overdue or a source topic it does go on from"
    )
    assert main(argv + ["--no-overdue"]) == 0
    assert "warning" not in capsys.readouterr().out
    assert json.loads(out.read_text())["chains"][0]["deadline"]["overdue"] is False


def test_eval_checks_the_later_instances(tmp_path, capsys):
    path = str(chains_csv(tmp_path))
    argv = ["deadline", "eval", path, "--chain", CHAIN, "--deadline-ms", "4", "--bin-us", "1000"]
    assert main(argv + ["--threshold", "1.0", "--train", "0.75"]) == 0
    lines = capsys.readouterr().out.splitlines()
    assert lines[:3] == [
        "c (first): 40 complete instances, built on the first 30",
        "checked on 10: 10 end after the 4.000 ms deadline",
        "1 incomplete instances, 1 of them after the first 30: misses, checked apart below",
    ]
    # Built on 1 ms and 1 or 4 ms: threshold 1 starts stage 0 by -1 ms and stage 1 by 0 ms.
    cells = lines[4].split()
    assert cells[:12] == ["1.0", "10", "0", "0", "0"] + ["1.000"] * 4 + ["5.000", "5.000", "0"]
    assert lines[4].endswith("  -1.000 0.000; [10, 0]")
    # The one that reached stage 1 only alarms at its source, 4 ms ahead of the deadline.
    assert lines[5].startswith("incomplete: ")
    assert lines[7].split() == ["1.0", "1", "0", "1.000", "4.000", "4.000", "[1,", "0]"]
    assert main(argv + ["--threshold", "1.0", "--train", "1.0"]) == 1
    assert "leaves no instance" in capsys.readouterr().err


@pytest.mark.parametrize(
    "extra, error",
    [
        (["--threshold", "2"], "threshold '2'"),
        (["--threshold", "1", "--bin-us", "0"], "must be above 0"),
        (["--threshold", "1", "--chain", "d=/a,/b"], "chain d has no complete instance"),
    ],
)
def test_eval_errors(tmp_path, capsys, extra, error):
    path = str(chains_csv(tmp_path))
    argv = ["deadline", "eval", path, "--chain", CHAIN, "--deadline-ms", "4"]
    assert main(argv + extra) == 1
    assert error in capsys.readouterr().err


def golden_csv(path):
    """Three stages of a lineage chain from a fixed seed; every 37th instance stops after stage 0."""
    rng = random.Random(7)
    rows = []
    for i in range(300):
        ends = [0]
        for mean in (3, 8, 2):
            ends.append(ends[-1] + int(rng.expovariate(1 / mean) * MS) + 1)
        rows += [("g", "lineage", k, i * 100 * MS, ends[k]) for k in range(2 if i % 37 == 0 else 4)]
    write_csv(path, rows)


def test_build_and_eval_without_joint_write_what_they_did_before(tmp_path, capsys):
    """The goldens are the output of the commands before chains could be judged together."""
    path, out = tmp_path / "chains.csv", tmp_path / "g.json"
    golden_csv(path)
    argv = ["deadline", "build", str(path), "--chain", "g=/t0,/t1,/t2,/t3", "--deadline-ms", "40"]
    assert main(argv + ["--threshold", "0.7-1.0:time", "-o", str(out)]) == 0
    assert out.read_text() == (HERE / "golden" / "deadline_build.json").read_text()
    lines = capsys.readouterr().out.splitlines(keepends=True)
    assert "".join(lines[:-1]) == (HERE / "golden" / "deadline_build.txt").read_text()
    argv[1] = "eval"
    argv += ["--threshold", "1.0", "--threshold", "0.95", "--threshold", "0.7-1.0:time"]
    assert main(argv) == 0
    assert capsys.readouterr().out == (HERE / "golden" / "deadline_eval.txt").read_text()
    # A file from before `joint` holds constraints per path, and eval reads it as such.
    assert (
        main(
            [
                "deadline",
                "eval",
                str(path),
                "--limits",
                str(HERE / "golden" / "deadline_build.json"),
            ]
        )
        == 0
    )
    lines = capsys.readouterr().out.splitlines()
    assert lines[1] == "checked on 291: 7 end after the 40.000 ms deadline"
    assert lines[4].split()[:5] == ["0.7-1.0:time", "7", "3", "281", "0"]
    assert lines[4].endswith("  24.800 14.500 30.000; [0, 1, 9]")


def chain(name, topics, mode="lineage"):
    return {"name": name, "topics": topics.split(","), "mode": mode}


def rows_of(*stages):
    """Instances as steps from the stage times of each, `(count, [ms per stage])`."""
    out = []
    for n, times in stages:
        steps = list(itertools.accumulate(t * MS for t in times))
        out += [steps] * n
    return out


FORK = [chain("a", "/s,/x,/ya"), chain("b", "/s,/x,/yb")]
# Stage 0 1 ms; stage 1 1 ms in 96 of 100 and 5 ms in 4: each path alone is kept with 0.96 at a
# start after 5 ms.
KEPT_96 = rows_of((96, [1, 1]), (4, [1, 5]))


def test_two_paths_kept_with_0_96_each_alarm_together_at_0_95():
    """At a start of 7 ms each path meets 10 ms with 0.96, both with 0.9216: below 0.95."""
    policy = deadline.parse_threshold("0.95")
    alone = deadline.model(FORK, [10 * MS] * 2, [KEPT_96] * 2, MS, policy)[2]
    assert alone == [[8 * MS, 9 * MS]] * 2
    _, ths, joint = deadline.model(FORK, [10 * MS] * 2, [KEPT_96] * 2, MS, policy, joint=True)
    assert joint == [[4 * MS, 5 * MS]] * 2
    assert ths == [[Fraction(19, 20)] * 2] * 2
    steps = [7 * MS, 8 * MS]
    assert deadline.first_alarm(steps, alone[0]) is None
    assert deadline.first_alarm(steps, joint[0]) == (1, 7 * MS)


def test_threshold_one_judges_alike_in_both_modes():
    """At 1.0 the joint constraint is the earliest of the paths' own; with the same worst case it
    is each path's, so a start alarms in both modes or in neither."""
    policy = deadline.parse_threshold("1.0")
    rows = [KEPT_96, rows_of((96, [1, 1]), (4, [1, 3]))]
    alone = deadline.model(FORK, [10 * MS] * 2, rows, MS, policy)[2]
    joint = deadline.model(FORK, [10 * MS] * 2, rows, MS, policy, joint=True)[2]
    assert alone == [[4 * MS, 5 * MS], [6 * MS, 7 * MS]]
    assert joint == [[4 * MS, 5 * MS]] * 2
    for start in range(0, 10 * MS, MS // 2):
        steps = [[start, start + MS]] * 2
        assert any(map(deadline.first_alarm, steps, alone)) == any(
            map(deadline.first_alarm, steps, joint)
        )
    same = [KEPT_96] * 2
    assert (
        deadline.model(FORK, [10 * MS] * 2, same, MS, policy, joint=True)[2]
        == (deadline.model(FORK, [10 * MS] * 2, same, MS, policy)[2])
    )


def test_a_chain_that_shares_no_start_is_judged_alone():
    """`c` starts elsewhere and `d` is `a`'s path in the other mode; `e` shares `/s` only."""
    chains = FORK + [chain("c", "/q,/x,/ya"), chain("d", "/s,/x,/ya", "first")]
    chains.append(chain("e", "/s,/w,/z"))
    policy = deadline.parse_threshold("0.95")
    rows, deadlines = [KEPT_96] * 5, [10 * MS] * 5
    alone = deadline.model(chains, deadlines, rows, MS, policy)[2]
    joint = deadline.model(chains, deadlines, rows, MS, policy, joint=True)[2]
    assert alone == [[8 * MS, 9 * MS]] * 5
    # Three paths split at /s: 0.96 ** 3; then a and b split at /x, while e goes on alone.
    assert joint == [[4 * MS, 5 * MS]] * 2 + [[8 * MS, 9 * MS]] * 2 + [[4 * MS, 9 * MS]]
    assert deadline.shared(chains)[4] == [[0, 1, 4], [4]]
    with pytest.raises(ValueError, match="chains a and f are one path"):
        deadline.model(
            chains + [chain("f", "/s,/x,/ya")],
            deadlines + [MS],
            rows + [KEPT_96],
            MS,
            policy,
            joint=True,
        )


def test_three_paths_take_the_product_of_all_three():
    """Each path alone meets the deadline with 0.98 after 5 ms: two together 0.9604, three 0.941."""
    rows = rows_of((98, [1, 1]), (2, [1, 5]))
    policy = deadline.parse_threshold("0.95")
    two = deadline.model(FORK, [10 * MS] * 2, [rows] * 2, MS, policy, joint=True)[2]
    assert two == [[8 * MS, 9 * MS]] * 2
    three = FORK + [chain("c", "/s,/x,/yc")]
    assert deadline.model(three, [10 * MS] * 3, [rows] * 3, MS, policy, joint=True)[2] == (
        [[4 * MS, 5 * MS]] * 3
    )


def test_each_path_meets_its_own_deadline():
    """`a` by 10 ms and `b` by 12 ms: at 7 ms `a` meets its deadline with 0.96 and `b` surely."""
    policy = deadline.parse_threshold("0.95")
    deadlines = [10 * MS, 12 * MS]
    alone = deadline.model(FORK, deadlines, [KEPT_96] * 2, MS, policy)[2]
    assert [x[1] for x in alone] == [9 * MS, 11 * MS]
    joint = deadline.model(FORK, deadlines, [KEPT_96] * 2, MS, policy, joint=True)[2]
    assert [x[1] for x in joint] == [7 * MS, 7 * MS]


def test_a_shared_stage_takes_the_largest_threshold():
    """Under 0.5-1.0:job `a`'s stage 1 is its last, at 1.0, and `b`'s is at 0.75."""
    chains = [chain("a", "/s,/x,/y"), chain("b", "/s,/x,/y2,/z")]
    rows = [KEPT_96, rows_of((96, [1, 1, 1]), (4, [1, 5, 1]))]
    policy = deadline.parse_threshold("0.5-1.0:job")
    _, ths, _ = deadline.model(chains, [10 * MS] * 2, rows, MS, policy)
    assert ths == [[Fraction(1, 2), 1], [Fraction(1, 2), Fraction(3, 4), 1]]
    _, ths, _ = deadline.model(chains, [10 * MS] * 2, rows, MS, policy, joint=True)
    assert ths == [[Fraction(1, 2), 1], [Fraction(1, 2), 1, 1]]


def oracle(bin_ns, ends, th):
    """The latest whole ns start at which the product, over `ends`, each (deadline, the time
    samples of each stage left), of the share of all combinations of one sample per stage whose
    binned sum meets the deadline reaches `th`."""
    sums = []
    for d, stages in ends:
        binned = [[max(1, -(-ns // bin_ns)) * bin_ns for ns in s] for s in stages]
        sums.append((d, [sum(c) for c in itertools.product(*binned)]))
    for t in range(max(d for d, _ in ends), -200, -1):
        p = Fraction(1)
        for d, s in sums:
            p *= Fraction(sum(x <= d - t for x in s), len(s))
        if p >= th:
            return t


def random_tree_chains(rng):
    """Paths of a random tree of topics from one root, some ending inside it."""
    paths, frontier = [], [["/n0"]]
    count = 1
    while frontier and len(paths) < 4:
        path = frontier.pop(rng.randrange(len(frontier)))
        children = rng.choice([0, 1, 2, 3]) if len(path) < 4 else 0
        if len(path) > 1 and (children == 0 or rng.random() < 0.2):
            paths.append(path)
        for _ in range(children):
            frontier.append(path + [f"/n{count}"])
            count += 1
    return [{"name": f"c{i}", "topics": p, "mode": "lineage"} for i, p in enumerate(paths)]


def test_joint_constraints_agree_with_a_count_and_are_never_later_than_any_path_alone():
    rng = random.Random(20261225)
    checked = 0
    for _ in range(300):
        chains = random_tree_chains(rng)
        if not chains:
            continue
        bin_ns = rng.choice([1, 2])
        deadlines = [rng.randrange(4, 24) for _ in chains]
        policy = deadline.parse_threshold(
            rng.choice(["0.5", "0.8", "0.9", "0.95", "1.0", "0.6-1.0:job", "0.7-0.99:time"])
        )
        times = [
            [[rng.randrange(0, 7) for _ in c["topics"][1:]] for _ in range(rng.randrange(1, 5))]
            for c in chains
        ]
        rows = [[list(itertools.accumulate(t)) for t in ts] for ts in times]
        _, ths, alone = deadline.model(chains, deadlines, rows, bin_ns, policy)
        _, jths, joint = deadline.model(chains, deadlines, rows, bin_ns, policy, joint=True)
        for c, ch in enumerate(chains):
            for k in range(len(ch["topics"]) - 1):
                group = [
                    d
                    for d, o in enumerate(chains)
                    if o["topics"][: k + 1] == ch["topics"][: k + 1] and len(o["topics"]) > k + 1
                ]
                th = max(ths[d][k] for d in group)
                ends = [(deadlines[d], [list(s) for s in zip(*times[d])][k:]) for d in group]
                assert jths[c][k] == th
                assert joint[c][k] == oracle(bin_ns, ends, th), (chains, c, k)
                assert all(joint[c][k] <= alone[d][k] for d in group)
                if len(group) == 1:
                    assert joint[c][k] == alone[c][k]
                checked += len(group) > 1
    assert checked > 300


def test_sources_count_the_first_alarm_of_their_chains():
    deadlines, limits = [10, 12], [[0, 5], [0, 5]]
    sources = [
        [[6, 9], [4, 13]],  # a's alarm at 6, b late at 13: TP 7 before b's end
        [[6, 9], [4, 11]],  # an alarm, both on time: FP
        [[2, 9], [4, None]],  # no alarm, b without an end: FN
        [[2, 9], [3, 12]],  # TN
        [[2, 11], [7, None]],  # b's alarm at 7, a late at 11, b missing at 12: TP 4 before 11
    ]
    r = deadline.evaluate_sources(sources, deadlines, limits)
    assert (r["tp"], r["fp"], r["tn"], r["fn"], r["leads"], r["after"]) == (2, 1, 1, 1, [7, 4], 0)
    late = deadline.evaluate_sources([[[11, 12], [3, 4]]], deadlines, [[0, 10], [0, 5]])
    assert (late["tp"], late["after"]) == (1, 1)


def fork_csv(tmp_path):
    """Fifty sources of /a, to /b in 1 ms, then on to /c for `a` and to /d for `b` in 1 ms. One in
    ten takes 2 ms to /b (i % 10 == 9) and then 2 ms to /d, one in ten 2 ms to /c (i % 10 == 3)."""
    rows = []
    for i in range(50):
        first = 2 if i % 10 == 9 else 1
        for name, slow in (("a", 3), ("b", 9)):
            rows += [(name, "lineage", 0, i * 100, 0), (name, "lineage", 1, i * 100, first * MS)]
            rows.append((name, "lineage", 2, i * 100, (first + 1 + (i % 10 == slow)) * MS))
    path = tmp_path / "chains.csv"
    write_csv(path, rows)
    return path


FORK_ARGS = ["--chain", "a=/a,/b,/c", "--chain", "b=/a,/b,/d", "--bin-us", "1000"]


def test_build_joint_writes_the_mode_and_each_chain(tmp_path, capsys):
    """From /b each path meets 3 ms with 0.9 at a start of 2 ms, both with 0.81. Given 4 ms, b
    meets it surely from 2 ms, and with 0.9 from 3 ms."""
    out = tmp_path / "f.json"
    argv = ["deadline", "build", str(fork_csv(tmp_path))] + FORK_ARGS
    argv += ["--deadline-ms", "3", "--deadline-ms", "4", "--threshold", "0.85", "-o", str(out)]
    assert main(argv) == 0
    written = json.loads(out.read_text())
    assert "joint" not in written
    limits = [c["deadline"]["constraints_ns"] for c in written["chains"]]
    assert limits == [[0, 2 * MS], [1 * MS, 3 * MS]]
    assert (written["instances"], written["thresholds"]) == ([50, 50], [[0.85, 0.85]] * 2)
    capsys.readouterr()
    assert main(argv + ["--joint"]) == 0
    written = json.loads(out.read_text())
    assert written["joint"] is True
    assert [c["deadline"]["constraints_ns"] for c in written["chains"]] == [[0, 2 * MS]] * 2
    text = capsys.readouterr().out
    row = "    1      50     1.100     2.000    0.8500       2.000"
    assert f"{row}       2.000  /b -> /c, joint with b\n" in text
    assert f"{row}       3.000  /b -> /d, joint with a\n" in text


def test_eval_compares_the_modes_and_checks_a_file(tmp_path, capsys):
    """Built on the first 25, from /b a meets 3 ms with 0.88 and b with 0.92 at a start of 2 ms:
    0.81 together. Of the last 25, three start at 2 ms and end late on b."""
    path = str(fork_csv(tmp_path))
    argv = ["deadline", "eval", path] + FORK_ARGS + ["--deadline-ms", "3", "--threshold", "0.85"]
    assert main(argv + ["--joint"]) == 0
    lines = capsys.readouterr().out.splitlines()
    assert len(lines) == 16
    assert lines[4].split() == ["0.85", "0", "0", "25", "0", "1.000"] + ["-"] * 5 + [
        "0",
        "0.000",
        "2.000;",
        "[0,",
        "0]",
    ]
    assert lines[5].split()[:6] == ["0.85", "joint", "0", "3", "22", "0"]
    assert lines[10].split()[:5] == ["0.85", "0", "0", "22", "3"]
    assert lines[11].split()[:6] == ["0.85", "joint", "3", "0", "22", "0"]
    assert lines[11].endswith("  0.000 1.000; [0, 3]")
    assert lines[12].startswith("by source of /a (a, b), 25 checked in all: ")
    assert lines[14].split()[:5] == ["0.85", "0", "0", "22", "3"]
    # The alarm at 2 ms, 2 ms before b's end at 4 ms, which is after the deadline.
    assert lines[15].split() == ["0.85", "joint", "3", "0", "22", "0"] + ["1.000"] * 4 + [
        "2.000",
        "2.000",
        "0",
    ]
    out = tmp_path / "f.json"
    build = ["deadline", "build", path] + FORK_ARGS + ["--deadline-ms", "3", "--threshold", "0.85"]
    assert main(build + ["--joint", "-o", str(out)]) == 0
    capsys.readouterr()
    assert main(["deadline", "eval", path, "--limits", str(out)]) == 0
    lines = capsys.readouterr().out.splitlines()
    assert lines[0] == f"a (lineage): 50 complete instances, limits of {out}"
    assert lines[2] == "0 incomplete instances: misses, checked apart below"
    assert lines[4].split()[:6] == ["0.85", "joint", "0", "5", "45", "0"]
    assert lines[9].split()[:6] == ["0.85", "joint", "5", "0", "45", "0"]
    assert lines[12].split()[:6] == ["0.85", "joint", "5", "0", "45", "0"]


@pytest.mark.parametrize(
    "extra, error",
    [
        (["--limits", "x.json", "--chain", "a=/a,/b"], "--limits takes the chains"),
        (["--limits", "x.json"], "x.json: not a file of orma deadline build: FileNotFoundError"),
        (["--threshold", "1"], "give --chain, --deadline-ms and --threshold, or --limits FILE"),
        (["--chain", "a=/a,/b", "--deadline-ms", "4"], "or --limits FILE"),
        (
            ["--chain", "a=/a,/b", "--deadline-ms", "4", "--deadline-ms", "5", "--threshold", "1"],
            "once per --chain",
        ),
        (
            [
                "--chain",
                "a=/a,/b,/c",
                "--chain",
                "a=/a,/b,/c",
                "--deadline-ms",
                "4",
                "--threshold",
                "1",
                "--joint",
            ],
            "are one path",
        ),
    ],
)
def test_eval_refuses_what_it_cannot_judge(tmp_path, capsys, extra, error):
    assert main(["deadline", "eval", str(fork_csv(tmp_path))] + extra) == 1
    assert error in capsys.readouterr().err
