"""`orma report` on a small recording: names from the windows replace the ids of the analysis."""

import json

from orma_cli import report


def window(t_ns, cpu):
    return {
        "t_mono_ns": t_ns,
        "snap": {
            "t_mono_ns": t_ns,
            "processes": [{"pid": 41, "comm": "planner", "cpu_pct": cpu, "rss_bytes": 1 << 20}],
            "nodes": [{"id": "n:41:777:aa", "fqn": "/planner"}],
            "topics": [{"id": "topic:ros:/cmd", "name": "/cmd"}],
            "callbacks": [
                {"id": "c:41:777:ros:bb", "node": "n:41:777:aa", "kind": "sub",
                 "topic": "topic:ros:/cmd", "symbol": None},
            ],
            "executors": [],
            "host": {"cpu_mhz": [2000], "thermal": [{"name": "cpu-thermal", "temp_c": 50.0}]},
            "agent": {"collectd": {"cpu_pct": 1.0}, "ormad": None},
        },
    }  # fmt: skip


def test_report_names_the_analysis_ids(tmp_path):
    meta = {
        "options": {"name": "run1", "method": "auto", "kind": "events"},
        "host": {"hostname": "h", "arch": "aarch64", "cpus": 4, "kernel": "6.8"},
        "started": {"mono_ns": 0}, "ended": {"mono_ns": 3_000_000_000},
        "end_reason": "user_stop", "counts": {"p:41:777": {"events": 300, "lost": 0}},
        "methods_by_pid": {"41": "preload"}, "drops": {"shm_ring": 0}, "bytes": 1 << 20,
        "probes_missing": [], "gaps": [],
    }  # fmt: skip
    (tmp_path / "meta.json").write_text(json.dumps(meta))
    lines = [window(0, 900.0), window(1_000_000_000, 20.0), window(2_000_000_000, 30.0)]
    (tmp_path / "windows.jsonl").write_text("".join(json.dumps(w) + "\n" for w in lines))
    analysis = tmp_path / "analysis"
    analysis.mkdir()
    (analysis / "summary.csv").write_text(
        "table,entity,n,p50_ns,p90_ns,p99_ns,p999_ns,max_ns\n"
        "callback duration,c:41:0:ros:bb,100,1000000,2000000,150000000,150000000,160000000\n"
    )
    (analysis / "tails.csv").write_text(
        "table,entity,rank,ns,t_ns,cpu_mhz,thermal_max_c,throttle\n"
        "callback duration,c:41:0:ros:bb,1,160000000,1500000000,2000,50.0,\n"
    )
    out = tmp_path / "report.html"
    report.write(str(tmp_path), str(out))
    page = out.read_text()
    assert "/planner / sub(/cmd)" in page and "c:41:0:ros:bb" not in page
    assert 'class="n hot">150.00<' in page
    # The first window's piled-up rate is left out of the CPU maximum.
    assert '<td class="n">30.0</td>' in page and "900.0" not in page
