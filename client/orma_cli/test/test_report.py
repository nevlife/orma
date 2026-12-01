"""`orma report` on a small recording: the page data names entities and finds a topic's dips,
its publisher, the publishing callback, the input it takes and how a subscriber took it."""

import json
import re

from orma_cli import report


def window(t_ns, rate, cpu):
    return {
        "t_mono_ns": t_ns,
        "snap": {
            "t_mono_ns": t_ns,
            "processes": [{"pid": 41, "comm": "planner", "cpu_pct": cpu, "rss_bytes": 1 << 20}],
            "nodes": [{"id": "n:41:777:aa", "fqn": "/planner", "pid": 41}],
            "topics": [
                {"id": "topic:ros:/cmd", "name": "/cmd", "pub_hz": rate, "publishers": ["n:41:777:aa"]},
                {"id": "topic:ros:/scan", "name": "/scan", "pub_hz": 10.0, "publishers": []},
            ],
            "subscriptions": [
                {"topic": "topic:ros:/cmd", "node": "n:52:9:cc", "recv_hz": rate * (2 if t_ns == 4e9 else 1),
                 "lost": 0, "hop": None, "deliver": None},
            ],
            "callbacks": [
                {"id": "c:41:777:ros:bb", "node": "n:41:777:aa", "kind": "sub",
                 "topic": "topic:ros:/scan", "symbol": None, "hz": 10.0,
                 "duration": {"mean_ns": 5_000_000, "max_ns": 8_000_000}},
            ],
            "flows": [{"node": "n:41:777:aa", "input": "topic:ros:/scan", "output": "topic:ros:/cmd"}],
            "host": {"cpu_mhz": [2000], "thermal": [{"name": "cpu-thermal", "temp_c": 50.0}]},
            "agent": {"collectd": {"cpu_pct": 1.0}},
        },
    }  # fmt: skip


def test_report_finds_the_dip_and_its_publisher(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "events"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 4, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 6_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    rates = [99.0, 10.0, 10.0, 0.0, 10.0, 10.0]  # the first window is left out
    lines = [window(i * 1_000_000_000, r, 20.0 + i) for i, r in enumerate(rates)]
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    data = json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))
    cmd = next(t for t in data["topics"] if t["name"] == "/cmd")
    assert cmd["periodic"] and cmd["dips"] == [2] and cmd["states"][2] == 3
    pub = cmd["publishers"][0]
    assert (
        pub["node"] == "/planner"
        and data["processes"][pub["proc"]]["name"] == "planner (41) planner"
    )
    assert pub["callbacks"][0]["name"] == "/planner / sub(/scan)"
    assert pub["upstream"][0]["name"] == "/scan"
    sub = cmd["subscribers"][0]
    assert sub["node"] == "? (52) unlinked"
    assert sub["verdict"] == [
        report.NORMAL,
        report.NORMAL,
        report.FEWER,
        report.BURSTING,
        report.NORMAL,
    ]
