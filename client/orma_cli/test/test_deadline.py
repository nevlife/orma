"""`orma deadline`: the convolution, thresholds and constraints worked by hand, threshold 1 as the
worst case, the instances read from chains.csv, the outcome counts, and the two commands."""

import json
from fractions import Fraction

import pytest
from conftest import ORMA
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
