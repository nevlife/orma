"""`orma capa-draft` over a recording of two processes: one thread per node in the first, one thread
for both nodes in the second."""

import json
import subprocess

import pytest
import yaml
from conftest import orma


def callback(id, node, topic, executor):
    duration = {"max_ns": 12_300_000}
    kind = "sub" if topic else "timer"
    fields = {"id": id, "node": node, "topic": topic, "executor": executor, "kind": kind}
    return {**fields, "hz": 10.0, "duration": duration}


def topic(name, *publishers, transport="ros", key=""):
    return {"id": f"topic:{transport}:{name}{key}", "name": name, "publishers": list(publishers)}


SNAP = {
    "nodes": [
        {"id": "n:cam", "fqn": "/cam"},
        {"id": "n:det", "fqn": "/det"},
        {"id": "n:plan", "fqn": "/plan"},
        {"id": "n:ctl", "fqn": "/ctl"},
    ],
    "topics": [
        topic("/img", "n:cam"),
        topic("/obj", "n:det", transport="flux", key=":00"),
        topic("/path", "n:plan"),
        topic("/cmd", "n:ctl"),
        topic("/debug", "n:plan"),
        topic("/two", "n:cam", "n:det"),
    ],
    "callbacks": [
        callback("c:det", "n:det", "topic:ros:/img", "e:det"),
        callback("c:tick", "n:det", None, "e:det"),
        callback("c:plan", "n:plan", "topic:flux:/obj:00", "e:both"),
        callback("c:ctl", "n:ctl", "topic:ros:/path", "e:both"),
        callback("c:ctl2", "n:ctl", "topic:ros:/debug", "e:both"),
    ],
    "executors": [
        {"id": "e:det", "nodes": ["n:det"]},
        {"id": "e:both", "nodes": ["n:plan", "n:ctl"]},
    ],
    "threads": [
        {"tid": 11, "policy": "fifo", "prio": 61, "bucket": "node:n:det", "cpus": [8]},
        {"tid": 22, "policy": "other", "prio": 0, "bucket": "executor:e:both", "cpus": [2, 5]},
        {"tid": 33, "policy": "other", "prio": 0, "bucket": "shared", "cpus": [1]},
    ],
    "flows": [
        {"node": "n:det", "input": "topic:ros:/img", "output": "topic:flux:/obj:00", "count": 3},
    ],
}


@pytest.fixture
def recording(env, runtime):
    d = runtime / "rec"
    d.mkdir()
    chains = [{"name": "stop", "topics": ["/img", "/obj", "/path", "/cmd"], "mode": "lineage"}]
    (d / "meta.json").write_text(json.dumps({"options": {"chains": chains}}))
    # In the last window the thread has ended.
    ended = {**SNAP["threads"][0], "policy": "unknown", "prio": 0, "cpus": [9]}
    last = {**SNAP, "threads": [ended]}
    lines = [json.dumps({"snap": s}) + "\n" for s in (SNAP, last)]
    (d / "windows.jsonl").write_text("".join(lines))
    return d


def draft(recording, *argv):
    return subprocess.run(
        orma("capa-draft", str(recording), *argv), capture_output=True, text=True, check=False
    )


def test_the_nodes_are_filled_in_and_the_decisions_are_not(recording):
    done = draft(recording)
    assert done.returncode == 0, done.stderr
    [(name, chain)] = yaml.safe_load(done.stdout)["capa"]["chains"].items()
    assert (name, chain["target"]) == ("stop", "TODO")
    assert [s["node"] for s in chain["stages"]] == ["/cam", "/det", "/plan", "/ctl"]
    for s in chain["stages"]:
        assert (s["policy"], s["priority"], s["cpus"]) == ("TODO",) * 3 and "group" not in s
    # Not a guess in a value: only in the text at the top.
    assert "deadline_ms" not in chain and "criticality" not in chain
    assert "its callback on /img ran at 10.0 Hz, 12.3 ms wall time at the longest" in done.stdout
    # /det may publish from either.
    assert done.stdout.count("it also has a timer at 10.0 Hz, which may be") == 1
    assert "seen: thread 11 fifo 61, on cpus 8, 9\n" in done.stdout
    assert "seen: its thread is not known" in done.stdout  # /cam
    assert "shares its thread with /ctl:" in done.stdout
    assert "shares its thread with /plan:" in done.stdout


def test_a_topic_without_one_publisher_is_left_open(recording):
    out = draft(recording, "--chain", "x=/two,/none,/obj").stdout
    stages = yaml.safe_load(out)["capa"]["chains"]["x"]["stages"]
    assert [s["node"] for s in stages] == ["TODO", "TODO", "/det"]
    assert "# /two: published by /cam, /det\n" in out
    assert "# /none: no publisher was seen\n" in out


def test_a_second_callback_of_a_node_needs_a_group(recording):
    # /ctl publishes /cmd from its callback on /path, and here also from the one on /debug.
    out = draft(recording, "--chain", "x=/path,/cmd,/debug,/cmd").stdout
    stages = yaml.safe_load(out)["capa"]["chains"]["x"]["stages"]
    assert [(s["node"], s.get("group")) for s in stages] == [
        ("/plan", None),
        ("/ctl", None),
        ("/ctl", "TODO"),
    ]


def test_without_a_chain_the_links_that_were_seen_are_named(recording):
    (recording / "meta.json").write_text(json.dumps({"options": {"chains": None}}))
    done = draft(recording)
    assert done.returncode == 1 and not done.stdout
    assert "--chain" in done.stderr and "/det: /img -> /obj" in done.stderr


def test_a_file_that_is_there_is_not_replaced(recording, runtime):
    out = runtime / "chain.yaml"
    done = draft(recording, "-o", str(out))
    assert done.returncode == 0 and "13 values to decide" in done.stdout
    out.write_text("mine")
    assert draft(recording, "-o", str(out)).returncode == 1
    assert out.read_text() == "mine"
