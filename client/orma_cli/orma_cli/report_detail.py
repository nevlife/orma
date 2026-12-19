"""The report's summary over the whole recording of every field of the windows: per entity, the
windows with a value and their mean, p50, p99 and max; for a field no window had, the reason.

`fields.json` lists each field of `Window` with the protocol minor that added it. It is made from
the protocol's JSON schema by `schema_fields`; test_report_fields.py keeps the two the same."""

import json
import os
import re

from orma_client import view

with open(os.path.join(os.path.dirname(__file__), "fields.json")) as _f:
    FIELDS = json.load(_f)
MAPS = {p[: m.start()] for p in FIELDS for m in re.finditer(r"\.\*", p)}
PROTO_NOTE = re.compile(r"Proto 1\.(\d+)")

# Names and links: the report shows them as labels, not as values.
LABELS = {
    "processes.id", "processes.pid", "processes.comm", "processes.ns_pid", "processes.nodes",
    "processes.threads", "threads.id", "threads.tid", "threads.name", "nodes.id", "nodes.fqn",
    "nodes.pid", "nodes.callbacks", "executors.id", "executors.nodes", "executors.groups",
    "executors.callbacks", "callbacks.id", "callbacks.node", "callbacks.topic", "callbacks.symbol",
    "callbacks.service", "callbacks.executor", "callbacks.group", "topics.id", "topics.name",
    "topics.publishers", "topics.subscribers", "topics.publisher_qos.publisher",
    "subscriptions.id", "subscriptions.topic", "subscriptions.node", "flows.id", "flows.node",
    "flows.input", "flows.output", "spans.id", "spans.name", "spans.node", "spans.pid",
    "spans.parent", "spans.callback", "chains.name", "chains.topics",
    "other_processes.named.pid", "other_processes.named.comm",
    "host.gpus.index", "host.gpus.name", "host.net.name", "host.thermal.name",
    "host.engines.name", "host.usage.disks.name", "host.usage.dev_shm.groups.name",
    "agent.bpf.pid", "agent.bpf.prog", "agent.maps.name",
}  # fmt: skip

# Fields the summary leaves out, with the reason the page gives.
NOT_IN_REPORT = {
    "seq": "the window's number; the page's time axis stands for it",
    "t_mono_ns": "the window's end; the page's time axis",
    "t_real_ns": "the window's end; the page's time axis",
    "window_ns": "the window's length; the page's time axis",
    "replay": "only true in a replay, never in a recording",
    "hists.*.*.scheme": "histograms by window: orma export --metric hists",
    "hists.*.*.counts": "histograms by window: orma export --metric hists",
    "agent.probes_missing.pid": "in the section of missing values",
    "agent.probes_missing.method": "in the section of missing values",
    "agent.probes_missing.point": "in the section of missing values",
    "agent.probes_missing.reason": "in the section of missing values",
}

# The record option without which a field has no value (docs/usage.md 2, design 14.3).
OPTION_FIELDS = {
    "bandwidth": ["topics.bw_bps"],
    "loss": ["subscriptions.seq_lost", "subscriptions.transport_lost",
             "subscriptions.history_evicted"],
    "rmw": ["topics.rmw_publish", "subscriptions.rmw_take"],
    "dds": ["topics.dds_write", "topics.pub_to_dds"],
    "gpu": ["callbacks.cuda", "processes.cuda"],
    "futex": ["callbacks.futex_mean_ns", "threads.futex"],
    "sched": ["callbacks.oncpu_mean_ns", "executors.oncpu_pct"],
    "malloc": ["nodes.malloc"],
    "pss": ["processes.pss_bytes"],
}  # fmt: skip

# The point whose absence `probes_missing` names, and the fields it leaves without a value.
POINT_FIELDS = {
    "dds_serialized_size": ["topics.bw_bps"],
    "rmw_take": ["subscriptions.recv_hz", "subscriptions.hop", "subscriptions.lost"],
    "rmw_publish": ["subscriptions.hop", "subscriptions.wake", "topics.hop"],
    "rmw_publish_ret": ["subscriptions.hop", "subscriptions.wake", "topics.hop"],
    "cyclone_writer_seq": ["subscriptions.seq_lost"],
    "dds_endpoint": ["subscriptions.transport_lost"],
    "dds_sample": ["subscriptions.transport_lost"],
}

# Fields only some machines or programs have, and what has them.
ONLY_WITH = {
    "host.engines": "a Jetson's engines",
    "host.memory_bus": "a Jetson's EMC counter",
    "host.gpus": "a GPU that NVML or the Jetson's devfreq lists",
    "topics.drops": "flux topics",
    "topics.loan_hold": "loaned messages or the flux broker",
    "subscriptions.loaned": "loaned messages or the flux broker",
    "subscriptions.hold": "loaned messages or the flux broker",
    "topics.age_pub": "messages with a Header stamp",
    "topics.age_take": "messages with a Header stamp",
    "callbacks.age": "messages with a Header stamp",
    "topics.py_convert": "an rclpy that calls the rclpy_trace hooks, which stock rclpy does not",
    "subscriptions.py_convert": "an rclpy that calls the rclpy_trace hooks, which stock rclpy does not",
    "processes.flux_gpu_wedged": "a flux process whose GPU wedged",
    "agent.ormad": "ormad: it was not reached, or it ran no program",
    "agent.bpf": "ormad: it was not reached, or it ran no program",
    "agent.maps": "ormad: it was not reached, or it ran no program",
}


def _under(path, prefixes):
    return any(path == p or path.startswith(p + ".") for p in prefixes)


# An item of a list is named by the first of these it has.
ITEM_NAMES = ("path", "name", "kind", "index", "publisher", "prog", "comm")


def _types(k):
    t = k.get("type")
    return t if isinstance(t, list) else [t]


def schema_fields(schema):
    """Each field under `Window`, `a.b` for a struct, `a.*` for a map's values, with its kind and
    the protocol minor that added it or a struct above it (0: from the start)."""
    defs, out = schema["$defs"], {}

    def kind_of(v):
        for alt in v.get("anyOf", [v]):
            if "$ref" in alt:
                return alt["$ref"].split("/")[-1]
            if alt.get("type") != "null":
                return alt
        return v

    def walk(props, path, minor):
        for key, v in props.items():
            p = f"{path}.{key}" if path else key
            m = max(minor, *(int(n) for n in PROTO_NOTE.findall(v.get("description", ""))), 0)
            field(kind_of(v), p, m)

    def field(k, p, m):
        if isinstance(k, str):
            if k == "Lat":
                out[p] = {"kind": "lat", "proto": m}
            elif "properties" in defs[k]:
                walk(defs[k]["properties"], p, m)
            else:
                out[p] = {"kind": "value", "proto": m}
        elif "array" in _types(k):
            item = kind_of(k["items"])
            if isinstance(item, str) and item != "Lat" and "properties" in defs[item]:
                walk(defs[item]["properties"], p, m)
            else:
                out[p] = {"kind": "list", "proto": m}
        elif "object" in _types(k) and "additionalProperties" in k:
            field(kind_of(k["additionalProperties"]), f"{p}.*", m)
        else:
            out[p] = {"kind": "value", "proto": m}

    walk(defs["Window"]["properties"], "", 0)
    return out


def _flatten(value, path, shown, out):
    """`out[(path, shown)]` for each leaf of `value`: `path` names the schema field, `shown` the
    leaf within its entity (a list item by its name, a map value by its key)."""
    if not path:
        for key, v in value.items():
            _flatten(v, key, key, out)
        return
    leaf = FIELDS.get(path)
    if leaf and leaf["kind"] == "list":
        for i, v in enumerate(value or []):
            out[path, f"{shown}[{i}]"] = v
    elif leaf:
        out[path, shown] = value
    elif path in MAPS:
        for key, v in (value or {}).items():
            _flatten(v, f"{path}.*", f"{shown}[{key}]", out)
    elif isinstance(value, list):
        for i, item in enumerate(value):
            name = next((item[k] for k in ITEM_NAMES if isinstance(item, dict) and k in item), i)
            _flatten(item, path, f"{shown}[{name}]", out)
    elif isinstance(value, dict):
        for key, v in value.items():
            _flatten(v, f"{path}.{key}", f"{shown}.{key}" if shown else key, out)
    elif value is not None:
        out[path, shown] = value  # a field newer than fields.json


def _entities(w):
    """(section, entity label, item, schema path) for every entity of a window."""
    cbs = view.callback_labels(w)
    nodes = {n["id"]: n["fqn"] for n in w.get("nodes", [])}
    topics = {t["id"]: t["name"] for t in w.get("topics", [])}
    for p in w.get("processes", []):
        yield "processes", f"{p['comm']} ({p['pid']})", p, "processes"
    for t in w.get("threads", []):
        yield "threads", f"{t['name']} ({t['tid']})", t, "threads"
    for n in w.get("nodes", []):
        yield "nodes", n["fqn"], n, "nodes"
    for e in w.get("executors", []):
        yield "executors", e["id"], e, "executors"
    for c in w.get("callbacks", []):
        yield (
            "callbacks",
            f"{nodes.get(c['node'], '-')} / {cbs.get(c['id'], c['id'])}",
            c,
            "callbacks",
        )
    for t in w.get("topics", []):
        yield "topics", t["name"], t, "topics"
    for s in w.get("subscriptions", []):
        name = f"{topics.get(s['topic'], s['topic'])} <- {nodes.get(s['node'], s['node'])}"
        yield "subscriptions", name, s, "subscriptions"
    for f in w.get("flows", []):
        name = f"{nodes.get(f['node'], f['node'])}: {topics.get(f['input'], f['input'] or '-')}"
        yield "flows", f"{name} -> {topics.get(f['output'], f['output'])}", f, "flows"
    for s in w.get("spans", []):
        yield "spans", s["name"], s, "spans"
    for c in w.get("chains", []):
        yield "chains", c["name"], c, "chains"
    others = w.get("other_processes")
    if others:
        for p in others["named"]:
            yield "other_processes", f"{p['comm']} ({p['pid']})", p, "other_processes.named"
        rest = {k: v for k, v in others.items() if k != "named"}
        yield "other_processes", "rest and unattributed", rest, "other_processes"
    if w.get("host"):
        yield "host", "host", w["host"], "host"
    yield "agent", "orma", w.get("agent") or {}, "agent"
    yield "window", "window", {"behind": w.get("behind")}, ""


def _quantile(sorted_values, q):
    return sorted_values[min(len(sorted_values) - 1, int(q * len(sorted_values)))]


SAMPLE = 1024  # past this many windows, the quantiles come from every 2nd, 4th, ... window


class Acc:
    """One leaf's values over the windows: count, sum and max exactly, the quantiles from a
    sample that keeps every `stride`-th window, so that memory does not grow with the length."""

    def __init__(self):
        self.n = self.messages = 0
        self.total = 0.0
        self.top = self.p99 = None
        self.sample, self.stride, self.skip = [], 1, 0
        self.text = {}

    def keep(self, v):
        self.skip = (self.skip + 1) % self.stride
        if self.skip:
            return
        self.sample.append(v)
        if len(self.sample) > SAMPLE:
            self.sample, self.stride = self.sample[::2], self.stride * 2

    def add(self, v):
        self.n += 1
        if isinstance(v, dict):  # a Lat: the mean weighed by messages, the windows' p50 and p99
            self.messages += v["n"]
            self.total += v["mean_ns"] * v["n"]
            self.p99 = max(self.p99 or 0, v["p99_ns"])
            self.top = max(self.top or 0, v["max_ns"])
            self.keep(v["p50_ns"])
        elif isinstance(v, (int, float)) and not isinstance(v, bool):
            self.total += v
            self.top = v if self.top is None else max(self.top, v)
            self.keep(v)
        elif len(self.text) < 16 or str(v) in self.text:
            self.text[str(v)] = self.text.get(str(v), 0) + 1

    def summary(self):
        """[windows, mean, p50, p99, max], ms for a Lat; for text the values seen, most first."""
        if self.text:
            seen = sorted(self.text.items(), key=lambda x: -x[1])[:4]
            return [self.n, ", ".join(f"{k} ({n})" for k, n in seen)]
        s = sorted(self.sample)
        if self.p99 is not None:
            mean = self.total / self.messages / 1e6 if self.messages else None
            return [self.n, mean, _quantile(s, 0.5) / 1e6, self.p99 / 1e6, self.top / 1e6]
        return [self.n, self.total / self.n, _quantile(s, 0.5), _quantile(s, 0.99), self.top]


class Details:
    """Per section, entity and leaf: the windows the entity was in and the values it had."""

    def __init__(self):
        self.present = {}  # (section, entity) -> windows
        self.values = {}  # (section, entity) -> {(path, shown): [values]}
        self.seen = set()  # schema paths with a value somewhere
        self.sections = set()  # sections with an entity somewhere
        self.missing = {}  # (point, reason) -> pids

    def add(self, w):
        for section, entity, item, path in _entities(w):
            key = (section, entity)
            self.sections.add(section)
            self.present[key] = self.present.get(key, 0) + 1
            leaves = {}
            _flatten(item, path, "", leaves)
            row = self.values.setdefault(key, {})
            for (p, shown), v in leaves.items():
                if p in LABELS or v is None:
                    continue
                self.seen.add(p)
                row.setdefault((p, shown), Acc()).add(v)
        for m in (w.get("agent") or {}).get("probes_missing", []):
            self.missing.setdefault((m["point"], m["reason"]), set()).add(m["pid"])

    def why_missing(self, path, meta):
        """Why no window had `path`: the option that fills it was off, the point was not found,
        the orma that wrote the recording did not have it, or the recording does not say."""
        options = meta.get("options") or {}
        for option, paths in OPTION_FIELDS.items():
            if _under(path, paths) and not options.get(option):
                return f"option --{option} was off"
        for (point, reason), _ in self.missing.items():
            if _under(path, POINT_FIELDS.get(point, [])):
                return f"point {point} missing: {reason}"
        for prefix, what in ONLY_WITH.items():
            if _under(path, [prefix]):
                return f"only with {what}"
        proto = (meta.get("proto") or [1, 19])[1]
        added = FIELDS.get(path, {}).get("proto", 0)
        if added > proto:
            return f"added in protocol 1.{added}; the recording was written by 1.{proto}"
        return "no window had a value; the recording does not say why"

    def page(self, meta):
        """Per section: the rows of each entity and the fields without any value."""
        out = []
        for section in sorted(self.sections):
            rows = []
            for (s, entity), present in sorted(self.present.items()):
                if s != section:
                    continue
                vals = self.values.get((s, entity), {})
                fields = [
                    [shown or path, *a.summary()] for (path, shown), a in sorted(vals.items())
                ]
                rows.append({"entity": entity, "windows": present, "fields": fields})
            prefix = "other_processes" if section == "other_processes" else section
            if section == "window":
                prefix = "behind"
            empty = sorted(
                p for p in FIELDS
                if (p == prefix or p.startswith(prefix + "."))
                and p not in LABELS and p not in NOT_IN_REPORT and p not in self.seen
            )  # fmt: skip
            missing = [[p, self.why_missing(p, meta)] for p in empty]
            out.append({"section": section, "rows": rows, "missing": missing})
        return out

    def probes_missing(self, meta):
        rows = {}
        for m in meta.get("probes_missing", []):
            rows.setdefault((m["point"], m["reason"]), set()).add(m["pid"])
        for k, pids in self.missing.items():
            rows.setdefault(k, set()).update(pids)
        return [
            [p, r, sorted(x for x in pids if x is not None)]
            for (p, r), pids in sorted(rows.items())
        ]
