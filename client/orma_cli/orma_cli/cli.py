"""The orma command."""

import argparse
import collections
import contextlib
import csv
import io
import json
import os
import re
import shlex
import subprocess
import sys
import time

import argcomplete
import orma_client
from orma_client import OrmaError, view

METHODS = ("uprobe", "preload", "lttng")
LAUNCH_METHODS = ("preload", "lttng")
EXTRAS = orma_client.RECORD_SWITCHES
MONITOR_OPTIONS = ("gpu", "dds", "rmw", "futex", "loss", "chains", "latest_nodes")
EXPORT_METRICS = ("processes", "threads", "nodes", "executors", "callbacks", "topics")
EXPORT_METRICS += ("subscriptions", "flows", "spans", "chains", "host", "agent")
EXPORT_METRICS += ("other_processes", "hists")


def ns(value):
    if value is None:
        return "-"
    for unit, scale in (("s", 1e9), ("ms", 1e6), ("us", 1e3)):
        if value >= scale:
            return f"{value / scale:.1f}{unit}"
    return f"{value}ns"


def size(value):
    if value is None:
        return "-"
    for unit, scale in (("GiB", 1 << 30), ("MiB", 1 << 20), ("KiB", 1 << 10)):
        if value >= scale:
            return f"{value / scale:.1f}{unit}"
    # Rates are floats; byte counts are ints and print the same either way.
    return f"{value:.0f}B"


def num(value, fmt="{:.1f}"):
    if value is None:
        return "-"
    text = fmt.format(value)
    # A rate of -0.0, or a tiny negative that rounds to zero, reads as 0.
    return text[1:] if text.startswith("-") and float(text) == 0 else text


def lat(value):
    """p50, p90, p99, max."""
    if value is None:
        return ["-"] * 4
    return [ns(value[k]) for k in ("p50_ns", "p90_ns", "p99_ns", "max_ns")]


def p99(value):
    return "-" if value is None else ns(value["p99_ns"])


def table(title, headers, rows):
    if not rows:
        return
    print(title)
    cells = [headers] + [[str(c) for c in row] for row in rows]
    widths = [max(len(c) for c in column) for column in zip(*cells)]
    for row in cells:
        print("  " + "  ".join(c.ljust(w) for c, w in zip(row, widths)).rstrip())


OVERFLOW = [
    ("threads", "threads not traced (thread slots full)"),
    ("table", "samples not aggregated (thread table full)"),
    ("depth", "callbacks not timed (nested deeper than 16)"),
]


def print_process_warnings(w):
    for p in w["processes"]:
        overflow = p.get("overflow") or {}
        lost = [f"{overflow[k]} {what}" for k, what in OVERFLOW if overflow.get(k)]
        if lost:
            print(f"warning: pid {p['pid']} ({p['comm']}): {', '.join(lost)}")
        if p.get("flux_gpu_wedged") is not None:
            print(
                f"warning: pid {p['pid']} ({p['comm']}): flux GPU wedged (CUresult "
                f"{p['flux_gpu_wedged']}); its GPU channels refuse claims, loans and takes"
            )


def print_agent(w):
    a = w["agent"]
    ormad = a["ormad"]
    print(
        f"orma: collectd cpu {num(a['collectd']['cpu_pct'])}% rss {size(a['collectd']['rss_bytes'])}"
        f", ormad cpu {num(ormad and ormad['cpu_pct'])}% rss {size(ormad and ormad['rss_bytes'])}"
        f", shm files {a['shm']['files']} ring drops {a['shm']['ring_drops']}"
        f", probes missing {len(a['probes_missing'])}, collect {ns(a['collect_ns'])}"
    )


def node_rss(w, n):
    """The process's RSS, marked when the process holds more than this node."""
    p = next((p for p in w["processes"] if p["pid"] == n["pid"]), None)
    if p is None:
        return "-"
    return size(p["rss_bytes"]) + (" (shared)" if len(p["nodes"]) > 1 else "")


def restarted_cell(marks, pid):
    mark = marks.get(pid)
    return view.restart_text(mark).removeprefix("restarted ") if mark else "-"


def print_restarts(w, marks):
    """The observed processes that took the place of ended ones (design 20.17.11)."""
    for p in w["processes"]:
        if p["pid"] in marks:
            nodes = " ".join(n["fqn"] for n in w["nodes"] if n["pid"] == p["pid"])
            print(f"{p['comm']} ({p['pid']}) {nodes} {view.restart_text(marks[p['pid']])}")


def print_nodes(w, marks=None):
    marks = marks or {}
    table(
        "nodes",
        ["node", "pid", "cpu%", "source", "busy%", "cb Hz", "rss", "restarted"],
        [
            [n["fqn"], n["pid"], num(n["cpu_pct"]), n["cpu_source"], num(n["busy_pct"])]
            + [num(n["cb_hz"]), node_rss(w, n), restarted_cell(marks, n["pid"])]
            for n in w["nodes"]
        ],
    )
    print_process_warnings(w)


LAT_HEADS = ["p50", "p90", "p99", "max"]


def print_callbacks(w):
    labels = view.callback_labels(w)
    callbacks = view.callbacks_in_order(w)
    cuda = any(c.get("cuda") for c in callbacks)
    futex = any(c.get("futex_mean_ns") is not None for c in callbacks)
    table(
        "callbacks",
        ["callback", "node", "pid", "Hz", "expected"]
        + LAT_HEADS
        + ["dispatch p99"]
        + ["cuda api", "cuda sync"] * cuda
        + ["futex"] * futex,
        [
            [labels[c["id"]], view.owner_label(w, c["node"] or c["id"]), view.pid_of(c["id"])]
            + [num(c["hz"]), num(c["expected_hz"])]
            + lat(c["duration"])
            + [p99(c["dispatch"])]
            + cuda_cells(c.get("cuda")) * cuda
            + [ns(c.get("futex_mean_ns"))] * futex
            for c in callbacks
        ],
    )


def cuda_cells(use):
    return [ns(use["api_mean_ns"]), ns(use["sync_mean_ns"])] if use else ["-", "-"]


def rate(bps):
    return "-" if bps is None else size(bps) + "/s"


def print_subscriptions(w):
    topic = {t["id"]: t["name"] for t in w["topics"]}
    table(
        "subscriptions",
        ["topic", "node", "pid", "recv Hz", "loss%", "lost", "lost by"]
        + ["wake " + h for h in LAT_HEADS]
        + ["qos"],
        [
            [topic.get(s["topic"], s["topic"]), view.owner_label(w, s["node"])]
            + [view.pid_of(s["node"]), num(s["recv_hz"])]
            + [num(s["loss_pct"])]
            + [num(s["lost"], "{}"), view.lost_by(s) or "-"]
            + lat(s["wake"])
            + [view.qos_text(s.get("qos"))]
            for s in sorted(w["subscriptions"], key=lambda s: not s["node"].startswith("n:"))
        ],
    )


GPU_HEADS = ["gpu", "name", "util%", "mem", "clock", "temp", "power", "throttle"]
ENGINE_HEADS = ["engine", "clock", "powered%"]
CUDA_HEADS = ["pid", "comm", "calls Hz", "launch Hz", "memcpy", "alloc Hz", "errors", "gpu mem"]
CUDA_HEADS += ["sync " + h for h in LAT_HEADS] + ["pinned", "register Hz"]
COPY_HEADS = ["pid", "comm", "memory", "calls Hz", "rate", "sync GB/s", "async call"]
SPAN_HEADS = ["span", "parent", "callback", "node", "pid", "Hz"] + LAT_HEADS
CHAIN_HEADS = ["chain", "mode", "count"] + ["e2e " + h for h in LAT_HEADS]
CHAIN_HEADS += ["steps p99", "broken"]
THERMAL_HEADS = ["zone", "temp C"]
THROTTLE_HEADS = ["counter", "count"]
NET_HEADS = ["interface", "rx", "tx", "rx pps", "tx pps", "rx drops", "tx drops", "rx errors"]
NET_HEADS += ["tx errors"]
DISK_HEADS = ["disk", "read", "write"]
SHM_HEADS = ["shm", "files", "size", "allocated", "segments", "smallest", "largest"]


def unit(value, suffix, fmt="{:.0f}"):
    return "-" if value is None else fmt.format(value) + suffix


def host_of(w):
    return w.get("host") or {"cpu_mhz": [], "thermal": [], "throttle": {}, "net": [], "gpus": []}


def gpu_rows(w):
    return [
        [g["index"], g["name"], num(g["util_pct"])]
        + [f"{size(g['mem_used_bytes'])}/{size(g['mem_total_bytes'])}"]
        + [unit(g["clock_mhz"], "MHz"), unit(g["temp_c"], "C"), unit(g["power_w"], "W", "{:.1f}")]
        + [",".join(g["throttle"])]
        for g in host_of(w)["gpus"]
    ]


def cuda_rows(w):
    rows = []
    for p in w["processes"]:
        cuda = p.get("cuda")
        if cuda is None and p.get("gpu_mem_bytes") is None:
            continue
        cells = [p["pid"], p["comm"]]
        if cuda is None:
            cells += ["-"] * 5
        else:
            cells += [num(cuda["calls_hz"]), num(cuda["launch_hz"]), rate(cuda["memcpy_bps"])]
            cells += [num(cuda["alloc_hz"]), cuda["errors"]]
        pinned = cuda and cuda.get("pinned")
        held = ["-", "-"]
        if pinned:
            held = [size(pinned["pinned_bytes"]), num(pinned["register_hz"])]
        rows.append(cells + [size(p.get("gpu_mem_bytes"))] + lat(cuda and cuda["sync"]) + held)
    return rows


def copy_rows(w):
    """Each process's copies by the memory they touched (design 20.1.1)."""
    return [
        [p["pid"], p["comm"], k["kind"], num(k["calls_hz"]), rate(k["bps"])]
        + [num(k["sync_gbps"]), ns(k["async_call_mean_ns"])]
        for p in w["processes"]
        for k in (p.get("cuda") or {}).get("copies", [])
    ]


def unseen_pids(w):
    """Processes whose host memory outside the ranges orma saw is unknown, not pageable."""
    return [
        p["pid"]
        for p in w["processes"]
        if ((p.get("cuda") or {}).get("pinned") or {}).get("unseen")
    ]


def print_cuda(w):
    table("cuda", CUDA_HEADS, cuda_rows(w))
    table("copies", COPY_HEADS, copy_rows(w))
    late = unseen_pids(w)
    if late:
        pids = ", ".join(str(p) for p in late)
        print(f"  pid {pids}: memory calls made before gpu was on; their host copies read unknown")


def span_names(spans):
    """Names that repeat in one process with the same callback and parent get `#` and the last
    six digits of their key, the address of the name string at each begin."""
    seen = collections.Counter((s["pid"], s["name"], s["callback"], s["parent"]) for s in spans)
    names = {}
    for s in spans:
        key = re.search(r"@([0-9a-f]+)#", s["id"])
        repeated = seen[(s["pid"], s["name"], s["callback"], s["parent"])] > 1
        names[s["id"]] = f"{s['name']} #{key[1][-6:]}" if repeated and key else s["name"]
    return names


def span_rows(w):
    labels = view.callback_labels(w)
    names = span_names(w.get("spans", []))
    nodes = {n["id"]: n["fqn"] for n in w["nodes"]}
    return [
        [names[s["id"]], names.get(s["parent"], "-") if s["parent"] else "-"]
        + [labels.get(s["callback"], s["callback"]) if s["callback"] else "-"]
        + [nodes.get(s["node"], view.UNLINKED), s["pid"], num(s["hz"])]
        + lat(s["duration"])
        for s in w.get("spans", [])
    ]


def chain_rows(w):
    return [
        [c["name"], c["mode"], c["count"]]
        + lat(c["e2e"])
        + [" ".join(f"{t}:{p99(step)}" for t, step in zip(c["topics"][1:], c["steps"]))]
        + [c["broken"]]
        for c in w.get("chains", [])
    ]


def thermal_rows(w):
    return [[t["name"], f"{t['temp_c']:.1f}"] for t in host_of(w)["thermal"]]


def throttle_rows(w):
    return [[name, count] for name, count in host_of(w)["throttle"].items()]


def net_rows(w):
    return [
        [n["name"], rate(n["rx_bps"]), rate(n["tx_bps"]), num(n["rx_pps"]), num(n["tx_pps"])]
        + [n["rx_drops"], n["tx_drops"], n["rx_errors"], n["tx_errors"]]
        for n in host_of(w)["net"]
    ]


def cpu_line(w):
    cpus = host_of(w)["cpu_mhz"]
    mhz = [m for m in cpus if m is not None]
    if not mhz:
        return f"cpu MHz: - ({len(cpus)} cpus)"
    mean = sum(mhz) / len(mhz)
    return f"cpu MHz: min {min(mhz)} mean {mean:.0f} max {max(mhz)} ({len(cpus)} cpus)"


def udp_line(w):
    u = host_of(w).get("udp")
    if u is None:
        return "udp: -"
    return (
        f"udp: in errors {u['in_errors']}, rcvbuf errors {u['rcvbuf_errors']}"
        f", sndbuf errors {u['sndbuf_errors']}, no ports {u['no_ports']}"
    )


def memory_bus_line(w):
    bus = host_of(w).get("memory_bus")
    if bus is None:
        return "memory bus: -"
    line = f"memory bus: {bus['util_pct']:.1f}% of {bus['clock_mhz']}MHz"
    gbps = bus.get("gbps")
    return line if gbps is None else f"{line}, about {gbps:.1f} GB/s"


def cpu_use_line(w):
    """Busy CPU of the whole machine in % of one CPU, as process CPU % is."""
    u = host_of(w).get("usage")
    if u is None or u["cpu_pct"] is None:
        return "cpu use: -"
    return f"cpu use: {u['cpu_pct']:.1f}% of {len(u['cpus']) * 100}%"


def split_line(w):
    """The host's CPU by who used it (design 20.17.1): a missing part leaves the line without it."""
    o, u = w.get("other_processes"), host_of(w).get("usage")
    if o is None or u is None or u["cpu_pct"] is None:
        return None

    def total(values):
        values = list(values)
        return None if None in values else sum(values)

    parts = [
        ("observed", total(p["cpu_pct"] for p in w["processes"])),
        ("other named", total(p["cpu_pct"] for p in o["named"])),
        (f"rest ({o['rest_count']})", o["rest_cpu_pct"]),
        ("unattributed", o["unattributed_cpu_pct"]),
    ]
    text = ", ".join(f"{k} {'-' if v is None else f'{v:.1f}%'}" for k, v in parts)
    return f"cpu by process: {text} of {u['cpu_pct']:.1f}%"


OTHER_HEADS = ["pid", "comm", "cpu%", "rss"]
POWER_HEADS = ["source", "rail", "W"]


def power_rows(w):
    """Each sensor apart: one rail can hold another, so they are not added."""
    p = host_of(w).get("power") or {}
    rows = [[r["source"], r["name"], f"{r['watts']:.2f}"] for r in p.get("rails", [])]
    return rows + [[m["source"], "-", m["reason"]] for m in p.get("missing", [])]


def other_rows(w):
    o = w.get("other_processes")
    if o is None:
        return []
    rows = [[p["pid"], p["comm"], num(p["cpu_pct"]), size(p["rss_bytes"])] for p in o["named"]]
    return rows + [
        ["-", f"rest ({o['rest_count']})", num(o["rest_cpu_pct"]), size(o["rest_rss_bytes"])]
    ]


def memory_line(w):
    m = (host_of(w).get("usage") or {}).get("memory")
    if m is None:
        return "memory: -"
    used = m["total_bytes"] - m["available_bytes"]
    swap = m["swap_total_bytes"] - m["swap_free_bytes"]
    shmem = f", shmem {size(m['shmem_bytes'])}" if m.get("shmem_bytes") is not None else ""
    return (
        f"memory: {size(used)} of {size(m['total_bytes'])} used"
        f" ({used * 100 / m['total_bytes']:.1f}%), swap {size(swap)} of {size(m['swap_total_bytes'])}"
        f"{shmem}"
    )


def shm_line(w):
    s = (host_of(w).get("usage") or {}).get("dev_shm")
    if s is None:
        return "/dev/shm: -"
    more = f" (first {s['files']} files only)" if s["truncated"] else ""
    return (
        f"/dev/shm: {s['files']} files, {size(s['bytes'])}, "
        f"{size(s['allocated_bytes'])} allocated{more}"
    )


def shm_rows(w):
    groups = ((host_of(w).get("usage") or {}).get("dev_shm") or {}).get("groups", [])
    return [
        [g["name"], g["files"], size(g["bytes"]), size(g["allocated_bytes"]), g["segments"]]
        + [size(g["min_file_bytes"]), size(g["max_file_bytes"])]
        for g in groups
    ]


def disk_rows(w):
    disks = (host_of(w).get("usage") or {}).get("disks", [])
    return [[d["name"], rate(d["read_bps"]), rate(d["write_bps"])] for d in disks]


def engine_rows(w):
    return [
        [e["name"], unit(e["clock_mhz"], "MHz"), num(e["active_pct"])]
        for e in host_of(w).get("engines", [])
    ]


def print_host(w):
    if w.get("host") is None:
        return
    print(cpu_line(w))
    print(memory_bus_line(w))
    print(cpu_use_line(w))
    split = split_line(w)
    if split:
        print(split)
    print(memory_line(w))
    print(shm_line(w))
    table("shm", SHM_HEADS, shm_rows(w))
    table("disks", DISK_HEADS, disk_rows(w))
    table("other processes", OTHER_HEADS, other_rows(w))
    table("power", POWER_HEADS, power_rows(w))
    table("thermal", THERMAL_HEADS, thermal_rows(w))
    table("throttle", THROTTLE_HEADS, throttle_rows(w))
    table("net", NET_HEADS, net_rows(w))
    print(udp_line(w))
    table("gpus", GPU_HEADS, gpu_rows(w))
    table("engines", ENGINE_HEADS, engine_rows(w))


def print_spans(w):
    table("spans", SPAN_HEADS, span_rows(w))


def print_recordings(recordings):
    if not recordings:
        print("recordings: none")
    table(
        "recordings",
        ["id", "state", "kind", "methods", "elapsed", "size", "limits", "events", "lost"]
        + ["owner", "end", "dir"],
        [
            [r["id"], r["state"], r["kind"], ",".join(r["methods"]), f"{r['elapsed_s']:.0f}s"]
            + [size(r["bytes"])]
            + [f"{r['limits']['max_duration_s']}s/{size(r['limits']['max_bytes'])}"]
            + [r["totals"]["events"], r["totals"]["lost"]]
            + [f"{r['owner']['client']}:{r['owner']['pid']}@{r['owner']['host']}"]
            + [r.get("end_reason") or "-", r["dir"]]
            for r in recordings
        ],
    )


def print_show(t):
    table(
        "entities",
        ["entity", "events", "lost", "Hz"],
        [[e["id"], e["events"], e["lost"], num(e["hz"])] for e in t["entities"]],
    )
    for w in t["warnings"]:
        ids = f" ({', '.join(w['ids'])})" if w["ids"] else ""
        print(f"warning {w['kind']}: {w['text']}{ids}")
    s = t["totals"]
    print(
        f"total: {s['events']} events, {s['lost']} lost, {s['duration_s']:.1f}s, {size(s['bytes'])}"
    )
    detail = f" ({t['end_detail']})" if t["end_detail"] else ""
    print(f"end: {t['end_reason'] or '-'}{detail}")
    for m in t.get("event_lines", []):
        print(f"{clock(m['t_real_ns'])} [{m['level']}] {m['kind']}: {m['text']}")


def clock(t_real_ns):
    return time.strftime("%H:%M:%S", time.localtime(t_real_ns / 1e9))


def cmd_status(args):
    with orma_client.connect(start=False) as c:
        src, m = c.state["sources"], c.state["monitor"]
        selection = m["selection"]
        pids = " ".join(f"{p}:{m['method_by_pid'].get(str(p), 'auto')}" for p in selection["pids"])
        extra = "".join(f", {k}" for k in EXTRAS if m.get(k))
        names = "".join(
            f" {k} {selection[k]}" for k in ("node", "topic", "exclude") if k in selection
        )
        print(
            f"orma-collectd: {c.server['server']} {c.server['version']}, {orma_client.socket_path()}"
        )
        print(
            f"ormad: {src['ormad']}, lttng: {src['lttng']}, "
            f"preload processes: {src['preload_processes']}"
        )
        print(
            f"monitor: {'running' if m['running'] else 'idle'}, window {m['window_s']:g}s, "
            f"selection {'all' if selection['all'] else pids or 'none'}{names}{extra}"
        )
        for chain in m.get("chains", []):
            print(f"chain: {orma_client.format_chain(chain)}")
        if m.get("latest_nodes"):
            print(f"latest-input nodes: {' '.join(m['latest_nodes'])}")
        print_recordings(c.state["recordings"])
        c.request("subscribe", streams=["window"])
        w = next_window(c)
        print_executor_probes(w)
        print_agent(w)
        missing = w["agent"]["probes_missing"]
        rows = [[m["pid"] or "-", m["method"], m["point"], m["reason"]] for m in missing]
        table("probes missing", ["pid", "method", "point", "reason"], rows)
    return 0


def print_executor_probes(w):
    """The executor probes of each ROS process: stock, or stock and the rcl_executor core's."""
    rows = [
        f"{p['pid']} ({p['comm']}) {p['ros']['executor_probes']}"
        for p in w["processes"]
        if (p.get("ros") or {}).get("executor_probes")
    ]
    if rows:
        print(f"executor probes: {', '.join(rows)}")
    rows = [
        f"{p['pid']} ({p['comm']}) {'+'.join(p['ros']['delivery_probes'])}"
        for p in w["processes"]
        if (p.get("ros") or {}).get("delivery_probes")
    ]
    if rows:
        print(f"delivery probes: {', '.join(rows)}")


def exact(names):
    return "^(" + "|".join(map(re.escape, names)) + ")$"


def select(c, args, options=(), **names):
    """Subscribe, configure, and select these processes, names, or else all."""
    # First, so that the event lines `select` raises reach this client.
    c.request("subscribe", streams=["state", "window", "event_line"])
    pids = getattr(args, "pid", None) or []
    methods = getattr(args, "method", None) or []
    if methods and not pids:
        raise OrmaError("--method needs --pid")
    if len(methods) not in (0, 1, len(pids)):
        raise OrmaError("give --method once, or once per --pid")
    methods = methods * len(pids) if len(methods) == 1 else methods
    configure = {"window_s": getattr(args, "window", None)}
    configure.update((k, getattr(args, k, None)) for k in options)
    configure = {k: v for k, v in configure.items() if v is not None}
    if configure:
        c.request("configure", **configure)
    names = {k: v for k, v in names.items() if v}
    c.request(
        "select",
        all=not (pids or names),
        pids=pids,
        method_by_pid={str(p): m for p, m in zip(pids, methods)},
        **names,
    )


def print_event(m):
    print(f"[{m['level']}] {m['kind']}: {m['text']}", flush=True)


def watch(c, show):
    """Each window's header, then what `show` prints of it or `none`, until Ctrl-C."""
    try:
        while True:
            m = c.next_message()
            if m["type"] == "window":
                behind = " behind" if m["behind"] else ""
                print(f"window {m['seq']}  {m['window_ns'] / 1e9:g}s{behind}")
                out = io.StringIO()
                with contextlib.redirect_stdout(out):
                    show(m)
                print(out.getvalue() or "  none\n")
            elif m["type"] == "event_line":
                print_event(m)
            sys.stdout.flush()
    except KeyboardInterrupt:
        return 0


def of_nodes(w, nodes, infra=False):
    """`w` without the infrastructure entities, and with only the callbacks and subscriptions of
    these nodes."""
    w = view.visible(w, None, infra)
    ids = {n["id"] for n in w["nodes"] if n["fqn"] in nodes}
    return dict(
        w,
        nodes=[n for n in w["nodes"] if n["id"] in ids],
        callbacks=[c for c in w["callbacks"] if c["node"] in ids],
        subscriptions=[s for s in w["subscriptions"] if s["node"] in ids],
    )


def cmd_top(args):
    with orma_client.connect() as c:
        c.request("subscribe", streams=["window", "event_line"])
        if args.window is not None:
            c.request("configure", window_s=args.window)
        if args.json:
            try:
                while True:
                    print(json.dumps(next_window(c), separators=(",", ":")), flush=True)
            except KeyboardInterrupt:
                return 0

        def show(w):
            print_host(w)
            print_restarts(w, view.restart_marks(c.state, w))

        return watch(c, show)


def cmd_node_list(args):
    with orma_client.connect() as c:
        select(c, args)
        w = next_window(c)
    for name in sorted({n["fqn"] for n in w["nodes"]}):
        print(name)
    return 0


def cmd_node_info(args):
    with orma_client.connect() as c:
        select(c, args, node=exact([args.node]))
        w = next_window(c)
    shown = of_nodes(w, [args.node], args.infra)
    if not shown["nodes"]:
        raise OrmaError(f"{args.node}: not an observed node")
    labels = view.callback_labels(w)
    marks = view.restart_marks(c.state, w)
    for n in shown["nodes"]:
        p = next((p for p in w["processes"] if p["pid"] == n["pid"]), None)
        print(n["fqn"])
        print(f"  pid {n['pid']} ({p['comm'] if p else '-'}), rss {node_rss(w, n)}")
        if n["pid"] in marks:
            print(f"  {view.restart_text(marks[n['pid']])}")
        for kind, field in (("publishers", "publishers"), ("subscriptions", "subscribers")):
            topics = sorted(t["name"] for t in shown["topics"] if n["id"] in t[field])
            print(f"  {kind}: {len(topics)}")
            for name in topics:
                print(f"    {name}")
        callbacks = [labels[c["id"]] for c in shown["callbacks"] if c["node"] == n["id"]]
        print(f"  callbacks: {len(callbacks)}")
        for label in callbacks:
            print(f"    {label}")
    return 0


def cmd_node_cpu(args):
    with orma_client.connect() as c:
        select(c, args, node=args.nodes and exact(args.nodes))

        def show(w):
            marks = view.restart_marks(c.state, w)
            w = view.visible(w, None)
            if args.nodes:
                w = dict(w, nodes=[n for n in w["nodes"] if n["fqn"] in args.nodes])
            print_nodes(w, marks)

        return watch(c, show)


def cmd_node_cb(args):
    with orma_client.connect() as c:
        select(c, args, ("gpu", "futex"), node=exact([args.node]))

        def show(w):
            w = of_nodes(w, [args.node], args.infra)
            if args.callback:
                labels = view.callback_labels(w)
                callbacks = [c for c in w["callbacks"] if args.callback in labels[c["id"]]]
                w = dict(w, callbacks=callbacks)
            print_callbacks(w)

        return watch(c, show)


def cmd_node_cuda(args):
    args.gpu = True
    with orma_client.connect() as c:
        select(c, args, ("gpu",), node=args.nodes and exact(args.nodes))

        def show(w):
            if args.nodes:
                pids = {n["pid"] for n in w["nodes"] if n["fqn"] in args.nodes}
                w = dict(w, processes=[p for p in w["processes"] if p["pid"] in pids])
            print_cuda(w)

        return watch(c, show)


def cmd_node_sub(args):
    with orma_client.connect() as c:
        select(c, args, node=exact([args.node]))

        def show(w):
            w = of_nodes(w, [args.node], args.infra)
            if args.topic:
                ids = {t["id"] for t in w["topics"] if t["name"] == args.topic}
                w = dict(w, subscriptions=[s for s in w["subscriptions"] if s["topic"] in ids])
            print_subscriptions(w)

        return watch(c, show)


def cmd_span(args):
    with orma_client.connect() as c:
        select(c, args)

        def show(w):
            if args.names:
                w = dict(w, spans=[s for s in w["spans"] if s["name"] in args.names])
            print_spans(w)

        return watch(c, show)


def hz_cells(t, dds):
    return [num(t["pub_hz"]), num(t["expected_hz"]), num(t["drops"]["publish"], "{}")]


def delay_cells(t, dds):
    return lat(t["hop"]) + [p99(t.get("pub_to_dds")), p99(t.get("dds_write"))] * dds


# `orma topic` command: its columns, and the cells of one topic.
TOPIC_COLUMNS = {
    "hz": (["pub Hz", "expected", "drops"], hz_cells),
    "bw": (["bw", "msg size"], lambda t, dds: [rate(t["bw_bps"]), size(view.message_size(t))]),
    "delay": (["hop " + h for h in LAT_HEADS], delay_cells),
}


def print_topic_window(w, command, topics):
    by_name = {t["name"]: t for t in w["topics"]}
    heads, cells = TOPIC_COLUMNS[command]
    dds = command == "delay" and any(t.get("dds_write") or t.get("pub_to_dds") for t in w["topics"])
    heads = heads + ["pub to dds p99", "dds write p99"] * dds
    rows = [
        [name] + (cells(by_name[name], dds) if name in by_name else ["-"] * len(heads))
        for name in topics
    ]
    table("topics", ["topic"] + heads, rows)
    if command == "delay":
        print_rmw_calls(w, [by_name[n] for n in topics if n in by_name])


def print_rmw_calls(w, topics):
    """The rmw_publish of each topic, and the rmw_take_with_info that took of each subscription."""
    rows = [
        [t["name"], "publish", "-", "-"] + lat(t["rmw_publish"])
        for t in topics
        if t.get("rmw_publish")
    ]
    names = {t["id"]: t["name"] for t in topics}
    rows += [
        [names[s["topic"]], "take", view.owner_label(w, s["node"]), view.pid_of(s["node"])]
        + lat(s["rmw_take"])
        for s in w["subscriptions"]
        if s["topic"] in names and s.get("rmw_take")
    ]
    table("rmw calls", ["topic", "call", "node", "pid"] + LAT_HEADS, rows)


def print_topic_paths(w, topics):
    """Per delivery path (docs/instrumentation.md 2.13): takes and hop, then what each
    subscription spent from take to callback and how long it held the message."""
    secs = w["window_ns"] / 1e9
    by_name = {t["name"]: t for t in w["topics"]}
    rows, pubs = [], []
    for name in topics:
        t = by_name.get(name)
        for p in (t or {}).get("paths", []):
            rows.append([name, p["path"], num(p["takes"] / secs)] + lat(p["hop"]))
        if t and (t.get("loan_hold") or t.get("py_convert")):
            pubs.append([name, p99(t.get("loan_hold")), p99(t.get("py_convert"))])
    table("paths", ["topic", "path", "takes Hz"] + ["hop " + h for h in LAT_HEADS], rows)
    table("publishers", ["topic", "loan hold p99", "py convert p99"], pubs)
    ids = {by_name[n]["id"]: n for n in topics if n in by_name}
    subs = [
        [ids[s["topic"]], view.owner_label(w, s["node"]), view.pid_of(s["node"])]
        + [", ".join(p["path"] for p in s.get("paths", [])) or "-", num(s.get("loaned"), "{}")]
        + [ns((s.get("deliver") or {}).get("p50_ns")), p99(s.get("deliver"))]
        + [p99(s.get("py_convert")), p99(s.get("hold"))]
        for s in w["subscriptions"]
        if s["topic"] in ids
    ]
    heads = ["topic", "node", "pid", "paths", "loaned", "deliver p50", "deliver p99"]
    table("subscriptions", heads + ["py convert p99", "hold p99"], subs)


def percent(ratio):
    return "-" if ratio is None else f"{ratio * 100:.1f}"


# Of a subscription with --loss: all the messages it did not get, and that count split where the
# DDS can (design 20.16.4).
LOSSES = ("seq_lost", "transport_lost", "history_evicted")


def print_topic_loss(w, topics, totals):
    """Per subscription: publishes of the observed publishers and takes in this window, and the
    takes over the publishes since the start, accumulated in `totals` (orma_client.view.Ratio)."""
    by_id = {t["id"]: t for t in w["topics"] if t["name"] in topics}
    rows = []
    for s in w["subscriptions"]:
        t = by_id.get(s["topic"])
        if t is None:
            continue
        published, taken, usable = view.counts(w, t, s)
        total = totals.setdefault(s["id"], view.Ratio())
        losses = totals.setdefault(("losses", s["id"]), [0] * len(LOSSES))
        counted = total.windows
        total.add(published, taken, usable)
        # Over the same windows as the ratio.
        if total.windows > counted:
            for i, k in enumerate(LOSSES):
                losses[i] += s.get(k) or 0
        now = view.ratio(published, taken) if usable else None
        rows.append(
            [t["name"], view.owner_label(w, s["node"]), view.pid_of(s["node"])]
            + [num(published, "{:.0f}"), num(taken, "{:.0f}"), percent(now)]
            + [num(s["lost"], "{}"), view.lost_by(s) or "-"]
            + [f"{percent(total.value())} ({total.received:.0f}/{total.published:.0f})"]
            + [num(s.get(k), "{}") for k in LOSSES]
            + ["/".join("-" if s.get(k) is None else str(n) for k, n in zip(LOSSES, losses))]
            + [view.publisher_qos(t), view.qos_text(s.get("qos"))]
        )
    heads = ["topic", "node", "pid", "published", "taken", "taken %", "lost", "lost by"]
    heads += ["since start %"]
    heads += ["seq lost", "dds lost", "evicted", "since start seq/dds/evicted"]
    heads += ["publisher qos", "qos"]
    table("subscriptions", heads, rows)
    for t in by_id.values():
        warning = view.segment_warning(w, t)
        if warning:
            print(f"warning: {warning}")


def cmd_topic_watch(args):
    """Counted in the publishers and subscribers, not by subscribing as `ros2 topic` does."""
    with orma_client.connect() as c:
        select(c, args, ("dds", "rmw", "loss"), topic=exact(args.topics))
        if args.topic_command == "path":
            return watch(c, lambda w: print_topic_paths(w, args.topics))
        if args.topic_command == "loss":
            totals = {}
            return watch(c, lambda w: print_topic_loss(w, args.topics, totals))
        return watch(c, lambda w: print_topic_window(w, args.topic_command, args.topics))


def cmd_path(args):
    """Each way from one node to another, written so that it can be given to --chain; of a
    recording also every chain that its measured links make."""
    if (args.source is None) != (args.target is None):
        raise OrmaError("give both FROM and TO, or with --record neither")
    if args.record:
        from . import capa_draft

        _, windows = capa_draft.load(one_recording(args.record))
        w = view.merged([view.visible(s, None, args.infra) for s in windows])
        if args.source is None:
            return print_chains(w, args)
    elif args.source is None:
        raise OrmaError("give FROM and TO, or a recording with --record")
    else:
        with orma_client.connect() as c:
            select(c, args)
            w = view.visible(next_window(c), None, args.infra)
    paths, complete = view.find_paths(
        w, args.source, args.target, args.via, args.max_nodes, args.skip_node, args.skip_topic
    )
    if args.json:
        print(json.dumps({"paths": paths, "complete": complete}, ensure_ascii=False))
        return 0 if paths else 1
    if not paths:
        if not complete:
            raise OrmaError("search stopped before a path: narrow with --max-nodes or --skip-node")
        raise OrmaError(f"no path from {args.source} to {args.target}")
    for i, p in enumerate(paths, 1):
        print(f"{i}. {','.join(p['topics'])}")
        print(f"   {' -> '.join(p['nodes'])}")
        if p["unknown"]:
            print(f"   {p['unknown']} node(s) with no measured link from input to output")
    if not complete:
        print(f"more paths exist: only {len(paths)} shown, narrow with --via or --skip-node")
    return 0


def print_chains(w, args):
    chains, complete = view.linked_chains(w)
    if args.json:
        print(json.dumps({"chains": chains, "complete": complete}, ensure_ascii=False))
        return 0 if chains else 1
    if not chains:
        raise OrmaError("no node's input was seen to lead to its output: give FROM and TO")
    for i, c in enumerate(chains, 1):
        print(f"{i}. {','.join(c['topics'])}")
        print(f"   {' -> '.join(c['nodes'])}, {c['messages']} messages")
        for u in c["unlinked"]:
            print(
                f"   {u['node']} takes {c['topics'][-1]} and publishes {', '.join(u['publishes'])}: "
                "no link was measured, so the chain may go on there"
            )
    if not complete:
        print(f"more chains exist: only {len(chains)} shown, narrow with FROM and TO")
    return 0


def cmd_guide(_args):
    path = os.path.join(os.path.dirname(os.path.abspath(__file__)), "diagnosis.md")
    with open(path, encoding="utf-8") as f:
        print(f.read(), end="")
    return 0


def cmd_topic_list(args):
    with orma_client.connect() as c:
        select(c, args)
        w = view.visible(next_window(c), None, args.infra)
    for name in sorted({t["name"] for t in w["topics"]}):
        print(name)
    return 0


def cmd_topic_info(args):
    with orma_client.connect() as c:
        select(c, args, topic=exact([args.topic]))
        w = next_window(c)
    topics = [t for t in w["topics"] if t["name"] == args.topic]
    if not topics:
        raise OrmaError(f"{args.topic}: no observed publisher or subscriber")
    for t in topics:
        print(f"{t['name']}  transport {t['transport']}")
        taken = {s["node"]: view.qos_text(s.get("qos")) for s in w["subscriptions"]
                 if s["topic"] == t["id"]}  # fmt: skip
        for kind in ("publishers", "subscribers"):
            print(f"{kind}: {len(t[kind])}")
            for owner in t[kind]:
                qos = view.publisher_qos(t, owner) if kind == "publishers" else taken.get(owner)
                print(f"  {view.owner_label(w, owner)}  qos {qos or '-'}")
    return 0


def recording(state, record_id):
    return next((r for r in state["recordings"] if r["id"] == record_id), None)


def wait_end(c, record_id, status):
    """Until the recording leaves `recording`, or leaves the state after being in it. Prints the
    warnings and errors meanwhile."""
    seen = False
    while True:
        m = c.next_message()
        if m["type"] == "event_line" and m["level"] != "info":
            print_event(m)
        if m["type"] not in ("state", "window"):
            continue
        r = recording(c.state, record_id)
        seen = seen or r is not None
        if (r is not None and r["state"] != "recording") or (r is None and seen):
            return r
        if m["type"] == "window" and status and r is not None:
            print(
                f"{record_id} {r['elapsed_s']:.0f}s {size(r['bytes'])} "
                f"events {r['totals']['events']} lost {r['totals']['lost']}",
                flush=True,
            )


def cmd_record(args):
    targets = None
    if args.all or args.pid or args.node or args.topic or args.exclude:
        targets = orma_client.targets(args.all, args.pid or (), args.node, args.topic, args.exclude)
    options = {k: getattr(args, k) for k in orma_client.RECORD_OPTIONS}
    if args.full:
        # An option given off (--no-sched) stays off.
        options.update((k, True) for k in EXTRAS if options[k] is None)
    fields = orma_client.record_start(args.method, targets, **options)
    with orma_client.connect() as c:
        reply = c.request("record_start", **fields)
        record_id = reply["record_id"]
        print(f"recording {record_id} in {reply['dir']}", flush=True)
        if args.no_follow:
            return 0
        c.request("subscribe", streams=["state", "window", "event_line"])
        try:
            r = wait_end(c, record_id, True)
        except KeyboardInterrupt:
            c.request("record_stop", record_id=record_id)
            print(f"stopping {record_id}", flush=True)
            r = wait_end(c, record_id, False)
        print(f"{record_id} ended: {(r or {}).get('end_reason') or '-'}")
        print_show(c.request("record_show", record_id=record_id)["table"])
    return 0


def cmd_record_list(args):
    with orma_client.connect() as c:
        print_recordings(c.request("record_list")["recordings"])
    return 0


def cmd_record_stop(args):
    with orma_client.connect() as c:
        c.request("record_stop", record_id=args.record_id)
    print(f"stopped {args.record_id}")
    return 0


def one_recording(path):
    """The recording at `path`, or the only one under it."""
    from . import compare

    found = compare.recordings(path)
    if len(found) > 1:
        raise OrmaError(f"{path}: give one of its recordings:\n  " + "\n  ".join(found))
    return found[0]


def cmd_record_show(args):
    """A record id has no `/`; anything with one, or an existing directory, is a directory."""
    target = args.target
    if os.sep in target or os.path.isdir(target):
        fields = {
            "dir": one_recording(target) if os.path.isdir(target) else os.path.abspath(target)
        }
    else:
        fields = {"record_id": target}
    with orma_client.connect() as c:
        print_show(c.request("record_show", **fields)["table"])
    return 0


def cmd_analyze(args):
    options = [a for spec in args.chain for a in ("--chain", spec)]
    options += [a for node in args.latest_nodes for a in ("--latest-node", node)]
    options += ["--json"] if args.json else []
    options += ["--summary"] if args.summary else []
    for name, value in (("--only", args.only), ("--node", args.node)):
        options += [name, value] if value else []
    os.execvp("orma-analyze", ["orma-analyze", os.path.abspath(args.dir)] + options)


def cmd_compare(args):
    from . import compare

    sides = compare.groups(args.before, args.after)
    chosen = (args.chain, args.latest_nodes)
    body = compare.compare(*([compare.summarize(r, *chosen) for r in side] for side in sides))
    if args.json:
        print(json.dumps(body, ensure_ascii=False))
    else:
        compare.show(body, table)
    return 0


def cmd_capa_draft(args):
    from . import capa_draft

    recording = one_recording(args.dir)
    text = capa_draft.draft(recording, *capa_draft.load(recording), args.chain)
    if args.output is None:
        print(text, end="")
        return 0
    # "x": a finished chain file is not lost to a new draft.
    with open(args.output, "x") as f:
        f.write(text)
    print(f"{args.output}: {text.count(': TODO')} values to decide")
    return 0


def cmd_deadline(args):
    from orma_cli import deadline

    evaluate = args.deadline_command == "eval"
    if evaluate and args.limits:
        if args.chains or args.deadline_ms or args.thresholds or args.joint:
            raise OrmaError("--limits takes the chains, deadlines and constraints from its file")
    elif not (args.chains and args.deadline_ms) or evaluate and not args.thresholds:
        raise OrmaError("give --chain, --deadline-ms and --threshold, or --limits FILE")
    else:
        if len(args.deadline_ms) not in (1, len(args.chains)):
            raise OrmaError("give --deadline-ms once, or once per --chain in their order")
        if min(args.deadline_ms) <= 0 or args.bin_us <= 0:
            raise OrmaError("--deadline-ms and --bin-us must be above 0")
        ns = [round(x * 1e6) for x in args.deadline_ms]
        args.deadlines_ns = ns * len(args.chains) if len(ns) == 1 else ns
    args.bin_ns = args.bin_us * 1000
    try:
        return (
            deadline.build(args) if args.deadline_command == "build" else deadline.evaluation(args)
        )
    except ValueError as e:
        raise OrmaError(str(e)) from None


def print_alarm(m):
    """One late stage start, or an overdue stage that had not started at its limit; `seen` is how
    long after the publish, or the limit, it reached this command."""
    seen = time.monotonic_ns() - m["t_source_ns"] - m["elapsed_ns"]
    values = (m["elapsed_ns"], m["constraint_ns"], m["deadline_ns"], seen)
    start, limit, deadline, seen = (f"{v / 1e6:.1f} ms" for v in values)
    what = f"overdue, not started {start}" if m.get("overdue") else f"started {start}"
    print(
        f"{m['chain']} stage {m['stage']} ({m['topic']} -> {m['next_topic']}): {what} "
        f"after the source, limit {limit}, deadline {deadline}; seen {seen} later",
        flush=True,
    )


def cmd_deadline_watch(args):
    names = {c["name"] for c in args.chains}
    with orma_client.connect() as c:
        chains = c.state["monitor"].get("chains", [])
        kept = [x for x in chains if x["name"] not in names]
        try:
            c.request("configure", chains=kept + args.chains)
            c.request("subscribe", streams=["chain_alarm"])
            while True:
                m = c.next_message()
                if m["type"] == "chain_alarm" and m["chain"] in names:
                    print_alarm(m)
        except KeyboardInterrupt:
            return 0
        finally:
            c.request("configure", chains=chains)


def cmd_report(args):
    from orma_cli import report

    output = args.output or os.path.join(os.path.abspath(args.dir), "report.html")
    report.write(args.dir, output)
    print(f"wrote {output}")
    return 0


def cmd_export(args):
    with orma_client.connect() as c:
        c.request(
            "export",
            dir=os.path.abspath(args.dir),
            out=os.path.abspath(args.output),
            metrics=args.metric or [],
        )
    print(f"exported {args.output}")
    return 0


def cmd_check(args):
    if args.dir:
        return check_recording(args.dir)
    with orma_client.connect() as c:
        checks = c.request("selfcheck", duration_s=args.duration)["checks"]
    rows = [[x["item"], x["status"], x["detail"]] for x in checks]
    table("selfcheck", ["item", "status", "detail"], rows)
    return 1 if any(x["status"] == "fail" for x in checks) else 0


def check_recording(directory):
    """Exit 1 when a value of the recording breaks a rule with another (design 20.17.8)."""
    from orma_cli import consistency

    found, skipped = consistency.check(directory)
    rows = [[f["t_s"], f["rule"], f["entity"], f["detail"]] for f in found]
    table("broken rules", ["t s", "rule", "entity", "detail"], rows)
    for rule, why in skipped:
        print(f"not checked: {rule}: {why}")
    return 1 if found else 0


def cmd_run(args):
    command = args.command[1:] if args.command[:1] == ["--"] else args.command
    if not command:
        raise OrmaError("orma run needs a command after --")
    env = dict(os.environ)
    env.update(orma_client.environment(args.method, env))
    os.execvpe(command[0], command, env)


REACT_COUNT = 10
REACT_SEEN_WINDOWS = 5
REACT_SETTLE_WINDOWS = 2
REACT_NOTE = (
    "n and max are exact; p50 is the n-weighted mean of the window p50s (an estimate), "
    "p99 the largest window p99 (an upper bound)"
)


def merge_lat(lats):
    """Window latencies pooled: no window's p99 is exceeded by more than 1% of its samples, so
    none of the pooled ones exceed the largest p99 by more than 1% either."""
    lats = [x for x in lats if x and x["n"]]
    if not lats:
        return None
    n = sum(x["n"] for x in lats)
    return {
        "n": n,
        "p50_ns": round(sum(x["p50_ns"] * x["n"] for x in lats) / n),
        "p99_ns": max(x["p99_ns"] for x in lats),
        "max_ns": max(x["max_ns"] for x in lats),
    }


def react_selection(selection, methods, pid):
    """The selection that also sees the publisher; None when the current one already does."""
    if selection["all"]:
        return None
    if not (selection["pids"] or any(k in selection for k in ("node", "topic", "exclude"))):
        return {"all": True, "pids": [], "method_by_pid": {}}
    return dict(
        selection,
        pids=selection["pids"] + [pid],
        method_by_pid=dict(methods, **{str(pid): "preload"}),
    )


def react_publisher(args, env):
    count = args.count if args.count is not None else (None if args.bag else REACT_COUNT)
    command = [sys.executable, "-m", "orma_cli.react_publisher", "--input", args.input]
    command += ["--type", args.type, "--period", str(args.period)]
    command += ["--bag", os.path.abspath(args.bag)] if args.bag else ["--msg", args.msg]
    command += [] if count is None else ["--count", str(count)]
    # Its own session: Ctrl-C reaches only orma react, which then ends it.
    return subprocess.Popen(
        command,
        env=env,
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        text=True,
        start_new_session=True,
    )


def next_window(c):
    while True:
        m = c.next_message()
        if m["type"] == "window":
            return m


def react_windows(c, publisher, name):
    """The chain rows of `name` from when the publisher starts until it has ended and
    REACT_SETTLE_WINDOWS more windows have passed."""
    ready, seen = time.monotonic_ns(), 0
    while True:
        w = next_window(c)
        if w["t_mono_ns"] < ready:
            continue
        if any(p["pid"] == publisher.pid for p in w["processes"]):
            break
        seen += 1
        if seen == REACT_SEEN_WINDOWS:
            raise OrmaError(
                f"orma-collectd does not see the publisher (pid {publisher.pid}) after "
                f"{seen} windows"
            )
    publisher.stdin.write("go\n")
    publisher.stdin.flush()
    rows, settle = [], 0
    while settle < REACT_SETTLE_WINDOWS:
        w = next_window(c)
        rows += [x for x in w.get("chains", []) if x["name"] == name]
        settle += publisher.poll() is not None
    return rows


def cmd_react(args):
    name = f"react-{os.getpid()}"
    chain = {"name": name, "topics": [args.input] + args.output, "mode": "first"}
    env = dict(os.environ)
    env.update(orma_client.environment("preload", env))
    with orma_client.connect() as c:
        c.request("subscribe", streams=["state", "window"])
        monitor = c.state["monitor"]
        chains, selection = monitor.get("chains", []), monitor["selection"]
        publisher = react_publisher(args, env)
        select = react_selection(selection, monitor["method_by_pid"], publisher.pid)
        try:
            c.request("configure", chains=chains + [chain])
            if select is not None:
                c.request("select", **select)
            if publisher.stdout.readline() != "ready\n":
                raise OrmaError(f"the publisher ended with {publisher.wait()}")
            rows = react_windows(c, publisher, name)
            published = publisher.stdout.read().strip()
        finally:
            publisher.kill()
            publisher.wait()
            c.request("configure", chains=chains)
            if select is not None:
                c.request("select", method_by_pid=monitor["method_by_pid"], **selection)
    steps = [merge_lat(row["steps"][k] for row in rows) for k in range(len(chain["topics"]) - 1)]
    count, broken = sum(r["count"] for r in rows), sum(r["broken"] for r in rows)
    results = [
        [k + 1, topic, s["n"] if s else 0] + [s and s[f] for f in ("p50_ns", "p99_ns", "max_ns")]
        for k, (topic, s) in enumerate(zip(chain["topics"][1:], steps))
    ]
    print(f"{name} (first): {' -> '.join(chain['topics'])}, {published}")
    table(
        "steps",
        ["step", "topic", "n", "p50", "p99", "max"],
        [r[:3] + [ns(v) for v in r[3:]] for r in results],
    )
    print(f"count {count}, broken {broken}")
    print(f"note: {REACT_NOTE}")
    if args.output_csv:
        with open(args.output_csv, "w", newline="") as out:
            writer = csv.writer(out)
            writer.writerow(["step", "topic", "n", "p50_ns", "p99_ns", "max_ns", "count", "broken"])
            for r in results:
                writer.writerow(r[:3] + ["" if v is None else v for v in r[3:]] + [count, broken])
    return 0


def cmd_env(args):
    for name, value in orma_client.environment(args.method, os.environ).items():
        print(f"export {name}={shlex.quote(value)}")
    return 0


def chain_arg(text):
    try:
        return orma_client.parse_chain(text)
    except OrmaError as e:
        raise argparse.ArgumentTypeError(str(e)) from None


def chain_file(path):
    """The chains of an `orma deadline build` file."""
    try:
        with open(path) as f:
            return json.load(f)["chains"]
    except (OSError, ValueError, KeyError, TypeError) as e:
        raise argparse.ArgumentTypeError(f"{path}: {e}") from None


def add_monitor_options(p, chains=True):
    p.add_argument("--gpu", action="store_const", const=True, help="CUDA driver calls")
    p.add_argument("--dds", action="store_const", const=True, help="DDS write calls")
    p.add_argument("--rmw", action="store_const", const=True, help="rmw publish and take calls")
    p.add_argument("--futex", action="store_const", const=True, help="futex waits (ormad)")
    p.add_argument(
        "--loss", action="store_const", const=True, help="DDS sample loss and history drops"
    )
    if not chains:
        return
    p.add_argument(
        "--chain",
        dest="chains",
        type=chain_arg,
        action="append",
        metavar="NAME=T1,T2,...[:first]",
        help="an end-to-end chain over these topics; replaces the chains",
    )
    p.add_argument(
        "--chain-file",
        dest="chains",
        type=chain_file,
        action="extend",
        metavar="FILE",
        help="chains with a deadline, from orma deadline build",
    )
    p.add_argument(
        "--latest-node",
        dest="latest_nodes",
        action="append",
        metavar="REGEX",
        help="link this node's outputs to its latest inputs",
    )


def analyze_chain_options(p):
    p.add_argument(
        "--chain",
        action="append",
        default=[],
        metavar="NAME=T1,T2,...[:first]",
        help="instead of the recording's own chains",
    )
    p.add_argument(
        "--latest-node",
        dest="latest_nodes",
        action="append",
        default=[],
        metavar="REGEX",
        help="link this node's outputs to its latest inputs, instead of the recording's own",
    )


INFRA_HELP = "also /rosout, /parameter_events, ros_discovery_info, parameter services"


def from_window(names):
    """A completer: `names(window, parsed_args)` of orma-collectd's next window, or nothing when
    orma-collectd is not running (a completer must not fail or start it)."""

    def complete(prefix, parsed_args, **_):
        try:
            with orma_client.connect(start=False) as c:
                c.request("subscribe", streams=["window"])
                return sorted(set(names(view.visible(next_window(c)), parsed_args)))
        except (OrmaError, OSError):
            return []

    return complete


NODES = from_window(lambda w, _: (n["fqn"] for n in w["nodes"]))
TOPICS = from_window(lambda w, _: (t["name"] for t in w["topics"]))
SPANS = from_window(lambda w, _: (s["name"] for s in w["spans"]))


def node_callbacks(w, args):
    labels = view.callback_labels(w)
    return (labels[c["id"]] for c in of_nodes(w, [args.node])["callbacks"])


def node_topics(w, args):
    w = of_nodes(w, [args.node])
    ids = {s["topic"] for s in w["subscriptions"]}
    return (t["name"] for t in w["topics"] if t["id"] in ids)


def record_ids(prefix, parsed_args, **_):
    try:
        with orma_client.connect(start=False) as c:
            return [r["id"] for r in c.state["recordings"]]
    except (OrmaError, OSError):
        return []


def add_target_options(p, window=True):
    p.add_argument(
        "--pid",
        type=int,
        action="append",
        help="a process started without orma run; uprobe needs ormad",
    )
    p.add_argument("--method", choices=METHODS, action="append")
    if window:
        p.add_argument("--window", type=float, metavar="S")


def parser():
    p = argparse.ArgumentParser(
        prog="orma",
        description="orma: ROS 2 and flux observation",
        epilog="To find why a system is slow or loses frames, read `orma guide` first.",
    )
    sub = p.add_subparsers(dest="command", required=True)

    sub.add_parser("status", help="orma-collectd, ormad, selection, recordings").set_defaults(
        run=cmd_status
    )

    sub.add_parser(
        "guide", help="how to find why a system is slow or loses frames, step by step"
    ).set_defaults(run=cmd_guide)

    m = sub.add_parser(
        "top", help="the machine: CPU clocks, memory bus, temperatures, network, GPUs, engines"
    )
    m.add_argument("--window", type=float, metavar="S")
    m.add_argument("--json", action="store_true", help="each window message, one per line")
    m.set_defaults(run=cmd_top)

    n = sub.add_parser("node", help="per-node values: CPU, callbacks, subscriptions")
    nsub = n.add_subparsers(dest="node_command", required=True)
    x = nsub.add_parser("list", help="the nodes of the observed processes")
    add_target_options(x, window=False)
    x.set_defaults(run=cmd_node_list)
    x = nsub.add_parser("info", help="pid, RSS, topics and callbacks of a node")
    x.add_argument("node", metavar="NODE").completer = NODES
    x.add_argument("--infra", action="store_true", help=INFRA_HELP)
    x.set_defaults(run=cmd_node_info)
    x = nsub.add_parser("cpu", help="CPU, busy time, callback rate and RSS")
    x.add_argument("nodes", nargs="*", metavar="NODE").completer = NODES
    add_target_options(x)
    x.set_defaults(run=cmd_node_cpu)
    x = nsub.add_parser("cb", help="each callback's rate, duration and dispatch wait")
    x.add_argument("node", metavar="NODE").completer = NODES
    cb = x.add_argument(
        "callback", nargs="?", metavar="CB", help="callbacks whose label contains CB"
    )
    cb.completer = from_window(node_callbacks)
    add_target_options(x)
    x.add_argument("--infra", action="store_true", help=INFRA_HELP)
    x.add_argument("--gpu", action="store_const", const=True, help="CUDA driver calls")
    x.add_argument("--futex", action="store_const", const=True, help="futex waits (ormad)")
    x.set_defaults(run=cmd_node_cb)
    x = nsub.add_parser("cuda", help="CUDA driver calls, copies by memory and pinned memory")
    x.add_argument("nodes", nargs="*", metavar="NODE").completer = NODES
    add_target_options(x)
    x.set_defaults(run=cmd_node_cuda)
    x = nsub.add_parser("sub", help="each subscription's receive rate, loss and wake latency")
    x.add_argument("node", metavar="NODE").completer = NODES
    x.add_argument("topic", nargs="?", metavar="TOPIC").completer = from_window(node_topics)
    add_target_options(x)
    x.add_argument("--infra", action="store_true", help=INFRA_HELP)
    x.set_defaults(run=cmd_node_sub)

    x = sub.add_parser("span", help="the spans marked in code: orma::Span, @span")
    x.add_argument("names", nargs="*", metavar="NAME").completer = SPANS
    add_target_options(x)
    x.set_defaults(run=cmd_span)

    t = sub.add_parser("topic", help="per-topic values, measured in the publishers and subscribers")
    tsub = t.add_subparsers(dest="topic_command", required=True)
    for name, text in (
        ("hz", "publish calls per second, and the publishes dropped"),
        ("bw", "bytes published per second"),
        ("delay", "publish to take, with --dds the DDS write, with --rmw the rmw calls"),
        ("path", "takes and hop per delivery path, take to callback, message hold"),
        ("loss", "takes over publishes per subscription: this window and since the start"),
    ):
        x = tsub.add_parser(name, help=text)
        x.add_argument("topics", nargs="+", metavar="TOPIC").completer = TOPICS
        x.add_argument("--window", type=float, metavar="S")
        if name == "delay":
            x.add_argument("--dds", action="store_const", const=True, help="also the DDS write")
            x.add_argument(
                "--rmw", action="store_const", const=True, help="also rmw_publish and rmw_take"
            )
        if name == "loss":
            x.add_argument(
                "--loss", action="store_const", const=True, help="also the DDS's own counts"
            )
        x.set_defaults(run=cmd_topic_watch)
    x = tsub.add_parser("list", help="the topics of the observed processes")
    x.add_argument("--infra", action="store_true", help=INFRA_HELP)
    x.set_defaults(run=cmd_topic_list)
    x = tsub.add_parser("info", help="transport, publishers and subscribers")
    x.add_argument("topic", metavar="TOPIC").completer = TOPICS
    x.set_defaults(run=cmd_topic_info)

    x = sub.add_parser("path", help="the ways from one node to another, for --chain")
    x.add_argument("source", nargs="?", metavar="FROM").completer = NODES
    x.add_argument("target", nargs="?", metavar="TO").completer = NODES
    x.add_argument(
        "--record",
        metavar="DIR",
        help="in a recording; without FROM and TO, every chain its measured links make",
    )
    x.add_argument("--json", action="store_true", help="one JSON object")
    x.add_argument("--via", action="append", default=[], metavar="NODE", help="must pass this node")
    x.add_argument("--max-nodes", type=int, default=16, metavar="N", help="longest path, in nodes")
    x.add_argument("--skip-node", action="append", default=[], metavar="NODE")
    x.add_argument("--skip-topic", action="append", default=[], metavar="TOPIC")
    x.add_argument("--infra", action="store_true", help=INFRA_HELP)
    x.set_defaults(run=cmd_path)

    r = sub.add_parser("record", help="start a recording; list, stop, show")
    r.add_argument("--method", choices=("auto",) + METHODS)
    who = r.add_mutually_exclusive_group()
    who.add_argument("--all", action="store_true")
    who.add_argument("--pid", type=int, action="append")
    r.add_argument("--node", metavar="REGEX").completer = NODES
    r.add_argument("--topic", metavar="REGEX").completer = TOPICS
    r.add_argument("--exclude", metavar="REGEX")
    r.add_argument("--kind", choices=("events", "windows"))
    r.add_argument(
        "-o", dest="dir", metavar="DIR", help="create the recording's directory under DIR"
    )
    r.add_argument("--name")
    r.add_argument("--max-duration", dest="max_duration_s", type=int, metavar="S")
    r.add_argument("--max-size", dest="max_bytes", type=int, metavar="BYTES")
    r.add_argument("--split-size", dest="split_bytes", type=int, metavar="BYTES")
    r.add_argument("--split-duration", dest="split_duration_s", type=int, metavar="S")
    r.add_argument("--cache", dest="cache_bytes", type=int, metavar="BYTES")
    r.add_argument("--compression", choices=("none", "zstd"))
    r.add_argument("--bandwidth", action="store_const", const=True)
    r.add_argument("--sched", action=argparse.BooleanOptionalAction)
    r.add_argument("--malloc", action="store_const", const=True)
    r.add_argument("--pss", action="store_const", const=True, help="each process's PSS")
    add_monitor_options(r)
    r.add_argument("--full", action="store_true", help=f"all of {', '.join(EXTRAS)}")
    r.add_argument("--no-follow", action="store_true")
    r.set_defaults(run=cmd_record)
    rsub = r.add_subparsers(dest="record_command")
    rsub.add_parser("list").set_defaults(run=cmd_record_list)
    stop = rsub.add_parser("stop")
    stop.add_argument("record_id").completer = record_ids
    stop.set_defaults(run=cmd_record_stop)
    show = rsub.add_parser("show")
    show.add_argument("target", metavar="ID_OR_DIR")
    show.set_defaults(run=cmd_record_show)

    a = sub.add_parser(
        "analyze", help="split a recording into transport, wakeup, dispatch and callback intervals"
    )
    a.add_argument("dir", help="a recording's directory, or one that holds a single recording")
    analyze_chain_options(a)
    a.add_argument("--json", action="store_true", help="one JSON object, times in ns")
    parts = a.add_mutually_exclusive_group()
    parts.add_argument(
        "--summary",
        action="store_true",
        help="chain steps, slowest callbacks, subscription loss, and what was not measured",
    )
    parts.add_argument(
        "--only",
        metavar="SECTION,...",
        help="of transport, callbacks, executors, subscriptions, flows, spans, chains, nodes",
    )
    a.add_argument("--node", metavar="REGEX", help="of the rows of nodes, those of these nodes")
    a.set_defaults(run=cmd_analyze)

    c = sub.add_parser(
        "compare", help="the chains' latency of two groups of recordings, over each group's runs"
    )
    for side in ("before", "after"):
        c.add_argument(
            f"--{side}",
            nargs="+",
            required=True,
            metavar="DIR",
            help="recordings, or directories whose every recording is a run",
        )
    analyze_chain_options(c)
    c.add_argument("--json", action="store_true", help="one JSON object, times in ns")
    c.set_defaults(run=cmd_compare)

    f = sub.add_parser(
        "capa-draft", help="the start of a capa chain file, with the values to decide as TODO"
    )
    f.add_argument("dir", help="a recording's directory, or one that holds a single recording")
    f.add_argument(
        "--chain",
        type=chain_arg,
        action="append",
        default=[],
        metavar="NAME=T1,T2,...[:first]",
        help="instead of the recording's own chains",
    )
    f.add_argument("-o", "--output", metavar="FILE", help="a new file (default: stdout)")
    f.set_defaults(run=cmd_capa_draft)

    x = sub.add_parser("deadline", help="early deadline miss constraints of a chain")
    dsub = x.add_subparsers(dest="deadline_command", required=True)
    for name, text in (
        ("build", "the stage constraints, as a file for record --chain-file"),
        ("eval", "early alarms on held-out instances, per threshold"),
    ):
        d = dsub.add_parser(name, help=text)
        d.add_argument("csv", metavar="CHAINS_CSV", help="analysis/chains.csv of orma analyze")
        d.add_argument(
            "--chain",
            dest="chains",
            type=chain_arg,
            action="append",
            required=name == "build",
            metavar="NAME=T1,T2,...[:first]",
            help="a chain of the CSV; several to judge together with --joint",
        )
        d.add_argument(
            "--deadline-ms",
            type=float,
            action="append",
            required=name == "build",
            metavar="MS",
            help="once, or once per --chain in their order",
        )
        joint = "judge the stages that several chains share before they split together"
        d.add_argument(
            "--joint",
            action="store_true",
            help=joint if name == "build" else f"also {joint}, a second row per threshold",
        )
        d.add_argument("--bin-us", type=int, default=100, metavar="US", help="default 100")
        d.set_defaults(run=cmd_deadline)
    w = dsub.add_parser("watch", help="print each late stage start as it happens, until Ctrl-C")
    w.add_argument("chains", type=chain_file, metavar="FILE", help="from orma deadline build")
    w.set_defaults(run=cmd_deadline_watch)
    build, evaluate = dsub.choices["build"], dsub.choices["eval"]
    build.add_argument("--threshold", required=True, metavar="TH|MIN-MAX:job|MIN-MAX:time")
    build.add_argument("-o", dest="output", required=True, metavar="FILE")
    build.add_argument(
        "--no-overdue",
        action="store_true",
        help="alarm only at late publishes, not when a stage has not started by its constraint",
    )
    evaluate.add_argument(
        "--threshold", dest="thresholds", action="append", metavar="TH|MIN-MAX:job|MIN-MAX:time"
    )
    evaluate.add_argument(
        "--limits",
        metavar="FILE",
        help="check every instance with the chains and constraints of an orma deadline build file",
    )
    evaluate.add_argument(
        "--train", type=float, default=0.5, metavar="SHARE", help="built on, default 0.5"
    )

    x = sub.add_parser("report", help="one HTML page of a recording: summary, tails, timeline")
    x.add_argument("dir")
    x.add_argument("-o", dest="output", metavar="FILE", help="default DIR/report.html")
    x.set_defaults(run=cmd_report)

    e = sub.add_parser("export", help="CSV of a recording")
    e.add_argument("dir")
    e.add_argument("-o", dest="output", required=True)
    e.add_argument("--metric", action="append", choices=EXPORT_METRICS)
    e.set_defaults(run=cmd_export)

    s = sub.add_parser(
        "check", help="check this machine's assumptions (selfcheck), or a recording's values"
    )
    s.add_argument("dir", nargs="?", help="a recording: check its values against each other")
    s.add_argument("--duration", type=float, default=10.0, metavar="S")
    s.set_defaults(run=cmd_check)

    x = sub.add_parser("run", help="run a command with the method's environment")
    x.add_argument("--method", choices=LAUNCH_METHODS, default="preload")
    x.add_argument("command", nargs=argparse.REMAINDER)
    x.set_defaults(run=cmd_run)

    x = sub.add_parser("react", help="publish test messages and time the first outputs")
    x.add_argument("--input", required=True, metavar="TOPIC")
    x.add_argument("--type", required=True, metavar="PKG/msg/TYPE")
    source = x.add_mutually_exclusive_group(required=True)
    source.add_argument("--msg", metavar="YAML")
    source.add_argument("--bag", metavar="DIR", help="the bag's messages on the input topic")
    x.add_argument("--output", required=True, action="append", metavar="TOPIC")
    x.add_argument(
        "--count", type=int, metavar="N", help=f"default {REACT_COUNT}, or the whole bag"
    )
    x.add_argument("--period", type=float, default=1.0, metavar="S")
    x.add_argument("-o", dest="output_csv", metavar="CSV")
    x.set_defaults(run=cmd_react)

    x = sub.add_parser("env", help="print the method's environment as shell exports")
    x.add_argument("--method", choices=LAUNCH_METHODS, default="preload")
    x.set_defaults(run=cmd_env)
    return p


def main(argv=None):
    p = parser()
    argcomplete.autocomplete(p)
    args = p.parse_args(argv)
    try:
        return args.run(args)
    except (OrmaError, OSError) as e:
        print(f"orma: {e}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 130
