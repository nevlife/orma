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
            "window_ns": 1_000_000_000,
            "processes": [{"id": "p:41:777", "pid": 41, "comm": "planner", "cpu_pct": cpu, "rss_bytes": 1 << 20}],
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
                 "duration": {"n": 10, "mean_ns": 5_000_000, "p50_ns": 5_000_000, "p99_ns": 8_000_000,
                              "p999_ns": 8_000_000, "max_ns": 8_000_000}},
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
    m = data["machine"]["series"]
    assert m["cpu:host"] == [151.0, None]
    assert m["mem:used"] == [1.0, None] and m["mem:total"] == [4.0, None]
    assert system["host:disk_read"] == [2.0, None] and system["host:disk_write"] == [0.0, None]
    assert system["host:shm"] == [1.0, None]
    names = re.search(r"const SYS = \{(.*?)\};", page, re.S).group(1)
    assert re.search(r'"host:disk_read": \["[^"]*", "MiB/s"\]', names)
    assert re.search(r'"host:disk_write": \["[^"]*", "MiB/s"\]', names)
    assert re.search(r'"host:shm": \["[^"]*", "MiB"\]', names)


def test_the_machine_is_split_and_a_missing_value_is_not_0(tmp_path):
    """Observed processes, the other processes named, the rest and the unattributed CPU add up
    to the host; a process without a CPU value leaves the observed sum unknown, not smaller."""
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "windows"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 3_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [], "proto": [1, 20],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(i * 1_000_000_000, 10.0, 20.0) for i in range(3)]
    for line in lines:
        line["snap"]["other_processes"] = {
            "named": [{"pid": 7, "comm": "chrome", "cpu_pct": 100.0, "rss_bytes": 1 << 30}],
            "rest_count": 3, "rest_cpu_pct": 10.0, "rest_rss_bytes": 1 << 29,
            "unattributed_cpu_pct": 150.0 + line["t_mono_ns"] / 1e9 - 20.0 - 100.0 - 10.0,
        }  # fmt: skip
    lines[2]["snap"]["processes"][0]["cpu_pct"] = None
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    data = json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))
    m = data["machine"]["series"]
    assert m["cpu:observed"] == [20.0, None], "a null CPU is not counted as 0"
    assert m["cpu:named"] == [100.0, 100.0] and m["cpu:rest"] == [10.0, 10.0]
    host = m["cpu:host"][0]
    assert (
        m["cpu:observed"][0] + m["cpu:named"][0] + m["cpu:rest"][0] + m["cpu:unattributed"][0]
        == host
    )
    assert data["machine"]["mem_kind"] == "RSS" and m["mem:named"] == [1.0, 1.0]
    assert data["machine"]["others"][0]["name"] == "chrome (7)"


def write_recording(tmp_path, lines):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "events"},
        "host": {"hostname": "h", "arch": "x86_64", "cpus": 2, "kernel": "7.0"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": len(lines) * 10**9},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    return json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))


def test_receive_ratio_counts_connected_windows_and_refuses_unseen_publishers(tmp_path):
    """Takes over publishes over the windows where the subscription was connected, from the
    second of them; `-` (null) where it took more than the observed publishers sent."""
    lines = []
    for i in range(6):
        w = window(i * 1_000_000_000, 10.0, 20.0)
        snap = w["snap"]
        snap["topics"][0]["bw_bps"] = 20480.0
        qos = {"history": "keep_last", "depth": 1, "reliability": "best_effort",
               "durability": "volatile"}  # fmt: skip
        late = i < 3  # not connected yet: no takes, `lost` null
        snap["subscriptions"] = [
            {"topic": "topic:ros:/cmd", "node": "n:52:9:cc", "recv_hz": 0.0 if late else 8.0,
             "lost": None if late else 2, "hop": None, "deliver": None,
             "seq_lost": None if late else 2, "transport_lost": None if late else 1, "history_evicted": None if late else 1, "qos": [qos]},
        ]  # fmt: skip
        snap["processes"][0]["fastdds_shm"] = {"own_bytes": [512 if i == 3 else 4096], "opened": 0}
        snap["processes"][0]["pss_bytes"] = (2 << 20) if i >= 2 else None
        snap["host"]["net"] = [
            {"name": "eth0", "rx_bps": 0.0, "tx_bps": 0.0, "rx_pps": 0.0, "tx_pps": 0.0,
             "rx_drops": i, "tx_drops": 0, "rx_errors": 1, "tx_errors": 0},
        ]  # fmt: skip
        snap["host"]["udp"] = {
            "in_errors": 3,
            "rcvbuf_errors": 2,
            "sndbuf_errors": 0,
            "no_ports": 0,
        }
        lines.append(w)
    data = write_recording(tmp_path, lines)
    cmd = next(t for t in data["topics"] if t["name"] == "/cmd")
    sub = cmd["subscribers"][0]
    # Windows 1 to 5 are shown; 3 to 5 connected, counted from 4.
    assert sub["ratio"] == [None, None, 80.0, 80.0, 80.0]
    assert sub["total"] == {"pct": 80.0, "published": 20, "received": 16, "windows": 2}
    assert sub["seq_lost"] == [None, None, 2.0, 2.0, 2.0]
    assert sub["transport_lost"] == [None, None, 1.0, 1.0, 1.0] == sub["history_evicted"]
    assert sub["qos"] == "best_effort volatile keep_last 1"
    assert cmd["publishers"][0]["qos"] is None, "an old recording, or not seen made"
    assert cmd["size"] == [2.0] * 5, "20 KiB/s at 10 Hz"
    assert "process 41" in cmd["warning"], "2 KiB through a segment of 512 B"
    # A subscription taking from a publisher orma does not observe: more takes than publishes.
    per_window, total = report.receive_ratio({i: (0.0, 5.0, True) for i in range(5)}, 5)
    assert per_window == [None] * 5 and total["pct"] is None and total["windows"] == 4
    proc = data["processes"][0]
    assert proc["mem_kind"] == "PSS" and proc["mem"][1:] == [2.0] * 4
    system = {s["key"]: s["values"] for s in data["system"]}
    assert system["host:net_faults"] == [2.0, 3.0, 4.0, 5.0, 6.0]
    assert system["host:udp_rcvbuf"] == [2.0] * 5 and system["host:udp_in"] == [3.0] * 5


def test_the_recordings_event_lines_are_on_the_page_and_an_old_recording_opens(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "windows"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 2_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(i * 1_000_000_000, 10.0, 20.0) for i in range(2)]
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"

    def page():
        report.write(str(tmp_path), str(out))
        return json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))

    assert page()["event_lines"] is None
    line = {
        "t_real_ns": 5_000_000_000,
        "level": "warn",
        "kind": "record_limit",
        "text": "ended",
        "ids": [],
    }
    (tmp_path / "event_lines.jsonl").write_text(json.dumps(line) + "\n" + '{"t_real')
    assert page()["event_lines"] == [[5.0, "warn", "record_limit", "ended"]]


def test_a_publisher_that_exits_makes_no_dip_and_keeps_the_topic_periodic():
    rates = [10.0] * 6 + [0.0] * 10
    live = [True] * 6 + [False] * 10
    median, periodic, states, dips = report.topic_states(rates, live)
    assert (median, periodic, dips) == (10.0, True, [])
    assert states[6:] == [report.GONE] * 10
    back = report.topic_states(rates + [4.0, 10.0], live + [True, True])
    assert back[2][16:] == [report.STARTED, 0] and back[3] == []
    # Without knowing the publisher left, the same rates read as an occasional topic.
    assert report.topic_states(rates)[1] is False


def test_a_subscription_is_not_judged_in_its_first_window():
    published = [10.0, 10.0, 10.0, 10.0]
    received = [None, 3.0, 10.0, 10.0]
    assert report.verdicts(published, received, [0, 0, 0, 0], 10.0) == [
        report.NONE, report.NONE, report.NORMAL, report.NORMAL,
    ]  # fmt: skip


def proc_window(t_ns, procs):
    """A window with `procs`: (pid, start, comm, node name or None, exited)."""
    w = window(t_ns, 10.0, 20.0)
    snap = w["snap"]
    snap["processes"] = [
        {"id": f"p:{pid}:{start}", "pid": pid, "comm": comm, "cpu_pct": 10.0, "rss_bytes": 1 << 20,
         "exited": exited}
        for pid, start, comm, _, exited in procs
    ]  # fmt: skip
    snap["nodes"] = [
        {"id": f"n:{pid}:{start}:{pid:x}", "fqn": fqn, "pid": pid}
        for pid, start, _, fqn, _ in procs
        if fqn
    ]
    snap["topics"], snap["subscriptions"], snap["callbacks"], snap["flows"] = [], [], [], []
    return w


def test_a_restarted_node_is_one_row_and_a_reused_pid_or_a_twin_is_not(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "windows"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 7_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    plan = [
        [],  # left out: what piled up before
        [(10, 1, "cam", "/cam", False), (30, 5, "worker", "/w", False), (31, 6, "worker", "/w", False)],
        [(10, 1, "cam", "/cam", True), (30, 5, "worker", "/w", False), (31, 6, "worker", "/w", False)],
        [(20, 2, "cam", "/cam", False), (40, 7, "tool", None, False)],
        [(20, 2, "cam", "/cam", False), (40, 7, "tool", None, True)],
        [(20, 2, "cam", "/cam", False), (40, 9, "other", None, False)],
    ]  # fmt: skip
    lines = [proc_window(i * 1_000_000_000, procs) for i, procs in enumerate(plan)]
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    data = json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))
    names = sorted(p["name"] for p in data["processes"])
    assert "cam (10, 20) cam" in names, names
    cam = next(p for p in data["processes"] if p["name"] == "cam (10, 20) cam")
    assert cam["cpu"] == [10.0, 10.0, 10.0, 10.0, 10.0]
    # Two workers lived at once: not merged. Pid 40 used again by another program: two rows.
    assert {"worker (30) w", "worker (31) w", "tool (40)", "other (40)"} <= set(names)
    assert data["restarts"] == [
        {"name": "cam (10, 20) cam", "runs": [[10, 0.0, 0.0], [20, 2.0, 4.0]]}
    ]


def test_a_topic_whose_publisher_left_the_window_list_is_gone_not_silent(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "windows"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 7_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(i * 1_000_000_000, 10.0, 20.0) for i in range(7)]
    for w in lines[5:]:  # the publisher's process ended and left the lists
        w["snap"]["processes"], w["snap"]["nodes"] = [], []
        cmd = w["snap"]["topics"][0]
        cmd["pub_hz"], cmd["publishers"] = 0.0, []
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    data = json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))
    cmd = next(t for t in data["topics"] if t["name"] == "/cmd")
    scan = next(t for t in data["topics"] if t["name"] == "/scan")
    assert cmd["states"][-2:] == [report.GONE, report.GONE] and cmd["dips"] == []
    assert report.GONE not in scan["states"], "a publisher orma never saw is not gone"


def test_power_rails_their_energy_and_why_a_source_is_missing(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "windows"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 2, "kernel": "6.8"},
        "started": {"mono_ns": 0, "real_ns": 0}, "ended": {"mono_ns": 4_000_000_000},
        "end_reason": "user_stop", "counts": {}, "probes_missing": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(i * 1_000_000_000, 10.0, 20.0) for i in range(4)]
    for i, w in enumerate(lines):
        rails = [{"source": "ina3221", "name": "VDD_IN", "watts": 6.0 * i}]
        if i != 2:
            rails.append({"source": "ina3221", "name": "VDD_SOC", "watts": 3.6})
        if i == 3:
            w["snap"]["window_ns"] = 1_040_000_000
        w["snap"]["host"]["power"] = {
            "rails": rails,
            "missing": [{"source": "rapl", "reason": "no RAPL"}],
        }
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    data = json.loads(re.search(r"const D = (\{.*?\});\n", out.read_text(), re.S).group(1))
    rails = {r["name"]: r for r in data["power"]["rails"]}
    assert rails["VDD_IN"]["watts"] == [6.0, 12.0, 18.0]
    # The last window is 1.04 s: the energy uses it, not the page's rounded 1.0.
    assert rails["VDD_IN"]["wh"] == round((6.0 + 12.0 + 18.0 * 1.04) / 3600, 6)
    # A window without the rail is not counted as 0 W: its energy is over the 2 s it had a value.
    assert rails["VDD_SOC"]["watts"] == [3.6, None, 3.6] and rails["VDD_SOC"]["seconds"] == 2.04
    assert data["power"]["missing"] == [["rapl", "no RAPL"]]


def test_a_window_without_a_rate_or_a_byte_count_is_not_0():
    rates = [10.0] * 12 + [None] + [10.0] * 3
    level, periodic, states, dips = report.topic_states(rates)
    assert periodic and dips == [] and states[12] == -1 and level == 10.0
    # Bytes of two interfaces when one has no count: unknown, not the other's alone.
    assert report.scaled(report.total([100.0, None]), 8) is None
    assert report.scaled(report.total([100.0, 50.0]), 8) == 1200.0


def test_the_page_sends_each_value_it_leaves_out_to_a_command_that_has_it():
    """The histograms reach `orma export --metric hists`; every metric named is one export has."""
    from orma_cli import cli, report_detail

    texts = [command for _, command in report.LEAVES_OUT] + list(
        report_detail.NOT_IN_REPORT.values()
    )
    hists = [t for t in texts if "histogram" in t] + [
        c for what, c in report.LEAVES_OUT if "histogram" in what
    ]
    assert hists and all("--metric hists" in t for t in hists), hists
    named = {m for t in texts for m in re.findall(r"--metric ([\w|.]+)", t)}
    for m in named:
        assert set(m.split("|")) - {"..."} <= set(cli.EXPORT_METRICS), m
