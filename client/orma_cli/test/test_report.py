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
            "host": {"cpu_mhz": [2000], "thermal": [{"name": "cpu-thermal", "temp_c": 50.0}],
                     "usage": {"cpu_pct": 150.0 + t_ns / 1e9, "cpus": [75.0, 75.0],
                               "memory": {"total_bytes": 4 << 30, "available_bytes": 3 << 30,
                                          "swap_total_bytes": 0, "swap_free_bytes": 0},
                               "disks": [{"name": "sda", "read_bps": 1 << 20, "write_bps": 0.0},
                                         {"name": "sdb", "read_bps": 1 << 20, "write_bps": 0.0}]}},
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


def test_report_shows_the_machine_usage(tmp_path):
    """Whole-machine CPU, memory used and disk read/write from the windows' `host.usage`."""
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "events"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 3_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(i * 1_000_000_000, 10.0, 20.0) for i in range(3)]
    del lines[2]["snap"]["host"]["usage"]  # a window from before proto 1.15
    lines[1]["snap"]["host"]["usage"]["dev_shm"] = {"files": 2, "bytes": 3 << 20, "allocated_bytes": 1 << 20, "truncated": False, "groups": []}  # fmt: skip
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    page = out.read_text()
    data = json.loads(re.search(r"const D = (\{.*?\});\n", page, re.S).group(1))
    system = {s["key"]: s["values"] for s in data["system"]}
    assert [s["key"] for s in data["system"]][:2] == ["host:cpu_all", "host:mem"]
    assert system["host:cpu_all"] == [151.0, None]
    assert system["host:mem"] == [25.0, None]
    assert system["host:disk_read"] == [2.0, None] and system["host:disk_write"] == [0.0, None]
    assert system["host:shm"] == [1.0, None]
    # The page names each key and its unit; the CPU and memory scales top at CPUs x 100 and 100.
    names = re.search(r"const SYS = \{(.*?)\};", page, re.S).group(1)
    assert re.search(r'"host:cpu_all": \[`[^`]*`, "%", I\.cpus \* 100\]', names)
    assert re.search(r'"host:mem": \["[^"]*", "%", 100\]', names)
    assert re.search(r'"host:disk_read": \["[^"]*", "MiB/s"\]', names)
    assert re.search(r'"host:disk_write": \["[^"]*", "MiB/s"\]', names)
    assert re.search(r'"host:shm": \["[^"]*", "MiB"\]', names)
