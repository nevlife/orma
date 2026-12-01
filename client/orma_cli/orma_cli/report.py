"""`orma report`: one self-contained HTML page of a recording. It reads meta.json, the windows
and the analysis CSVs (running orma-analyze first when they are missing) and names every entity
from the windows, since the analysis writes ids only."""

import csv
import html
import json
import os
import re
import subprocess
import sys

from orma_client import view

# Ids carry `<pid>:<process start>`; the analysis writes 0 for the start.
START = re.compile(r"\b([pncte]):(\d+):(\d+):")
TABLES = (
    "transport hop (publish -> take)",
    "take -> callback start",
    "dispatch wait (wake -> callback start)",
    "callback duration",
    "executor wait (wait -> wake)",
    "flow dwell (take -> publish)",
)
TOP = 15
COLORS = ("#1f77b4", "#d62728", "#2ca02c", "#9467bd", "#ff7f0e", "#8c564b", "#e377c2", "#17becf")

CSS = """
body { font: 14px system-ui, sans-serif; margin: 24px; color: #222; background: #fff; }
h1 { font-size: 22px; } h2 { font-size: 18px; margin-top: 32px; border-bottom: 1px solid #ccc; }
h3 { font-size: 15px; margin-top: 20px; }
table { border-collapse: collapse; margin: 8px 0; }
th, td { border: 1px solid #ddd; padding: 3px 8px; }
th { background: #f3f3f3; text-align: left; }
td.n { text-align: right; font-variant-numeric: tabular-nums; }
td.hot { background: #fde2e2; } td.warm { background: #fff3d6; }
.kv td:first-child { color: #555; }
.note { color: #666; }
svg text { font: 11px system-ui, sans-serif; fill: #444; }
"""


def norm(entity):
    return START.sub(lambda m: f"{m.group(1)}:{m.group(2)}:0:", entity)


class Names:
    """Entity names collected over the windows, keyed by the id without the process start."""

    def __init__(self):
        self.comm = {}
        self.node = {}
        self.callback = {}
        self.topic = {}
        self.executor_nodes = {}

    def add(self, w):
        for p in w["processes"]:
            self.comm[p["pid"]] = p["comm"]
        for n in w["nodes"]:
            self.node[norm(n["id"])] = n["fqn"]
        for t in w["topics"]:
            self.topic[t["id"]] = t["name"]
        labels = view.callback_labels(w)
        for c in w["callbacks"]:
            self.callback[norm(c["id"])] = (norm(c["node"]) if c["node"] else None, labels[c["id"]])
        for e in w["executors"]:
            self.executor_nodes[norm(e["id"])] = [norm(n) for n in e["nodes"]]

    def process(self, pid):
        return f"{self.comm.get(pid, '?')} ({pid})"

    def owner(self, entity):
        if entity in self.node:
            return self.node[entity]
        return f"{self.process(view.pid_of(entity))} unlinked"

    def name(self, entity):
        """A readable name for an id of the windows or of the analysis."""
        e = norm(entity)
        kind = e.split(":")[0]
        if kind == "topic":
            return self.topic.get(e, e.split(":", 2)[-1])
        if kind == "c":
            node, label = self.callback.get(e, (None, e))
            return f"{self.owner(node) if node else self.process(view.pid_of(e))} / {label}"
        if kind == "s":
            topic, node = e[2:].split("#", 1)
            return f"{self.name(topic)} -> {self.owner(node)}"
        if kind == "f":
            _, rest = e[2:].split(":", 1)
            node, inp, out = rest.split("#")
            return f"{self.owner(node)}: {self.name(inp)} -> {self.name(out)}"
        if kind == "e":
            nodes = ", ".join(self.owner(n) for n in self.executor_nodes.get(e, [])) or "-"
            return f"{self.process(view.pid_of(e))} executor [{nodes}]"
        if kind == "p":
            return self.process(view.pid_of(e))
        return entity


def windows(path):
    with open(path) as f:
        for line in f:
            yield json.loads(line)["snap"]


def collect(directory, names):
    """Per window: time and the values the timeline draws; per process: CPU and RSS."""
    series = {"t": [], "cpu_mhz": [], "temp_max": [], "collectd": [], "ormad": []}
    process_cpu = {}
    rss_max = {}
    t0 = None
    lines = windows(os.path.join(directory, "windows.jsonl"))
    # The first window carries what piled up before the recording, rates many times too high.
    names.add(
        next(lines, None)
        or {"processes": [], "nodes": [], "topics": [], "callbacks": [], "executors": []}
    )
    for i, w in enumerate(lines):
        names.add(w)
        t0 = t0 if t0 is not None else w["t_mono_ns"]
        series["t"].append((w["t_mono_ns"] - t0) / 1e9)
        host = w.get("host") or {}
        mhz = [m for m in host.get("cpu_mhz", []) if m is not None]
        series["cpu_mhz"].append(sum(mhz) / len(mhz) if mhz else None)
        temps = [z["temp_c"] for z in host.get("thermal", [])]
        series["temp_max"].append(max(temps) if temps else None)
        agent = w["agent"]
        series["collectd"].append(agent["collectd"]["cpu_pct"])
        series["ormad"].append((agent.get("ormad") or {}).get("cpu_pct"))
        for p in w["processes"]:
            process_cpu.setdefault(p["pid"], [None] * i).append(p["cpu_pct"])
            rss_max[p["pid"]] = max(rss_max.get(p["pid"], 0), p["rss_bytes"] or 0)
        for cpu in process_cpu.values():
            cpu.extend([None] * (i + 1 - len(cpu)))
        if i % 100 == 0:
            print(f"windows {i}", file=sys.stderr, flush=True)
    return series, process_cpu, rss_max, t0


def analysis(directory):
    out = os.path.join(directory, "analysis")
    if not os.path.exists(os.path.join(out, "summary.csv")):
        print("running orma-analyze (minutes for a long recording)", file=sys.stderr, flush=True)
        subprocess.run(["orma-analyze", directory], check=True, stdout=subprocess.DEVNULL)
    with open(os.path.join(out, "summary.csv")) as f:
        summary = list(csv.DictReader(f))
    with open(os.path.join(out, "tails.csv")) as f:
        tails = list(csv.DictReader(f))
    return summary, tails


def ms(ns):
    return "-" if ns in (None, "") else f"{int(ns) / 1e6:.2f}"


def heat(ns):
    if ns in (None, ""):
        return "n"
    value = int(ns)
    return "n hot" if value > 100_000_000 else "n warm" if value > 10_000_000 else "n"


def table(heads, rows, classes=None):
    out = ["<table><tr>" + "".join(f"<th>{html.escape(h)}</th>" for h in heads) + "</tr>"]
    for r, row in enumerate(rows):
        cells = []
        for c, cell in enumerate(row):
            cls = classes[r][c] if classes else ""
            cells.append(f'<td class="{cls}">{html.escape(str(cell))}</td>')
        out.append("<tr>" + "".join(cells) + "</tr>")
    return "\n".join(out) + "</table>"


def chart(title, t, lines, unit, marks=()):
    """An SVG line chart of `lines` [(label, values)] over `t` seconds; `marks` are times."""
    width, height, left, bottom = 960, 180, 50, 20
    values = [v for _, vs in lines for v in vs if v is not None]
    if not values or len(t) < 2:
        return f"<h3>{html.escape(title)}</h3><p class='note'>no data</p>"
    top = max(values) * 1.1 or 1
    span = t[-1] - t[0] or 1

    def x(s):
        return left + (s - t[0]) / span * (width - left - 10)

    def y(v):
        return height - bottom - v / top * (height - bottom - 10)

    parts = [f'<svg width="{width}" height="{height}" role="img">']
    parts.append(f'<line x1="{left}" y1="{y(0)}" x2="{width - 10}" y2="{y(0)}" stroke="#999"/>')
    for frac in (0.5, 1.0):
        parts.append(f'<text x="2" y="{y(top / 1.1 * frac) + 4}">{top / 1.1 * frac:.0f}</text>')
    for s in marks:
        parts.append(
            f'<line x1="{x(s)}" y1="10" x2="{x(s)}" y2="{y(0)}" stroke="#d62728" '
            'stroke-opacity="0.25"/>'
        )
    for k, (label, vs) in enumerate(lines):
        points = " ".join(f"{x(s):.1f},{y(v):.1f}" for s, v in zip(t, vs) if v is not None)
        color = COLORS[k % len(COLORS)]
        parts.append(
            f'<polyline fill="none" stroke="{color}" stroke-width="1.2" points="{points}"/>'
        )
        parts.append(
            f'<text x="{left + 8 + 180 * k}" y="12" style="fill:{color}">{html.escape(label)}</text>'
        )
    parts.append(f'<text x="{width - 60}" y="{height - 4}">{t[-1]:.0f} s</text></svg>')
    return f"<h3>{html.escape(title)} ({unit})</h3>" + "".join(parts)


def summary_section(meta, process_cpu, rss_max, names):
    started, ended = meta["started"], meta.get("ended") or meta["started"]
    seconds = (ended["mono_ns"] - started["mono_ns"]) / 1e9
    events = sum(c["events"] for c in meta["counts"].values())
    lost = sum(c["lost"] for c in meta["counts"].values())
    opts = meta["options"]
    extras = [k for k in ("bandwidth", "sched", "malloc", "gpu", "dds", "futex") if opts.get(k)]
    host = meta["host"]
    rows = [
        (
            "host",
            f"{host['hostname']}, {host['arch']}, {host['cpus']} CPUs, kernel {host['kernel']}",
        ),
        ("length", f"{seconds:.0f} s, end: {meta.get('end_reason') or '-'}"),
        ("method", f"{opts['method']}, kind {opts['kind']}, extras {', '.join(extras) or 'none'}"),
        ("events", f"{events}, lost {lost}"),
        ("drops", ", ".join(f"{k} {v}" for k, v in meta["drops"].items())),
        ("size", f"{meta['bytes'] / 2**20:.0f} MiB"),
        ("probes missing", ", ".join(m["point"] for m in meta["probes_missing"]) or "none"),
        ("gaps", len(meta["gaps"])),
    ]
    out = ["<h2>Recording</h2>", table(["", ""], rows).replace("<table>", '<table class="kv">')]
    procs = []
    for key, count in sorted(meta["counts"].items(), key=lambda kv: -kv[1]["events"]):
        pid = int(key.split(":")[1])
        cpu = [v for v in process_cpu.get(pid, []) if v is not None]
        procs.append(
            [names.process(pid), meta["methods_by_pid"].get(str(pid), "-"), count["events"]]
            + [f"{count['events'] / seconds:.0f}", count["lost"]]
            + [f"{sum(cpu) / len(cpu):.1f}" if cpu else "-", f"{max(cpu):.1f}" if cpu else "-"]
            + [f"{rss_max.get(pid, 0) / 2**20:.0f}"]
        )
    heads = [
        "process",
        "method",
        "events",
        "events/s",
        "lost",
        "CPU % mean",
        "CPU % max",
        "RSS MiB max",
    ]
    out += [
        "<h3>Processes</h3>",
        table(heads, procs, [["", "", "n", "n", "n", "n", "n", "n"]] * len(procs)),
    ]
    return "\n".join(out)


def tails_section(summary, tails, names, t0):
    out = [
        "<h2>Latency tails</h2>",
        "<p class='note'>Per interval, the entities with the largest p99, in ms. "
        "Red: over 100 ms, yellow: over 10 ms; executor wait is idle time and is not colored.</p>",
    ]
    for name in TABLES:
        rows = sorted((r for r in summary if r["table"] == name), key=lambda r: -int(r["p99_ns"]))
        if not rows:
            continue
        cells, classes = [], []
        for r in rows[:TOP]:
            stats = [r["p50_ns"], r["p90_ns"], r["p99_ns"], r["p999_ns"], r["max_ns"]]
            cells.append([names.name(r["entity"]), r["n"]] + [ms(v) for v in stats])
            # A long executor wait is an idle executor, not a delay.
            classes.append(["", "n"] + [heat(v) if "executor" not in name else "n" for v in stats])
        heads = ["entity", "n", "p50", "p90", "p99", "p99.9", "max"]
        out += [f"<h3>{html.escape(name)}</h3>", table(heads, cells, classes)]
    worst = sorted(tails, key=lambda r: -int(r["ns"]))[:30]
    cells = [
        [f"{(int(r['t_ns']) - t0) / 1e9:.1f}", r["table"], names.name(r["entity"]), ms(r["ns"])]
        + [r["cpu_mhz"], r["thermal_max_c"], r["throttle"] or "-"]
        for r in worst
    ]
    heads = ["t s", "interval", "entity", "ms", "CPU MHz", "max temp C", "throttle"]
    out += [
        "<h3>The 30 worst single cases</h3>",
        table(heads, cells, [["n", "", "", "n", "n", "n", ""]] * len(cells)),
    ]
    return "\n".join(out)


def timeline_section(series, process_cpu, tails, t0, names):
    t = series["t"]
    marks = sorted({(int(r["t_ns"]) - t0) / 1e9 for r in tails if int(r["ns"]) > 100_000_000})
    busiest = sorted(
        process_cpu.items(),
        key=lambda kv: -sum(v for v in kv[1] if v is not None),
    )[:6]
    return "\n".join(
        [
            "<h2>Timeline</h2>",
            "<p class='note'>One point per window. Red lines: cases over 100 ms.</p>",
            chart(
                "Busiest processes CPU", t, [(names.process(p), v) for p, v in busiest], "%", marks
            ),
            chart(
                "orma itself",
                t,
                [("orma-collectd", series["collectd"]), ("ormad", series["ormad"])],
                "% CPU",
                marks,
            ),
            chart("CPU clock, mean", t, [("MHz", series["cpu_mhz"])], "MHz", marks),
            chart("Hottest thermal zone", t, [("C", series["temp_max"])], "C", marks),
        ]
    )


def write(directory, output):
    directory = os.path.abspath(directory)
    with open(os.path.join(directory, "meta.json")) as f:
        meta = json.load(f)
    names = Names()
    series, process_cpu, rss_max, t0 = collect(directory, names)
    summary, tails = analysis(directory)
    t0 = meta["started"]["mono_ns"] if t0 is None else t0
    title = html.escape(meta["options"].get("name") or os.path.basename(directory))
    body = [
        f"<h1>orma report: {title}</h1>",
        summary_section(meta, process_cpu, rss_max, names),
        tails_section(summary, tails, names, t0),
        timeline_section(series, process_cpu, tails, t0, names),
    ]
    page = (
        f"<!doctype html><html><head><meta charset='utf-8'><title>{title}</title>"
        f"<style>{CSS}</style></head><body>" + "\n".join(body) + "</body></html>"
    )
    with open(output, "w") as f:
        f.write(page)
