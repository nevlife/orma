"""Each consistency rule fires on a window that breaks it, and not on one that keeps it."""

import copy
import json
import os

from orma_cli import cli, consistency, report

GOLDEN = os.path.join(os.path.dirname(__file__), "../../../common/orma_proto/golden/server")


def good():
    with open(os.path.join(GOLDEN, "window.json")) as f:
        w = json.load(f)
    w["window_ns"] = 1_000_000_000
    w["host"] = {"usage": {"cpu_pct": 300.0}}
    for p in w["processes"]:
        p["cpu_pct"], p["exited"] = 20.0, False
    for t in w["threads"]:
        t["cpu_pct"] = 19.0
    for n in w["nodes"]:
        n["cpu_pct"], n["busy_pct"], n["cpu_source"] = 10.0, 30.0, "sched"
    for s in w["subscriptions"]:
        s["recv_hz"], s["intra_pct"], s["lost"] = 10.0, 0.0, 0
    for t in w["topics"]:
        t["pub_hz"] = 10.0
    for c in w["callbacks"]:
        c["hz"] = 10.0
    return w


def rules(w, all_publishers=True, cpus=4, median_ns=1_000_000_000):
    return sorted(
        {r for r, _, _ in consistency.window_findings(w, cpus, all_publishers, median_ns)}
    )


def test_a_consistent_window_breaks_no_rule():
    assert rules(good()) == []


def test_each_rule_fires_on_a_window_that_breaks_it():
    cases = []
    w = good()
    w["subscriptions"][0]["recv_hz"] = 0.0
    cases.append((w, "callback_without_take"))
    w = good()
    w["callbacks"][0]["hz"] = 20.0
    cases.append((w, "callbacks_over_takes"))
    w = good()
    w["subscriptions"][0]["recv_hz"], w["callbacks"][0]["hz"] = 20.0, 20.0
    cases.append((w, "taken_over_published"))
    w = good()
    w["host"]["usage"]["cpu_pct"] = 30.0
    cases.append((w, "observed_over_host"))
    w = good()
    w["threads"][0]["cpu_pct"] = 40.0
    cases.append((w, "threads_over_process"))
    w = good()
    w["nodes"][0]["cpu_pct"] = 40.0
    cases.append((w, "nodes_over_process"))
    w = good()
    w["topics"][0]["bw_bps"] = -5.0
    cases.append((w, "negative"))
    w = good()
    w["subscriptions"][0]["loss_pct"] = 150.0
    cases.append((w, "over_bound"))
    w = good()
    w["window_ns"] = 5_000_000_000
    for s in w["subscriptions"]:
        s["recv_hz"] = 10.0
    cases.append((w, "long_window"))
    for w, rule in cases:
        assert rule in rules(w), (rule, rules(w))
        assert set(rules(w)) <= {rule, "long_window"}, (rule, rules(w))
    assert set(consistency.RULES) == {rule for _, rule in cases}


def test_what_is_not_a_broken_rule():
    w = good()
    w["subscriptions"][0]["intra_pct"], w["subscriptions"][0]["recv_hz"] = 100.0, 0.0
    assert rules(w) == [], "an intra-process delivery passes no take"
    w = good()
    w["subscriptions"][0]["recv_hz"], w["callbacks"][0]["hz"] = 20.0, 20.0
    assert rules(w, all_publishers=False) == [], "a publisher the recording does not observe"
    w = good()
    w["nodes"][0]["busy_pct"] = 250.0
    assert rules(w) == [], "several threads run one node's callbacks"
    w = good()
    w["processes"][0]["cpu_pct"] = 350.0  # four CPUs
    w["host"]["usage"]["cpu_pct"] = 380.0
    assert rules(w) == []
    w = good()
    w["callbacks"][0]["hz"] = 11.0  # one message across the boundary
    assert rules(w) == []
    w = good()
    w["nodes"][0]["cpu_pct"], w["nodes"][0]["cpu_source"] = 40.0, "wall_bound"
    assert rules(w) == [], "a wall_bound node's CPU is its callbacks' wall time"
    w = good()
    w["host"]["usage"]["cpus"], w["host"]["usage"]["cpu_pct"] = [50.0] * 8, 400.0
    assert rules(w, cpus=2) == [], "a container sees 2 CPUs of the host's 8"


def test_orma_check_and_the_report_name_the_broken_rules(tmp_path, capsys):
    meta = {
        "options": {"name": "run1", "method": "uprobe", "kind": "windows", "targets": {"all": True}},
        "host": {"hostname": "h", "arch": "x86_64", "cpus": 4, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 4_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    snaps = []
    for i in range(4):
        w = good()
        w["t_mono_ns"] = (i + 1) * 1_000_000_000
        snaps.append(w)
    snaps[2] = copy.deepcopy(snaps[2])
    snaps[2]["subscriptions"][0]["recv_hz"] = 0.0
    lines = "".join(json.dumps({"snap": w}) + "\n" for w in snaps)
    (tmp_path / "windows.jsonl").write_text(lines)
    assert cli.check_recording(str(tmp_path)) == 1
    assert "callback_without_take" in capsys.readouterr().out
    assert report.checks(str(tmp_path))["rules"][0]["rule"] == "callback_without_take"
    assert report.checks(str(tmp_path))["rules"][0]["examples"][0][0] == 3.0  # the end of window 2
