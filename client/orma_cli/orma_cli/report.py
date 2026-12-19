"""`orma report`: one self-contained HTML page of a recording, in the order of a basic
diagnosis: resources, processes, topic rates, and for a chosen topic whether it was published,
received and handled. The page draws from data embedded as JSON."""

import html
import json
import os
import re
import sys

from orma_client import view

from orma_cli import consistency, report_detail

# Ids carry `<pid>:<process start>`; drop the start so ids of different sources meet.
START = re.compile(r"\b([pncte]):(\d+):(\d+):")
DIP = 0.5  # a window under this share of the topic's usual rate is a dip
PERIODIC = 0.5  # a topic published in this share of the windows has a rate to keep
# Nodes a library makes inside a process (tf2's listener, rqt's own); they name no program.
HELPER_NODE = re.compile(r".*/(transform_listener_impl_[0-9a-f]+|rqt_gui_py_node_\d+)$")
BURST = 1.5  # a subscriber taking this many times the published rate takes a backlog
# Subscriber verdicts per window, in the page's legend order.
NONE, NORMAL, FEWER, BEHIND, BURSTING, DROPPED = -1, 0, 1, 2, 3, 4


class Lineages:
    """Which processes of a recording are one program restarted (design 20.17.5). A process is
    `pid` and its start: a pid used again is another process. Processes of one `comm` and the
    same node names, or of one `comm` and no node, are one program when their lives follow one
    another; if two of them ever live at once, none of that group is merged."""

    def __init__(self):
        self.instances = {}  # (pid, start) -> [comm, node names, first window, last alive window]
        self.key = {}  # (pid, start) -> the key its entities go under

    def add(self, i, w):
        names = {}
        for n in w["nodes"]:
            m = START.match(n["id"])
            if m:
                names.setdefault((int(m.group(2)), int(m.group(3))), set()).add(n["fqn"])
        for p in w["processes"]:
            k = (p["pid"], int(p["id"].split(":")[2]))
            row = self.instances.setdefault(k, [p["comm"], set(), i, i])
            row[1] |= names.get(k, set())
            if not p.get("exited"):
                row[3] = i

    def settle(self):
        groups = {}
        for k, (comm, nodes, first, last) in self.instances.items():
            groups.setdefault((comm, frozenset(nodes)), []).append((first, last, k))
        for n, members in enumerate(groups.values()):
            members.sort()
            alone = all(a[1] < b[0] for a, b in zip(members, members[1:]))
            for _, _, k in members:
                self.key[k] = f"L{n}" if alone and len(members) > 1 else f"{k[0]}.{k[1]}"

    def restarts(self):
        """Per merged key, its processes in order: pid, first and last alive window."""
        out = {}
        for k, key in self.key.items():
            if key.startswith("L"):
                _, _, first, last = self.instances[k]
                out.setdefault(key, []).append([k[0], first, last])
        return {key: sorted(v, key=lambda x: x[1]) for key, v in out.items()}


def key_of(entity):
    """The process key in an id `canon` made."""
    return entity.split(":")[1]


def windows(path):
    with open(path) as f:
        for line in f:
            yield json.loads(line)["snap"]


def r1(value):
    return None if value is None else round(value, 1)


def ms(lat, field="max_ns"):
    return None if not lat else lat[field] / 1e6


def total(values):
    """The sum, or None when a value is missing: a missing value is not 0."""
    values = list(values)
    return None if any(v is None for v in values) else sum(values)


def scaled(value, scale):
    return None if value is None else value * scale


def gib(value):
    return None if value is None else value / 2**30


class Recording:
    """Per window, the values the page draws, and the names and links between entities."""

    def __init__(self, lineages=None):
        self.lineages = lineages or Lineages()
        self.pids = {}  # process key -> its pids in order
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
        self.lost_by = {}  # subscription -> how its lost was counted
        self.segment_warning = {}
        self.details = report_detail.Details()
        self.power_missing = {}  # source -> the last reason it had no value
        self.energy = {}  # power rail -> [joules, seconds with a value]
        # Per other process `comm (pid)`: windows named, CPU values, largest RSS.
        self.others = {}

    def put(self, key, value):
        values = self.series.setdefault(key, [])
        values.extend([None] * (len(self.t) - 1 - len(values)))
        values.append(r1(value))

    def get(self, key):
        values = self.series.get(key, [])
        return values + [None] * (len(self.t) - len(values))

    def canon(self, entity, names):
        """`kind:<process key>:<rest>`. Under a restarted program's key, a node goes by its name
        and a callback by its label, as their handles change with each start."""
        m = START.match(entity)
        if not m:
            return entity
        k = (int(m.group(2)), int(m.group(3)))
        key = self.lineages.key.get(k, f"{k[0]}.{k[1]}")
        rest = entity[m.end() :]
        if key.startswith("L") and entity in names:
            rest = names[entity]
        return f"{m.group(1)}:{key}:{rest}"

    def add(self, w):
        self.t0 = w["t_mono_ns"] if self.t0 is None else self.t0
        labels = view.callback_labels(w)
        names = {n["id"]: n["fqn"] for n in w["nodes"]} | labels

        def norm(entity):
            return self.canon(entity, names)

        self.t.append(round((w["t_mono_ns"] - self.t0) / 1e9, 1))
        self.details.add(w)
        self._host(w)
        self._machine(w)
        for p in w["processes"]:
            key = key_of(norm(p["id"] + ":"))
            self.comm[key] = p["comm"]
            pids = self.pids.setdefault(key, [])
            if p["pid"] not in pids:
                pids.append(p["pid"])
            self.put(f"cpu:{key}", p["cpu_pct"])
            rss = p["rss_bytes"]
            self.put(f"rss:{key}", None if rss is None else rss / 2**20)
            if p.get("pss_bytes") is not None:
                self.pss.add(key)
                self.put(f"pss:{key}", p["pss_bytes"] / 2**20)
        for n in w["nodes"]:
            node = norm(n["id"])
            self.node[node], self.node_pid[node] = n["fqn"], key_of(node)
            self.put(f"ncpu:{node}", n.get("cpu_pct"))
        alive = {p["pid"] for p in w["processes"] if not p.get("exited")}
        for t in w["topics"]:
            if view.INFRA_TOPICS.fullmatch(t["name"]):
                continue
            self.topic[t["id"]] = t["name"]
            pubs = t["publishers"]
            seen = bool(self.publishers.get(t["id"]))
            # No publisher listed: gone if orma saw one before, else one orma does not observe.
            self.put(
                f"live:{t['id']}", any(view.pid_of(p) in alive for p in pubs) or not (pubs or seen)
            )
            self.publishers.setdefault(t["id"], set()).update(norm(p) for p in pubs)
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
            if s.get("lost_by"):
                self.lost_by.setdefault(key, set()).add(s["lost_by"])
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
            self.put("host:rx", scaled(total(n.get("rx_bps") for n in net), 8 / 1e6))
            self.put("host:tx", scaled(total(n.get("tx_bps") for n in net), 8 / 1e6))
            faults = ("rx_drops", "tx_drops", "rx_errors", "tx_errors")
            self.put("host:net_faults", sum(n[k] for n in net for k in faults))
        udp = host.get("udp")
        if udp:
            self.put("host:udp_rcvbuf", udp["rcvbuf_errors"])
            self.put("host:udp_in", udp["in_errors"])
        usage = host.get("usage") or {}
        shm = usage.get("dev_shm")
        if shm:
            self.put("host:shm", shm["allocated_bytes"] / 2**20)
        disks = usage.get("disks", [])
        if disks:
            self.put("host:disk_read", sum(d["read_bps"] for d in disks) / 2**20)
            self.put("host:disk_write", sum(d["write_bps"] for d in disks) / 2**20)
        self.put("orma:collectd", w["agent"]["collectd"]["cpu_pct"])
        power = host.get("power")
        for r in (power or {}).get("rails", []):
            key = f"power:{r['source']}:{r['name']}"
            self.put(key, r["watts"])
            # Energy from the values before the series rounds them.
            e = self.energy.setdefault(key, [0.0, 0.0])
            e[0] += r["watts"] * w["window_ns"] / 1e9
            e[1] += w["window_ns"] / 1e9
        for m in (power or {}).get("missing", []):
            self.power_missing[m["source"]] = m["reason"]

    def _machine(self, w):
        """The whole machine, split: observed processes, the other processes named, the rest,
        and CPU no process accounts for (design 20.17)."""
        procs = w["processes"]
        usage = (w.get("host") or {}).get("usage") or {}
        others = w.get("other_processes")
        named = others["named"] if others else None
        self.put("cpu:host", usage.get("cpu_pct"))
        self.put("cpu:observed", total(p["cpu_pct"] for p in procs))
        self.put("cpu:named", None if named is None else total(p["cpu_pct"] for p in named))
        self.put("cpu:rest", others and others["rest_cpu_pct"])
        self.put("cpu:unattributed", others and others["unattributed_cpu_pct"])
        m = usage.get("memory")
        self.put("mem:total", gib(m and m["total_bytes"]))
        self.put("mem:used", gib(m and m["total_bytes"] - m["available_bytes"]))
        self.put("mem:observed_rss", gib(total(p["rss_bytes"] for p in procs)))
        self.put("mem:observed_pss", gib(total(p.get("pss_bytes") for p in procs)))
        self.put("mem:named", None if named is None else gib(total(p["rss_bytes"] for p in named)))
        self.put("mem:rest", gib(others and others["rest_rss_bytes"]))
        for p in named or []:
            o = self.others.setdefault(f"{p['comm']} ({p['pid']})", [0, [], 0])
            o[0] += 1
            if p["cpu_pct"] is not None:
                o[1].append(p["cpu_pct"])
            o[2] = max(o[2], p["rss_bytes"])

    def process(self, key):
        """`comm (pid)`, then its first node: an interpreter's comm (python3) names no program.
        A restarted program lists its pids."""
        nodes = sorted({self.node[n] for n, p in self.node_pid.items() if p == key})
        nodes = [n for n in nodes if not HELPER_NODE.match(n)] or nodes
        node = (
            f" {nodes[0].lstrip('/')}" + (f" +{len(nodes) - 1}" if len(nodes) > 1 else "")
            if nodes
            else ""
        )
        pids = ", ".join(map(str, self.pids.get(key, [key.split(".")[0]])))
        return f"{self.comm.get(key, '?')} ({pids}){node}"

    def owner(self, entity):
        if entity in self.node:
            return self.node[entity]
        return f"{self.process(key_of(entity))} unlinked"

    def pid(self, node):
        return self.node_pid.get(node, key_of(node))

    def callback_name(self, cid):
        node, _, _, label = self.callbacks[cid]
        return f"{self.owner(node) if node else self.process(key_of(cid))} / {label}"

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


GONE = 6  # no publisher of the topic was alive in the window
STARTED = 7  # a publisher came back partway into the window: not judged


def topic_states(rates, live=None):
    """Per window: -1 before the first publish, 0 normal, 1 under 90%, 2 under half, 3 none of
    the topic's usual rate; 4 published, 5 silent for an event topic; 6 no publisher alive; 7 a
    publisher came back partway into the window.
    A topic slower than a few per second is judged on the mean over several windows, as one
    second holds one message or none. The usual rate comes from windows with a live publisher
    only, so a publisher that exits makes no dip and does not make the topic occasional.
    Returns the median the states compare against, whether the topic is periodic, the states
    and the dip windows."""
    live = live or [True] * len(rates)
    # A window a publisher came back in holds only part of its publishes.
    back = {i for i in range(1, len(live)) if live[i] and not live[i - 1]}
    live = [up and i not in back for i, up in enumerate(live)]
    known = sorted(v for v, up in zip(rates, live) if v and up)
    if not known:
        return None, False, [], []
    first = next(i for i, (v, up) in enumerate(zip(rates, live)) if v and up)
    # A window without a rate is not a silent one: it is left out of the judgement.
    alive = [i for i in range(first, len(rates)) if live[i] and rates[i] is not None]
    periodic = len(known) >= PERIODIC * len(alive)
    median = known[len(known) // 2]
    states = [-1] * first + [
        STARTED if i in back else -1 if rates[i] is None else GONE for i in range(first, len(rates))
    ]
    if not periodic:
        for i in alive:
            states[i] = 4 if rates[i] else 5
        return median, False, states, []
    values = [rates[i] for i in alive]
    mean = sum(values) / len(values)
    span = max(1, min(30, int(3 / mean) + 1)) if mean else 1
    smooth = [
        sum(values[max(0, k - span + 1) : k + 1]) / min(span, k + 1) for k in range(len(values))
    ]
    level = sorted(smooth)[len(smooth) // 2]
    for i, v in zip(alive, smooth):
        states[i] = 3 if v == 0 else 2 if v < DIP * level else 1 if v < 0.9 * level else 0
    return level, True, states, [i for i, st in enumerate(states) if st in (2, 3)]


def verdicts(published, received, lost, usual):
    """Per window, why a subscriber took what it took: fewer published, behind (took under half
    of what was published, nothing lost), bursting (took a backlog), dropped (lost in two windows
    in a row or more; a single window's loss can be a message counted across a window boundary)."""

    def lost_at(i):
        return 0 <= i < len(lost) and (lost[i] or 0) > 0

    out = []
    for i, (p, r) in enumerate(zip(published, received)):
        # A subscription that appears during the recording began partway into its first window.
        if p is None or r is None or (i > 0 and received[i - 1] is None):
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
    path = os.path.join(directory, "windows.jsonl")
    lineages = Lineages()
    lines = windows(path)
    next(lines, None)  # the first window holds what piled up before the recording
    for i, w in enumerate(lines):
        lineages.add(i, w)
    lineages.settle()
    rec = Recording(lineages)
    lines = windows(path)
    next(lines, None)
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
        "lost_by": sorted(rec.lost_by.get(key, ())),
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


def stats(values):
    """Mean, p50, p99 and max over the windows with a value, and how many had one."""
    s = sorted(v for v in values if v is not None)
    if not s:
        return None
    q = lambda f: s[min(len(s) - 1, int(f * len(s)))]  # noqa: E731
    return {
        "windows": len(s),
        "mean": r1(sum(s) / len(s)),
        "p50": q(0.5),
        "p99": q(0.99),
        "max": s[-1],
    }


def power(rec):
    """Each power rail: watts over time, the mean, and the energy over the windows with a value.
    Rails are not added together: one can hold another."""
    rails = []
    for key in sorted(k for k in rec.series if k.startswith("power:")):
        _, source, name = key.split(":", 2)
        joules, seconds = rec.energy.get(key, (0.0, 0.0))
        rails.append({
            "source": source, "name": name, "watts": rec.get(key), "stats": stats(rec.get(key)),
            "wh": round(joules / 3600, 6) if seconds else None, "seconds": round(seconds, 2),
        })  # fmt: skip
    return {"rails": rails, "missing": sorted(rec.power_missing.items())}


def machine(rec):
    """Section 1: the machine's CPU and memory, split into what the recording can name."""
    pss = all(v is not None for v in rec.get("mem:observed_pss")) and rec.t
    series = {k: rec.get(k) for k in ("cpu:host", "cpu:observed", "cpu:named", "cpu:rest",
                                      "cpu:unattributed", "mem:total", "mem:used", "mem:named",
                                      "mem:rest")}  # fmt: skip
    series["mem:observed"] = rec.get("mem:observed_pss" if pss else "mem:observed_rss")
    others = [
        {"name": name, "windows": n, "cpu": stats(cpu), "rss_max": round(rss / 2**20, 1)}
        for name, (n, cpu, rss) in rec.others.items()
    ]
    others.sort(key=lambda o: -((o["cpu"] or {}).get("mean") or 0) * o["windows"])
    return {"series": series, "stats": {k: stats(v) for k, v in series.items()},
            "mem_kind": "PSS" if pss else "RSS", "others": others[:40]}  # fmt: skip


# What the page leaves out and the command that shows it (design 14.4, docs/usage.md).
LEAVES_OUT = [
    ["each message, each callback run, each publish (events recordings)",
     "orma analyze DIR: analysis/deliveries.csv, callbacks.csv, publishes.csv, rmw_calls.csv"],
    ["chains message by message and their deadline constraints", "orma analyze DIR --chain ...; orma deadline"],
    ["latency histograms of each window (hists)", "orma export DIR -o OUT, or the windows file"],
    ["every window's value of a field (this page gives the whole recording's summary)",
     "orma export DIR -o OUT --metric processes|threads|...|host|agent"],
    ["the events orma counted and lost per process, the system settings at start and end",
     "orma record show DIR"],
]  # fmt: skip


def event_lines(directory):
    """What orma-collectd said while recording; a recording from before proto 1.20 has no file."""
    path = os.path.join(directory, "event_lines.jsonl")
    if not os.path.exists(path):
        return None
    out = []
    with open(path) as f:
        for line in f:
            try:
                m = json.loads(line)
            except json.JSONDecodeError:  # the last line of a killed writer
                break
            out.append([m["t_real_ns"] / 1e9, m["level"], m["kind"], m["text"]])
    return out


def page_data(rec, meta, lines=None):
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
            "nodes": sorted({rec.node[n] for n, pid in rec.node_pid.items() if pid == p}),
        }
        for p in pids
    ]
    restarts = [
        {"name": rec.process(key), "runs": [[pid, rec.t[a], rec.t[b]] for pid, a, b in runs]}
        for key, runs in rec.lineages.restarts().items()
        if key in rec.comm
    ]
    topics = []
    for tid, name in rec.topic.items():
        rates = rec.get(f"hz:{tid}")
        median, periodic, states, dipped = topic_states(rates, rec.get(f"live:{tid}"))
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
    options = meta.get("options") or {}
    return {"t": rec.t, "start": start, "info": info(meta), "system": system,
            "processes": processes, "topics": topics, "dip": DIP, "machine": machine(rec),
            "details": rec.details.page(meta), "probes_missing": rec.details.probes_missing(meta),
            "options": [[o, bool(options.get(o)), f] for o, f in report_detail.OPTION_FIELDS.items()],
            "not_in_report": sorted(report_detail.NOT_IN_REPORT.items()),
            "leaves_out": LEAVES_OUT, "event_lines": lines, "restarts": restarts,
            "power": power(rec)}  # fmt: skip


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
        "proto": ".".join(map(str, meta.get("proto") or [])) or "1.19 or older",
    }


def checks(directory):
    """The broken consistency rules by rule, with up to five examples, and the rules skipped."""
    found, skipped = consistency.check(directory)
    rules = []
    for rule, text in consistency.RULES.items():
        hits = [f for f in found if f["rule"] == rule]
        if hits:
            rules.append({"rule": rule, "text": text, "count": len(hits),
                          "examples": [[f["t_s"], f["entity"], f["detail"]] for f in hits[:5]]})  # fmt: skip
    return {"rules": rules, "skipped": skipped}


def write(directory, output):
    directory = os.path.abspath(directory)
    with open(os.path.join(directory, "meta.json")) as f:
        meta = json.load(f)
    rec = build(directory)
    page = page_data(rec, meta, event_lines(directory))
    page["checks"] = checks(directory)
    data = json.dumps(page, separators=(",", ":"))
    title = html.escape(meta["options"].get("name") or os.path.basename(directory))
    with open(os.path.join(os.path.dirname(__file__), "report.html")) as f:
        template = f.read()
    page = template.replace("{{title}}", title).replace("{{data}}", data.replace("</", "<\\/"))
    with open(output, "w") as f:
        f.write(page)
