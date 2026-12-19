"""Rules a recording's values must keep with each other (design 20.17.8). A broken rule means a
count or a sample point is wrong somewhere, or the recording could not see something; each finding
names the window, the entity and the numbers."""

import json
import os
import statistics

from orma_client import view

SLACK_MSGS = 2  # a message counted on either side of a window boundary
SLACK_SHARE = 0.02
CPU_SHARE = 0.05  # CPU sampled at different points: /proc/stat, per-process, per-thread stat
CPU_POINTS = 2.0
TICK_S = 0.01  # a process's CPU is counted in clock ticks (USER_HZ 100): one each side per window
LONG_WINDOW = 3.0  # times the recording's median window
SUFFIXES = ("_pct", "_hz", "_bytes", "_bps", "_ns", "_count", "lost", "evicted", "takes")
SIGNED = {"unattributed_cpu_pct"}  # checked against the host's CPU instead
CPU_KEYS = {"cpu_pct", "shared_cpu_pct", "in_callback_cpu_pct", "rest_cpu_pct", "oncpu_pct"}
WALL_KEYS = {"busy_pct"}  # wall time of callbacks: several threads can run one node's

RULES = {
    "callback_without_take": "subscription callbacks ran in a window where the subscription took nothing",
    "callbacks_over_takes": "more subscription callbacks than takes",
    "taken_over_published": "a subscription took more than every publisher published",
    "observed_over_host": "the observed processes used more CPU than the whole host",
    "threads_over_process": "a process's threads used more CPU than the process",
    "nodes_over_process": "a process's nodes used more CPU than the process",
    "negative": "a count, rate, size or time below 0",
    "over_bound": "a percentage above its bound",
    "long_window": "a window much longer than the recording's usual one",
}


def over(a, b, share, points):
    return a > b * (1 + share) + points


def _walk(value, path, out):
    if isinstance(value, dict):
        for k, v in value.items():
            _walk(v, path + (k,), out)
    elif isinstance(value, list):
        for v in value:
            _walk(v, path, out)
    elif isinstance(value, (int, float)) and not isinstance(value, bool):
        out.append((path, value))


def window_findings(w, cpus, all_publishers, median_ns):
    """The broken rules of one window: (rule, entity, detail)."""
    out = []
    secs = w["window_ns"] / 1e9
    if median_ns and w["window_ns"] > LONG_WINDOW * median_ns:
        out.append(("long_window", "", f"{secs:.2f} s, usual {median_ns / 1e9:.2f} s"))
    subs = {(s["node"], s["topic"]): s for s in w.get("subscriptions", [])}
    topics = {t["id"]: t for t in w.get("topics", [])}
    for c in w.get("callbacks", []):
        s = subs.get((c.get("node"), c.get("topic")))
        if c.get("kind") != "sub" or s is None or c.get("hz") is None or s["recv_hz"] is None:
            continue
        if (s.get("intra_pct") or 0) > 0 or (c.get("intra_pct") or 0) > 0:
            continue  # intra-process deliveries do not pass the rmw take
        runs, takes = c["hz"] * secs, s["recv_hz"] * secs
        if runs > 0 and takes == 0:
            out.append(("callback_without_take", s["id"], f"{runs:.0f} callbacks, 0 takes"))
        elif over(runs, takes, SLACK_SHARE, SLACK_MSGS):
            out.append(
                ("callbacks_over_takes", s["id"], f"{runs:.0f} callbacks, {takes:.0f} takes")
            )
    if all_publishers:
        for s in w.get("subscriptions", []):
            published, taken, _ = view.counts(w, topics.get(s["topic"]), s)
            if published is not None and taken is not None:
                if over(taken, published, SLACK_SHARE, SLACK_MSGS):
                    out.append(("taken_over_published", s["id"],
                                f"{taken:.0f} taken, {published:.0f} published"))  # fmt: skip
    procs = [p for p in w.get("processes", []) if not p.get("exited")]
    host = ((w.get("host") or {}).get("usage") or {}).get("cpu_pct")
    seen = [p["cpu_pct"] for p in procs]
    tick = 100 * TICK_S / secs  # one tick of the window, in %
    if (
        host is not None
        and None not in seen
        and over(sum(seen), host, CPU_SHARE, CPU_POINTS + tick * len(seen))
    ):
        out.append(("observed_over_host", "", f"{sum(seen):.1f}% of the host's {host:.1f}%"))
    threads = {t["id"]: t.get("cpu_pct") for t in w.get("threads", [])}
    # A `wall_bound` node's CPU is its callbacks' wall time, an upper bound: only `sched` adds up.
    nodes = {
        n["id"]: n.get("cpu_pct") for n in w.get("nodes", []) if n.get("cpu_source") == "sched"
    }
    for p in procs:
        if p["cpu_pct"] is None:
            continue
        for rule, ids, table in (("threads_over_process", p.get("threads", []), threads),
                                 ("nodes_over_process", p.get("nodes", []), nodes)):  # fmt: skip
            values = [table.get(i) for i in ids if i in table]
            if (
                values
                and None not in values
                and over(sum(values), p["cpu_pct"], CPU_SHARE, CPU_POINTS + tick)
            ):
                out.append((rule, p["id"], f"{sum(values):.1f}% against {p['cpu_pct']:.1f}%"))
    host_cpus = len(((w.get("host") or {}).get("usage") or {}).get("cpus") or []) or cpus
    leaves = []
    _walk({k: v for k, v in w.items() if k not in ("t_mono_ns", "t_real_ns", "seq")}, (), leaves)
    flagged = set()
    for path, v in leaves:
        key = path[-1] if path else ""
        where = ".".join(path)
        if v < 0 and key not in SIGNED and key.endswith(SUFFIXES) and where not in flagged:
            flagged.add(where)
            out.append(("negative", where, f"{v}"))
        if key.endswith("_pct") and key not in SIGNED:
            # The host's usage is the whole machine's; a container's processes see `cpus`.
            n = host_cpus if path[:2] == ("host", "usage") else cpus
            bound = 100.0 * n if key in CPU_KEYS | WALL_KEYS else 100.0
            if key in WALL_KEYS and "executors" not in path and "nodes" not in path:
                bound = 100.0
            if v > bound * 1.01 and where not in flagged:
                flagged.add(where)
                out.append(("over_bound", where, f"{v:.1f}% above {bound:.0f}%"))
    return out


def check(directory):
    """Every broken rule of a recording: dicts of rule, window index, the window's end in s from the start,
    entity and detail; and the rules not checked, with why."""
    with open(os.path.join(directory, "meta.json")) as f:
        meta = json.load(f)
    path = os.path.join(directory, "windows.jsonl")
    cpus = (meta.get("host") or {}).get("cpus") or 1
    options = meta.get("options") or {}
    targets = options.get("targets") or {}
    # Only uprobes see every process; otherwise a publisher can be outside the recording.
    all_publishers = bool(targets.get("all")) and options.get("method") == "uprobe"
    skipped = []
    if not all_publishers:
        skipped.append(("taken_over_published",
                        "the recording may not observe every publisher (it needs --all with uprobe)"))  # fmt: skip

    def snaps():
        with open(path) as f:
            for line in f:
                yield json.loads(line)["snap"]

    lengths = [w["window_ns"] for w in snaps()]
    median_ns = statistics.median(lengths[1:]) if len(lengths) > 2 else None
    start = None
    found = []
    for i, w in enumerate(snaps()):
        start = w["t_mono_ns"] - w["window_ns"] if start is None else start
        if i == 0:
            continue  # the first window holds what piled up before the recording
        for rule, entity, detail in window_findings(w, cpus, all_publishers, median_ns):
            t = round((w["t_mono_ns"] - start) / 1e9, 1)
            found.append({"rule": rule, "window": i, "t_s": t, "entity": entity, "detail": detail})
    return found, skipped
