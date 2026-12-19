"""`orma report`: one self-contained HTML page of a recording, in the order of a basic
diagnosis: resources, processes, topic rates, and for a chosen topic whether it was published,
received and handled. The page draws from data embedded as JSON."""

import html
import json
import os
import re
import sys

from orma_client import view

# Ids carry `<pid>:<process start>`; drop the start so ids of different sources meet.
START = re.compile(r"\b([pncte]):(\d+):(\d+):")
DIP = 0.5  # a window under this share of the topic's usual rate is a dip
PERIODIC = 0.5  # a topic published in this share of the windows has a rate to keep
# Nodes a library makes inside a process (tf2's listener, rqt's own); they name no program.
HELPER_NODE = re.compile(r".*/(transform_listener_impl_[0-9a-f]+|rqt_gui_py_node_\d+)$")
BURST = 1.5  # a subscriber taking this many times the published rate takes a backlog
# Subscriber verdicts per window, in the page's legend order.
NONE, NORMAL, FEWER, BEHIND, BURSTING, DROPPED = -1, 0, 1, 2, 3, 4


def norm(entity):
    return START.sub(lambda m: f"{m.group(1)}:{m.group(2)}:0:", entity)


def windows(path):
    with open(path) as f:
        for line in f:
            yield json.loads(line)["snap"]


def r1(value):
    return None if value is None else round(value, 1)


def ms(lat, field="max_ns"):
    return None if not lat else lat[field] / 1e6


class Recording:
    """Per window, the values the page draws, and the names and links between entities."""

    def __init__(self):
        self.t0 = None
        self.t = []
        self.series = {}
        self.comm = {}
        self.node = {}
        self.node_pid = {}
        self.topic = {}
        self.publishers = {}
        self.subscribers = {}
        self.callbacks = {}
        self.flows = set()
        self.pss = set()
        # Per subscription, window index to (published, received, usable).
        self.counts = {}
        self.publisher_qos, self.subscription_qos = {}, {}
        self.segment_warning = {}

    def put(self, key, value):
        values = self.series.setdefault(key, [])
        values.extend([None] * (len(self.t) - 1 - len(values)))
        values.append(r1(value))

    def get(self, key):
        values = self.series.get(key, [])
        return values + [None] * (len(self.t) - len(values))

    def add(self, w):
        self.t0 = w["t_mono_ns"] if self.t0 is None else self.t0
        self.t.append(round((w["t_mono_ns"] - self.t0) / 1e9, 1))
        self._host(w)
        for p in w["processes"]:
            self.comm[p["pid"]] = p["comm"]
            self.put(f"cpu:{p['pid']}", p["cpu_pct"])
            self.put(f"rss:{p['pid']}", (p["rss_bytes"] or 0) / 2**20)
            if p.get("pss_bytes") is not None:
                self.pss.add(p["pid"])
                self.put(f"pss:{p['pid']}", p["pss_bytes"] / 2**20)
        for n in w["nodes"]:
            node = norm(n["id"])
            self.node[node], self.node_pid[node] = n["fqn"], n["pid"]
            self.put(f"ncpu:{node}", n.get("cpu_pct"))
        for t in w["topics"]:
            if view.INFRA_TOPICS.fullmatch(t["name"]):
                continue
            self.topic[t["id"]] = t["name"]
            self.publishers.setdefault(t["id"], set()).update(norm(p) for p in t["publishers"])
            for p in t.get("publisher_qos", []):
                owner = p["publisher"]
                self.publisher_qos[t["id"], norm(owner)] = view.publisher_qos(t, owner)
            self.put(f"hz:{t['id']}", t["pub_hz"])
            warning = view.segment_warning(w, t)
            if warning:
                self.segment_warning[t["id"]] = warning
            size = view.message_size(t)
            self.put(f"size:{t['id']}", None if size is None else size / 2**10)
        topics = {t["id"]: t for t in w["topics"]}
        for s in w["subscriptions"]:
            node = norm(s["node"])
            key = f"{s['topic']}#{node}"
            self.subscribers.setdefault(s["topic"], set()).add(node)
            if s.get("qos"):
                self.subscription_qos[key] = view.qos_text(s["qos"])
            self.put(f"recv:{key}", s["recv_hz"])
            self.put(f"seqlost:{key}", s.get("seq_lost"))
            self.put(f"tlost:{key}", s.get("transport_lost"))
            self.put(f"evict:{key}", s.get("history_evicted"))
            self.counts.setdefault(key, {})[len(self.t) - 1] = view.counts(
                w, topics.get(s["topic"]), s
            )
            self.put(f"lost:{key}", s["lost"])
            self.put(f"hop:{key}", ms(s["hop"]))
            self.put(f"take:{key}", ms(s.get("deliver")))
        labels = view.callback_labels(w)
        for c in w["callbacks"]:
            cid = norm(c["id"])
            node = norm(c["node"]) if c["node"] else None
            self.callbacks[cid] = (node, c["kind"], c["topic"], labels[c["id"]])
            self.put(f"cbhz:{cid}", c["hz"])
            self.put(f"cbmax:{cid}", ms(c["duration"]))
        for f in w["flows"]:
            self.flows.add((norm(f["node"]), f["input"], f["output"]))

    def _host(self, w):
        host = w.get("host") or {}
        mhz = [m for m in host.get("cpu_mhz", []) if m is not None]
        self.put("host:cpu_mhz", sum(mhz) / len(mhz) if mhz else None)
        temps = [z["temp_c"] for z in host.get("thermal", [])]
        self.put("host:temp", max(temps) if temps else None)
        for g in host.get("gpus", []):
            self.put(f"gpu:{g['index']}:util", g.get("util_pct"))
            if g.get("mem_total_bytes"):
                self.put(f"gpu:{g['index']}:mem", g["mem_used_bytes"] * 100 / g["mem_total_bytes"])
            self.put(f"gpu:{g['index']}:clock", g.get("clock_mhz"))
            self.put(f"gpu:{g['index']}:power", g.get("power_w"))
        net = host.get("net", [])
        if net:
            self.put("host:rx", sum(n.get("rx_bps") or 0 for n in net) * 8 / 1e6)
            self.put("host:tx", sum(n.get("tx_bps") or 0 for n in net) * 8 / 1e6)
            faults = ("rx_drops", "tx_drops", "rx_errors", "tx_errors")
            self.put("host:net_faults", sum(n[k] for n in net for k in faults))
        udp = host.get("udp")
        if udp:
            self.put("host:udp_rcvbuf", udp["rcvbuf_errors"])
            self.put("host:udp_in", udp["in_errors"])
        usage = host.get("usage") or {}
        self.put("host:cpu_all", usage.get("cpu_pct"))
        m = usage.get("memory")
        if m:
            self.put("host:mem", (m["total_bytes"] - m["available_bytes"]) * 100 / m["total_bytes"])
        shm = usage.get("dev_shm")
        if shm:
            self.put("host:shm", shm["allocated_bytes"] / 2**20)
        disks = usage.get("disks", [])
        if disks:
            self.put("host:disk_read", sum(d["read_bps"] for d in disks) / 2**20)
            self.put("host:disk_write", sum(d["write_bps"] for d in disks) / 2**20)
        self.put("host:cpu_sum", sum(p["cpu_pct"] or 0 for p in w["processes"]))
        self.put("orma:collectd", w["agent"]["collectd"]["cpu_pct"])

    def process(self, pid):
        """`comm (pid)`, then its first node: an interpreter's comm (python3) names no program."""
        nodes = sorted(self.node[n] for n, p in self.node_pid.items() if p == pid)
        nodes = [n for n in nodes if not HELPER_NODE.match(n)] or nodes
        node = (
            f" {nodes[0].lstrip('/')}" + (f" +{len(nodes) - 1}" if len(nodes) > 1 else "")
            if nodes
            else ""
        )
        return f"{self.comm.get(pid, '?')} ({pid}){node}"

    def owner(self, entity):
        if entity in self.node:
            return self.node[entity]
        return f"{self.process(view.pid_of(entity))} unlinked"

    def pid(self, node):
        return self.node_pid.get(node, view.pid_of(node))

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

    def taking(self, topic, node):
        return [c for c, (n, _, t, _) in self.callbacks.items() if n == node and t == topic]

    def upstream(self, topic, node):
        return sorted({i for n, i, o in self.flows if n == node and o == topic})


def topic_states(rates):
    """Per window: -1 before the first publish, 0 normal, 1 under 90%, 2 under half, 3 none of
    the topic's usual rate; 4 published, 5 silent for an event topic. A topic slower than a few per second
    is judged on the mean over several windows, as one second holds one message or none.
    Returns the median the states compare against, whether the topic is periodic, the states
    and the dip windows."""
    known = sorted(v for v in rates if v)
    if not known:
        return None, False, [], []
    first = next(i for i, v in enumerate(rates) if v)
    live = rates[first:]
    periodic = len(known) >= PERIODIC * len(live)
    median = known[len(known) // 2]
    if not periodic:
        return median, False, [-1] * first + [4 if v else 5 for v in live], []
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
    return level, True, states, [i for i, st in enumerate(states) if st >= 2]


def verdicts(published, received, lost, usual):
    """Per window, why a subscriber took what it took: fewer published, behind (took under half
    of what was published, nothing lost), bursting (took a backlog), dropped (lost in two windows
    in a row or more; a single window's loss can be a message counted across a window boundary)."""

    def lost_at(i):
        return 0 <= i < len(lost) and (lost[i] or 0) > 0

    out = []
    for i, (p, r) in enumerate(zip(published, received)):
        if p is None or r is None:
            out.append(NONE)
        elif usual and p < DIP * usual:
            out.append(FEWER)
        elif lost_at(i) and (lost_at(i - 1) or lost_at(i + 1)):
            out.append(DROPPED)
        elif p and r > BURST * p:
            out.append(BURSTING)
        elif p and r < DIP * p:
            out.append(BEHIND)
        else:
            out.append(NORMAL)
    return out


def build(directory):
    rec = Recording()
    lines = windows(os.path.join(directory, "windows.jsonl"))
    next(lines, None)  # the first window holds what piled up before the recording
    for i, w in enumerate(lines):
        rec.add(w)
        if i % 100 == 0:
            print(f"windows {i}", file=sys.stderr, flush=True)
    return rec


def publisher(rec, tid, node, index):
    return {
        "node": rec.owner(node),
        "proc": index.get(rec.pid(node)),
        "qos": rec.publisher_qos.get((tid, node)),
        "callbacks": [
            {"name": rec.callback_name(c), "hz": rec.get(f"cbhz:{c}"), "max": rec.get(f"cbmax:{c}")}
            for c in rec.publishing(tid, node)
        ],
        "upstream": [
            {"name": rec.topic[u], "hz": rec.get(f"hz:{u}")}
            for u in rec.upstream(tid, node)
            if u in rec.topic
        ],
    }


def receive_ratio(by_window, n):
    """Per window the takes over the publishes in %, and over the whole recording the ratio
    and the counts it came from (orma_client.view.Ratio)."""
    total, per_window = view.Ratio(), []
    for i in range(n):
        published, received, usable = by_window.get(i, (None, None, False))
        total.add(published, received, usable)
        r = view.ratio(published, received) if usable else None
        per_window.append(None if r is None else r1(r * 100))
    value = total.value()
    return per_window, {
        "pct": None if value is None else round(value * 100, 2),
        "published": round(total.published),
        "received": round(total.received),
        "windows": total.windows,
    }


def subscriber(rec, tid, node, index, rates, usual):
    key = f"{tid}#{node}"
    recv, lost = rec.get(f"recv:{key}"), rec.get(f"lost:{key}")
    cbs = rec.taking(tid, node)
    ratio, total = receive_ratio(rec.counts.get(key, {}), len(rec.t))
    return {
        "node": rec.owner(node),
        "proc": index.get(rec.pid(node)),
        "qos": rec.subscription_qos.get(key),
        "recv": recv,
        "ratio": ratio,
        "total": total,
        "seq_lost": rec.get(f"seqlost:{key}"),
        "transport_lost": rec.get(f"tlost:{key}"),
        "history_evicted": rec.get(f"evict:{key}"),
        "lost": lost,
        "hop": rec.get(f"hop:{key}"),
        "take": rec.get(f"take:{key}"),
        "cbmax": rec.get(f"cbmax:{cbs[0]}") if cbs else None,
        "verdict": verdicts(rates, recv, lost, usual),
    }


def page_data(rec, meta):
    """The JSON the page script draws. Processes are referred to by their index."""
    pids = sorted(rec.comm, key=lambda p: -sum(v or 0 for v in rec.get(f"cpu:{p}")))
    index = {p: i for i, p in enumerate(pids)}
    processes = [
        {
            "name": rec.process(p),
            "cpu": rec.get(f"cpu:{p}"),
            "rss": rec.get(f"rss:{p}"),
            "mem": rec.get(f"pss:{p}" if p in rec.pss else f"rss:{p}"),
            "mem_kind": "PSS" if p in rec.pss else "RSS",
            "nodes": sorted(rec.node[n] for n, pid in rec.node_pid.items() if pid == p),
        }
        for p in pids
    ]
    topics = []
    for tid, name in rec.topic.items():
        rates = rec.get(f"hz:{tid}")
        median, periodic, states, dipped = topic_states(rates)
        if not median:
            continue
        usual = median if periodic else None
        topics.append(
            {
                "name": name,
                "median": round(median, 1),
                "hz": rates,
                "size": rec.get(f"size:{tid}"),
                "warning": rec.segment_warning.get(tid),
                "dips": dipped,
                "states": states,
                "periodic": periodic,
                "publishers": [
                    publisher(rec, tid, n, index) for n in sorted(rec.publishers.get(tid, []))
                ],
                "subscribers": [
                    subscriber(rec, tid, n, index, rates, usual)
                    for n in sorted(rec.subscribers.get(tid, []))
                ],
            }
        )
    topics.sort(key=lambda t: (not t["periodic"], -len(t["dips"]), t["name"]))
    system = [
        {"key": key, "values": rec.get(key)}
        for key in ("host:cpu_all", "host:mem")
        if any(v is not None for v in rec.get(key))
    ]
    system += [
        {"key": "cpu", "values": rec.get("host:cpu_sum")},
        {"key": "clock", "values": rec.get("host:cpu_mhz")},
        {"key": "temp", "values": rec.get("host:temp")},
    ]
    for key in sorted(k for k in rec.series if k.startswith("gpu:")):
        if any(v is not None for v in rec.get(key)):
            system.append({"key": key, "values": rec.get(key)})
    for key in ("host:shm", "host:disk_read", "host:disk_write", "host:rx", "host:tx") + (
        "host:net_faults",
        "host:udp_rcvbuf",
        "host:udp_in",
    ):
        if key in rec.series:
            system.append({"key": key, "values": rec.get(key)})
    system.append({"key": "collectd", "values": rec.get("orma:collectd")})
    started = meta["started"]
    start = (started["real_ns"] + ((rec.t0 or started["mono_ns"]) - started["mono_ns"])) / 1e9
    return {"t": rec.t, "start": start, "info": info(meta), "system": system,
            "processes": processes, "topics": topics, "dip": DIP}  # fmt: skip


def info(meta):
    """The recording's facts the page header shows."""
    started, ended = meta["started"], meta.get("ended") or meta["started"]
    counts = meta["counts"].values()
    host, opts = meta["host"], meta["options"]
    return {
        "host": host["hostname"],
        "cpus": host["cpus"],
        "kernel": host["kernel"],
        "seconds": round((ended["mono_ns"] - started["mono_ns"]) / 1e9),
        "end": meta.get("end_reason") or "-",
        "method": opts["method"],
        "kind": opts["kind"],
        "events": sum(c["events"] for c in counts),
        "lost": sum(c["lost"] for c in counts),
        "missing": sorted({m["point"] for m in meta["probes_missing"]}),
    }


def write(directory, output):
    directory = os.path.abspath(directory)
    with open(os.path.join(directory, "meta.json")) as f:
        meta = json.load(f)
    rec = build(directory)
    data = json.dumps(page_data(rec, meta), separators=(",", ":"))
    title = html.escape(meta["options"].get("name") or os.path.basename(directory))
    with open(os.path.join(os.path.dirname(__file__), "report.html")) as f:
        template = f.read()
    page = template.replace("{{title}}", title).replace("{{data}}", data.replace("</", "<\\/"))
    with open(output, "w") as f:
        f.write(page)
