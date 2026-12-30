"""`orma compare` over canned summaries, with a stand-in orma-analyze that prints them."""

import json
import subprocess

import pytest
from conftest import orma
from orma_cli import compare


def summary(p50, *, lost=0, name="c", topic="/out", off=(), measured=1):
    n = 0 if p50 is None else 100
    step = {"step": 1, "topic": topic, "n": n, "outputs": n}
    step.update(p50_ns=p50, p90_ns=p50, p99_ns=p50 and 2 * p50, max_ns=p50 and 3 * p50)
    chain = {"name": name, "mode": "lineage", "source": "/in", "complete": n, "broken": 1}
    return {
        "recording": "/r",
        "chains": [{**chain, "steps": [step]}],
        "cpu": {"host_pct": 35.5, "cpus_over_90_pct": 1},
        "subscription_loss": {"subscriptions": 2, "measured": measured, "lost": lost},
        "measurement": {
            "state": "finalized",
            "events_lost": {"total": 0},
            "options_off": list(off),
            "not_measured": [],
        },
    }


def test_a_group_is_the_median_and_range_of_its_runs():
    body = compare.compare([summary(p) for p in (10, 30, 20)], [summary(p) for p in (5, 6, 100)])
    [chain] = body["chains"]
    [step] = chain["steps"]
    d = step["p50_ns"]
    assert d["before"] == {"runs": 3, "median": 20, "min": 10, "max": 30}
    assert d["after"] == {"runs": 3, "median": 6, "min": 5, "max": 100}
    assert (d["diff_ns"], d["diff_pct"], d["ranges_overlap"]) == (-14, -70.0, True)
    assert step["p99_ns"]["diff_ns"] == -28
    assert step["n"] == {"before": 300, "after": 300}
    assert chain["broken"] == {"before": 3, "after": 3}

    apart = compare.compare([summary(p) for p in (10, 11)], [summary(p) for p in (5, 6)])
    assert apart["chains"][0]["steps"][0]["p50_ns"]["ranges_overlap"] is False


def test_a_value_that_is_missing_is_not_0():
    body = compare.compare(
        [summary(10), summary(None, lost=None, measured=0)], [summary(None, lost=None, measured=0)]
    )
    d = body["chains"][0]["steps"][0]["p50_ns"]
    assert (d["before"]["runs"], d["before"]["median"]) == (1, 10)
    assert d["after"] == {"runs": 0, "median": None, "min": None, "max": None}
    # One run has no range over runs.
    assert (d["diff_ns"], d["diff_pct"], d["ranges_overlap"]) == (None, None, None)
    assert body["before"]["subscription_loss"] == {"lost": 0, "measured": 1, "subscriptions": 4}
    assert body["after"]["subscription_loss"]["lost"] is None


def test_another_path_under_the_same_name_is_not_compared():
    body = compare.compare([summary(10)], [summary(20, topic="/other")])
    assert [c["steps"][0]["topic"] for c in body["chains"]] == ["/out", "/other"]
    for c in body["chains"]:
        assert c["steps"][0]["p50_ns"]["diff_ns"] is None


def test_options_that_not_every_run_had_are_named():
    body = compare.compare([summary(1, off=["gpu", "rmw"])], [summary(1, off=["gpu"])])
    assert body["options_differ"] == ["rmw"]


@pytest.fixture
def runs(env, runtime, monkeypatch):
    """Two recordings under `old`, one under `new`, and an orma-analyze that prints their summary."""
    for path, p50 in (("old/r1", 1_000_000), ("old/r2", 3_000_000), ("new/r1", 500_000)):
        d = runtime / path
        d.mkdir(parents=True)
        (d / "meta.json").write_text("{}")
        (d / "summary").write_text(json.dumps(summary(p50)))
    tools = runtime / "bin"
    tools.mkdir()
    script = tools / "orma-analyze"
    script.write_text(f'#!/bin/sh\necho "$@" >> {runtime}/args\nexec cat "$1/summary"\n')
    script.chmod(0o755)
    monkeypatch.setenv("PATH", f"{tools}:{env['PATH']}")
    return runtime


def run(cwd, *argv):
    return subprocess.run(orma("compare", *argv), cwd=cwd, capture_output=True, text=True)


def test_every_recording_under_a_directory_is_a_run(runs):
    argv = ["--before", "old", "--after", "new/r1", "--chain", "c=/in,/out", "--latest-node", "/n"]
    done = run(runs, *argv, "--json")
    assert done.returncode == 0, done.stderr
    body = json.loads(done.stdout)
    assert body["chains"][0]["steps"][0]["p50_ns"]["before"]["median"] == 2_000_000
    calls = (runs / "args").read_text().splitlines()
    assert len(calls) == 3
    assert calls[0].endswith("/old/r1 --summary --json --chain c=/in,/out --latest-node /n")
    assert body["after"]["runs"][0]["host_cpu_pct"] == 35.5
    text = run(runs, *argv).stdout
    assert "host CPU 36 % of one, 1 CPUs over 90 %" in text
    assert "2.000 [1.000, 3.000] 2" in text and "-1.500" in text and "-75.0%" in text


def test_a_recording_given_twice_or_not_analyzed_is_an_error(runs):
    done = run(runs, "--before", "old", "--after", "old/r1")
    assert done.returncode == 1 and "given twice" in done.stderr
    (runs / "new/r1/summary").unlink()
    done = run(runs, "--before", "old", "--after", "new")
    assert done.returncode == 1 and "orma-analyze failed" in done.stderr and not done.stdout
    (runs / "empty").mkdir()
    done = run(runs, "--before", "old", "--after", "empty")
    assert done.returncode == 1 and "no recording" in done.stderr
