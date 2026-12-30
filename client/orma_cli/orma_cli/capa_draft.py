"""`orma capa-draft`: the chains of a recording as the start of a capa chain file.

Only what the recording shows is filled in: which node publishes each topic, in order. What a person
has to decide is `TODO`, which capa refuses, so an unfinished file is never applied. What was seen of
each stage stands next to it as a comment."""

import json
import os
import statistics

from orma_client import OrmaError

HEAD = """\
# A draft from {recording}.
# capa refuses the file until every TODO is a value. The recording cannot say them:
#   target       hard: the chain must never be late, and shares no cpu with other real-time stages.
#                soft: it may be, now and then.
#   criticality  add it (default 0) where chains share cpus: the more important one gets the higher
#                number, and all its priorities must be above the other's.
#   deadline_ms  add it, for a soft chain, to run the frame with the nearest deadline first.
#   policy, priority, cpus   per stage. On a shared cpu a later stage is not below an earlier one.
#   group        the label the node gives capa for the stage's callback group. Leave it out for the
#                node's default group. The recording does not have the label.
# "seen" is how the stage ran in the recording, not how it should run. A callback's time is wall time:
# it holds what the thread waited for and the time others took its cpu.
"""


def load(recording):
    try:
        with open(os.path.join(recording, "meta.json")) as f:
            meta = json.load(f)
        with open(os.path.join(recording, "windows.jsonl")) as f:
            windows = [json.loads(line)["snap"] for line in f if line.strip()]
    except (OSError, ValueError, KeyError) as e:
        raise OrmaError(f"{recording}: {e}") from None
    return meta, windows


class Seen:
    """The nodes, topics, callbacks and threads over all windows."""

    def __init__(self, windows):
        self.nodes, self.publishers, self.callbacks = {}, {}, {}
        self.runs = {}  # callback id: (hz, longest) of the windows it ran in
        self.threads = {}  # executor or node id: {tid: (the "policy prio" it had, cpus)}
        self.on = {}  # executor id: its nodes
        self.links = {}  # (node, input topic, output topic): times
        for w in windows:
            for n in w["nodes"]:
                self.nodes[n["id"]] = n["fqn"]
            for t in w["topics"]:
                self.publishers.setdefault(t["name"], {}).update(dict.fromkeys(t["publishers"]))
            for c in w["callbacks"]:
                self.callbacks[c["id"]] = c
                if c["hz"] and c["duration"]:
                    self.runs.setdefault(c["id"], []).append((c["hz"], c["duration"]["max_ns"]))
            for e in w["executors"]:
                self.on.setdefault(e["id"], {}).update(dict.fromkeys(e["nodes"]))
            for t in w["threads"]:
                kind, _, owner = t["bucket"].partition(":")
                if kind in ("executor", "node"):
                    of = self.threads.setdefault(owner, {})
                    schedules, cpus = of.setdefault(t["tid"], ({}, set()))
                    cpus.update(t["cpus"])
                    if t["policy"] != "unknown":  # it had ended when it was read
                        schedules[f"{t['policy']} {t['prio']}"] = None
            for f in w["flows"]:
                if f["output"]:
                    key = (f["node"], _name(f["input"]), _name(f["output"]))
                    self.links[key] = self.links.get(key, 0) + f["count"]

    def trigger(self, node, topic):
        """The node's callback on `topic`, None when it has none or several."""
        found = [
            c
            for c in self.callbacks.values()
            if c["node"] == node and c["topic"] and _name(c["topic"]) == topic
        ]
        return found[0] if len(found) == 1 else None

    def thread(self, node, callback):
        """The threads that run the callback, and the other nodes on them."""
        executor = callback and callback["executor"]
        threads = self.threads.get(executor) or self.threads.get(node) or {}
        others = {n for n in self.on.get(executor, {}) if n != node}
        return threads, sorted(self.nodes.get(n, n) for n in others)


def _name(topic):
    """The name in a topic's id, `topic:ros:/name` or `topic:flux:/name:<key>`; a name stays."""
    parts = topic.split(":")
    return parts[2] if parts[0] == "topic" and len(parts) > 2 else topic


def _seen(seen, node, callback, topics):
    lines = [f"publishes {', '.join(topics)}"]
    if callback:
        runs = seen.runs.get(callback["id"])
        if runs:
            hz, longest = statistics.median(r[0] for r in runs), max(r[1] for r in runs)
            lines[0] += (
                f"; its callback on {_name(callback['topic'])} ran at {hz:.1f} Hz, "
                f"{longest / 1e6:.1f} ms wall time at the longest"
            )
    else:
        lines[0] += "; the callback that does it is not known"
    # The recording ties a publish to its node, not to the callback that made it.
    for c in seen.callbacks.values():
        if callback and c["node"] == node and c["kind"] == "timer" and c["id"] in seen.runs:
            hz = statistics.median(r[0] for r in seen.runs[c["id"]])
            lines.append(f"it also has a timer at {hz:.1f} Hz, which may be what publishes instead")
    threads, others = seen.thread(node, callback)
    for tid, (schedules, cpus) in sorted(threads.items()):
        where = ", ".join(map(str, sorted(cpus))) or "none"
        lines.append(f"seen: thread {tid} {', then '.join(schedules) or '?'}, on cpus {where}")
    if not threads:
        lines.append("seen: its thread is not known")
    if others:
        lines.append(
            f"shares its thread with {', '.join(others)}: capa sets one schedule per thread, so "
            "they cannot be told apart until each has its own"
        )
    return lines


def _stages(seen, topics):
    """One per node and callback: `(node name or None, comment lines, group is needed)`."""
    stages, at = [], {}
    for before, topic in zip([None, *topics], topics):
        nodes = list(seen.publishers.get(topic, {}))
        names = {seen.nodes.get(n, n) for n in nodes}
        if len(names) != 1:
            why = (
                "no publisher was seen" if not names else f"published by {', '.join(sorted(names))}"
            )
            stages.append((None, [f"{topic}: {why}"], False))
            continue
        node = nodes[-1]  # the last one, of a node that was started again
        callback = seen.trigger(node, before) if before else None
        key = (names.pop(), callback["id"] if callback else None)
        if key in at:
            at[key][1].append(topic)
        else:
            at[key] = (node, [topic], callback)
            stages.append(key)
    out, used = [], set()
    for s in stages:
        if s[0] is None:
            out.append(s)
            continue
        node, published, callback = at[s]
        # A second callback of a node is a stage of its own only in a group of its own.
        out.append((s[0], _seen(seen, node, callback, published), s[0] in used))
        used.add(s[0])
    return out


def draft(recording, meta, windows, chains):
    chains = chains or meta["options"].get("chains") or []
    seen = Seen(windows)
    if not chains:
        links = sorted(
            f"  {seen.nodes.get(node, node)}: {a} -> {b}" for node, a, b in seen.links if a != b
        )
        raise OrmaError(
            f"{recording}: no chain in the recording: give one with --chain NAME=T1,T2,...\n"
            + ("The links that were seen:\n" + "\n".join(links) if links else "No link was seen.")
        )
    lines = [HEAD.format(recording=recording) + "capa:", "  chains:"]
    for c in chains:
        topics = [_name(t) for t in c["topics"]]
        lines += [f"    {json.dumps(c['name'])}:", "      target: TODO", "      stages:"]
        for name, comments, second in _stages(seen, topics):
            lines += [f"        # {text}" for text in comments]
            lines.append(f"        - node: {json.dumps(name) if name else 'TODO'}")
            if second:
                lines.append("          group: TODO")
            lines += [f"          {key}: TODO" for key in ("policy", "priority", "cpus")]
    return "\n".join(lines) + "\n"
