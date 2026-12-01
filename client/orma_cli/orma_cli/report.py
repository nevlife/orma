"""`orma report`: one self-contained HTML page of a recording, laid out in the order of
a basic diagnosis: resources, topic rates, then for a chosen topic its publishers.
The page draws from data embedded as JSON; nothing is fetched."""

import html
import json
import os
import re
import sys

from orma_client import view

# Ids carry `<pid>:<process start>`; drop the start so ids of different sources meet.
START = re.compile(r"\b([pncte]):(\d+):(\d+):")
DIP = 0.5  # a window under this share of the topic's median rate is drawn as a dip
PERIODIC = 0.5  # a topic published in this share of the windows has a rate to keep


def norm(entity):
    return START.sub(lambda m: f"{m.group(1)}:{m.group(2)}:0:", entity)


def windows(path):
    with open(path) as f:
        for line in f:
            yield json.loads(line)["snap"]


def r1(value):
    return None if value is None else round(value, 1)


class Recording:
    """Per window, the values the page draws, and the names and links between entities."""

    def __init__(self):
        self.t = []
        self.series = {}
        self.comm = {}
        self.node = {}
        self.node_pid = {}
        self.topic = {}
        self.publishers = {}
        self.callbacks = {}
        self.flows = set()

    def put(self, key, value):
        values = self.series.setdefault(key, [])
        values.extend([None] * (len(self.t) - 1 - len(values)))
        values.append(r1(value))

    def get(self, key):
        values = self.series.get(key, [])
        return values + [None] * (len(self.t) - len(values))

    def add(self, w, t0):
        self.t.append(round((w["t_mono_ns"] - t0) / 1e9, 1))
        host = w.get("host") or {}
        mhz = [m for m in host.get("cpu_mhz", []) if m is not None]
        self.put("host:cpu_mhz", sum(mhz) / len(mhz) if mhz else None)
        temps = [z["temp_c"] for z in host.get("thermal", [])]
        self.put("host:temp", max(temps) if temps else None)
        for g in host.get("gpus", []):
            self.put(f"gpu:{g['index']}:util", g["util_pct"])
            if g.get("mem_total_bytes"):
                self.put(f"gpu:{g['index']}:mem", g["mem_used_bytes"] * 100 / g["mem_total_bytes"])
        self.put("host:cpu_sum", sum(p["cpu_pct"] or 0 for p in w["processes"]))
        self.put("orma:collectd", w["agent"]["collectd"]["cpu_pct"])
        for p in w["processes"]:
            self.comm[p["pid"]] = p["comm"]
            self.put(f"cpu:{p['pid']}", p["cpu_pct"])
            self.put(f"rss:{p['pid']}", (p["rss_bytes"] or 0) / 2**20)
        for n in w["nodes"]:
            self.node[norm(n["id"])] = n["fqn"]
            self.node_pid[norm(n["id"])] = n["pid"]
        for t in w["topics"]:
            if view.INFRA_TOPICS.fullmatch(t["name"]):
                continue
            self.topic[t["id"]] = t["name"]
            self.publishers.setdefault(t["id"], set()).update(norm(p) for p in t["publishers"])
            self.put(f"hz:{t['id']}", t["pub_hz"])
        labels = view.callback_labels(w)
        for c in w["callbacks"]:
            cid = norm(c["id"])
            node = norm(c["node"]) if c["node"] else None
            self.callbacks[cid] = (node, c["kind"], c["topic"], labels[c["id"]])
            self.put(f"cbhz:{cid}", c["hz"])
            d = c["duration"]
            self.put(f"cbms:{cid}", d and d["mean_ns"] / 1e6)
        for f in w["flows"]:
            self.flows.add((norm(f["node"]), f["input"], f["output"]))

    def process(self, pid):
        return f"{self.comm.get(pid, '?')} ({pid})"

    def owner(self, entity):
        if entity in self.node:
            return self.node[entity]
        return f"{self.process(view.pid_of(entity))} unlinked"

    def callback_name(self, cid):
        node, _, _, label = self.callbacks[cid]
        return f"{self.owner(node) if node else self.process(view.pid_of(cid))} / {label}"

    def publishing(self, topic, node):
        """The callbacks of `node` that publish `topic`: the subscriptions whose input flows to
        it, else, without a flow, the node's timers."""
        inputs = {i for n, i, o in self.flows if n == node and o == topic}
        cbs = [c for c, (n, _, _, _) in self.callbacks.items() if n == node]
        subs = [c for c in cbs if self.callbacks[c][2] in inputs]
        return subs or [c for c in cbs if self.callbacks[c][1] == "timer"]

    def upstream(self, topic, node):
        return sorted({i for n, i, o in self.flows if n == node and o == topic})


def topic_states(rates):
    """Per window: -1 before the first publish, 0 normal, 1 under 90%, 2 under half, 3 none of
    the topic's median rate; 4 published for an event topic. A topic slower than a few per second
    is judged on the mean over several windows, as one second holds one message or none.
    Returns the median rate, whether the topic is periodic, the states and the dip windows."""
    known = sorted(v for v in rates if v)
    if not known:
        return None, False, [], []
    first = next(i for i, v in enumerate(rates) if v)
    live = rates[first:]
    periodic = len(known) >= PERIODIC * len(live)
    median = known[len(known) // 2]
    if not periodic:
        states = [-1] * first + [4 if v else -1 for v in live]
        return median, False, states, []
    mean = sum(v or 0 for v in live) / len(live)
    span = max(1, min(30, int(3 / mean) + 1)) if mean else 1
    smooth = [
        sum(v or 0 for v in live[max(0, i - span + 1) : i + 1]) / min(span, i + 1)
        for i in range(len(live))
    ]
    level = sorted(smooth)[len(smooth) // 2]
    states = [-1] * first
    for v in smooth:
        states.append(3 if v == 0 else 2 if v < DIP * level else 1 if v < 0.9 * level else 0)
    return median, True, states, [i for i, st in enumerate(states) if st >= 2]


def build(directory):
    rec = Recording()
    lines = windows(os.path.join(directory, "windows.jsonl"))
    next(lines, None)  # the first window holds what piled up before the recording
    t0 = None
    for i, w in enumerate(lines):
        t0 = w["t_mono_ns"] if t0 is None else t0
        rec.add(w, t0)
        if i % 100 == 0:
            print(f"windows {i}", file=sys.stderr, flush=True)
    return rec


def publisher(rec, topic, node):
    pid = rec.node_pid.get(node, view.pid_of(node))
    callbacks = [
        {"name": rec.callback_name(c), "hz": rec.get(f"cbhz:{c}"), "ms": rec.get(f"cbms:{c}")}
        for c in rec.publishing(topic, node)
    ]
    upstream = [
        {"name": rec.topic[u], "hz": rec.get(f"hz:{u}")}
        for u in rec.upstream(topic, node)
        if u in rec.topic
    ]
    return {
        "node": rec.owner(node),
        "process": rec.process(pid),
        "cpu": rec.get(f"cpu:{pid}"),
        "callbacks": callbacks,
        "upstream": upstream,
    }


def page_data(rec, meta):
    """The JSON the page script draws."""
    cpus = meta["host"]["cpus"]
    procs = sorted(rec.comm, key=lambda p: -sum(v or 0 for v in rec.get(f"cpu:{p}")))
    processes = [{"name": rec.process(p), "cpu": rec.get(f"cpu:{p}")} for p in procs]
    topics = []
    for tid, name in rec.topic.items():
        rates = rec.get(f"hz:{tid}")
        median, periodic, states, dipped = topic_states(rates)
        if median:
            pubs = [publisher(rec, tid, n) for n in sorted(rec.publishers.get(tid, []))]
            topics.append(
                {
                    "name": name,
                    "median": round(median, 1),
                    "hz": rates,
                    "dips": dipped,
                    "states": states,
                    "periodic": periodic,
                    "publishers": pubs,
                }
            )
    topics.sort(key=lambda t: (not t["periodic"], -len(t["dips"]), t["name"]))
    machine = [None if v is None else round(v / cpus, 1) for v in rec.get("host:cpu_sum")]
    system = [
        {"name": f"observed CPU, % of {cpus} CPUs", "values": machine},
        {"name": "orma-collectd CPU, % of one", "values": rec.get("orma:collectd")},
        {"name": "CPU clock mean, MHz", "values": rec.get("host:cpu_mhz")},
        {"name": "hottest zone, C", "values": rec.get("host:temp")},
    ]
    for key in sorted(k for k in rec.series if k.startswith("gpu:")):
        _, index, what = key.split(":")
        system.append(
            {
                "name": f"GPU {index} {'util' if what == 'util' else 'memory'}, %",
                "values": rec.get(key),
            }
        )
    return {"t": rec.t, "system": system, "processes": processes, "topics": topics, "dip": DIP}


def info(meta):
    started, ended = meta["started"], meta.get("ended") or meta["started"]
    seconds = (ended["mono_ns"] - started["mono_ns"]) / 1e9
    events = sum(c["events"] for c in meta["counts"].values())
    lost = sum(c["lost"] for c in meta["counts"].values())
    host = meta["host"]
    opts = meta["options"]
    missing = ", ".join(sorted({m["point"] for m in meta["probes_missing"]})) or "none"
    return (
        f"{host['hostname']}, {host['cpus']} CPUs, kernel {host['kernel']} | {seconds:.0f} s, "
        f"end {meta.get('end_reason') or '-'} | method {opts['method']}, kind {opts['kind']} | "
        f"{events} events, lost {lost} | probes missing: {missing}"
    )


def write(directory, output):
    directory = os.path.abspath(directory)
    with open(os.path.join(directory, "meta.json")) as f:
        meta = json.load(f)
    rec = build(directory)
    data = json.dumps(page_data(rec, meta), separators=(",", ":"))
    title = html.escape(meta["options"].get("name") or os.path.basename(directory))
    with open(os.path.join(os.path.dirname(__file__), "report.html")) as f:
        template = f.read()
    page = (
        template.replace("{{title}}", title)
        .replace("{{info}}", html.escape(info(meta)))
        .replace("{{data}}", data.replace("</", "<\\/"))
    )
    with open(output, "w") as f:
        f.write(page)
