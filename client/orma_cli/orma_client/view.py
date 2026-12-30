"""What the clients show of a window (design 7.3): callback labels, the ROS entities hidden by
default, the selection's name targets, and callbacks without a node last."""

import re

MAX_PATHS = 100
MAX_STEPS = 1_000_000
INFRA_TOPICS = re.compile(r"/rosout|/parameter_events|/?ros_discovery_info")
INFRA_SERVICES = re.compile(
    r".*/(get_parameters|get_parameter_types|set_parameters|set_parameters_atomically"
    r"|describe_parameters|list_parameters|get_type_description)"
)
UNLINKED = "unlinked"
# Messages a window boundary can move between a publish count and a take count.
RATIO_SLACK = 2


def pid_of(entity_id):
    """`p:`, `n:`, `c:`, `t:` and `e:` ids start with `<pid>:<starttime>`."""
    return int(entity_id.split(":")[1])


def process_key(process_id):
    """`(pid, start)` of `p:<pid>:<start>`: a pid used again is another process."""
    _, pid, start = process_id.split(":")[:3]
    return int(pid), int(start)


class Lineages:
    """Which processes are one program restarted (design 20.17.5, 20.17.11): the one rule of the
    report and the live views. Processes of one `comm` and the same node names, or of one `comm`
    and no node, are one program when their lives follow one another; if two of them ever live
    at once, none of that group is merged. Times are any one clock: window indices in the
    report, `t_mono_ns` in the live views."""

    def __init__(self):
        self.instances = {}  # (pid, start) -> [comm, node names, first, last alive]
        self.key = {}  # (pid, start) -> the key its entities go under
        self.members = {}  # merged key -> [(first, last, (pid, start))] in order

    def add(self, k, comm, nodes, first, last=None):
        """Process `k` seen at `first` with these node names, alive at `last` if given."""
        row = self.instances.setdefault(k, [comm, set(), first, first])
        row[1] |= set(nodes)
        if last is not None:
            row[3] = max(row[3], last)

    def add_window(self, t, w):
        """The processes of window `w` at time `t`."""
        names = {}
        for n in w["nodes"]:
            names.setdefault(n["pid"], set()).add(n["fqn"])
        for p in w["processes"]:
            alive = None if p.get("exited") else t
            self.add(process_key(p["id"]), p["comm"], names.get(p["pid"], ()), t, alive)

    def settle(self):
        groups = {}
        for k, (comm, nodes, first, last) in self.instances.items():
            groups.setdefault((comm, frozenset(nodes)), []).append((first, last, k))
        for n, members in enumerate(groups.values()):
            members.sort()
            alone = all(a[1] < b[0] for a, b in zip(members, members[1:]))
            merged = alone and len(members) > 1
            if merged:
                self.members[f"L{n}"] = members
            for _, _, k in members:
                self.key[k] = f"L{n}" if merged else f"{k[0]}.{k[1]}"

    def restarts(self):
        """Per merged key, its processes in order: pid, first and last alive time."""
        return {
            key: [[k[0], first, last] for first, last, k in m] for key, m in self.members.items()
        }


def restart_marks(state, w):
    """Per pid of `w`'s live processes that took the place of ended ones this session (design
    20.17.11): how many it replaced, seconds since it first showed, and whether the state left out
    ended lives so the count can be short."""
    lineages = Lineages()
    now = w["t_mono_ns"]
    for life in (state or {}).get("lives", []):
        last = life["last_t_mono_ns"] if life["ended"] else now
        lineages.add(
            process_key(life["id"]), life["comm"], life["nodes"], life["first_t_mono_ns"], last
        )
    lineages.add_window(now, w)
    lineages.settle()
    dropped = bool((state or {}).get("lives_dropped"))
    marks = {}
    for p in w["processes"]:
        key = lineages.key.get(process_key(p["id"]))
        members = lineages.members.get(key)
        if p.get("exited") or not members:
            continue
        first = lineages.instances[process_key(p["id"])][2]
        before = sum(1 for f, _, _ in members if f < first)
        if before:
            marks[p["pid"]] = (before, (now - first) / 1e9, dropped)
    return marks


def restart_text(mark):
    """`restarted 2x, 14 s ago`; `+` when ended lives were dropped from the count."""
    count, since, dropped = mark
    return f"restarted {count}{'+' if dropped else ''}x, {since:.0f} s ago"


def handle_of(callback_id):
    return callback_id.split(":")[4]


def _whole(pattern):
    return re.compile(f"(?:{pattern})") if pattern else None


def _infra_callback(c, topic_names):
    if c["kind"] == "service":
        return bool(c.get("service") and INFRA_SERVICES.fullmatch(c["service"]))
    name = topic_names.get(c["topic"])
    return name is not None and bool(INFRA_TOPICS.fullmatch(name))


def visible(w, selection=None, infra=False):
    """`w` without the parameter services, `/rosout`, `/parameter_events` and
    `ros_discovery_info` unless `infra`. With the selection's `node`, `topic` or `exclude`, only
    the named nodes and topics, the topics the named nodes use, the nodes on the named topics,
    their callbacks and subscriptions, and the callbacks without a node of the selected
    processes. A name `exclude` matches is left out."""
    topic_names = {t["id"]: t["name"] for t in w["topics"]}
    topics = [t for t in w["topics"] if infra or not INFRA_TOPICS.fullmatch(t["name"])]
    callbacks = [c for c in w["callbacks"] if infra or not _infra_callback(c, topic_names)]
    nodes, processes = w["nodes"], w["processes"]
    selection = selection or {}
    node_re, topic_re = _whole(selection.get("node")), _whole(selection.get("topic"))
    exclude_re = _whole(selection.get("exclude"))
    owners = None
    if node_re or topic_re or exclude_re:

        def named(regex, name):
            if exclude_re and exclude_re.fullmatch(name):
                return False
            return regex.fullmatch(name) is not None if regex else not (node_re or topic_re)

        def allowed(name):
            return not (exclude_re and exclude_re.fullmatch(name))

        fqn = {n["id"]: n["fqn"] for n in nodes}
        keep_nodes = {i for i, name in fqn.items() if named(node_re, name)}
        keep_topics = {t["id"] for t in topics if named(topic_re, t["name"])}
        for t in topics:
            ends = set(t["publishers"] + t["subscribers"]) & set(fqn)
            if t["id"] in keep_topics:
                keep_nodes |= {o for o in ends if allowed(fqn[o])}
            elif ends & keep_nodes and allowed(t["name"]):
                keep_topics.add(t["id"])
        pids = set(selection.get("pids", []))
        if selection.get("all"):
            pids = {p["pid"] for p in processes}
        nodes = [n for n in nodes if n["id"] in keep_nodes]
        topics = [t for t in topics if t["id"] in keep_topics]
        callbacks = [
            c
            for c in callbacks
            if c["node"] in keep_nodes or (c["node"] not in fqn and pid_of(c["id"]) in pids)
        ]
        shown = {pid_of(c["id"]) for c in callbacks} | {n["pid"] for n in nodes}
        processes = [p for p in processes if p["pid"] in shown]
        owners = keep_nodes | {o for o in _process_owners(w) if pid_of(o) in pids}
    shown_pids = {p["pid"] for p in processes}
    threads = [t for t in w["threads"] if pid_of(t["id"]) in shown_pids]
    shown_topics = {t["id"] for t in topics}
    subscriptions = [
        s
        for s in w["subscriptions"]
        if s["topic"] in shown_topics and (owners is None or s["node"] in owners)
    ]
    return dict(
        w,
        processes=processes,
        threads=threads,
        nodes=nodes,
        callbacks=callbacks,
        topics=topics,
        subscriptions=subscriptions,
        spans=[s for s in w.get("spans", []) if s["pid"] in shown_pids],
        chains=w.get("chains", []),
    )


def _process_owners(w):
    """Subscription owners that are a process, for subscriptions without a node."""
    return {s["node"] for s in w["subscriptions"] if s["node"].startswith("p:")}


def owner_label(w, owner_id):
    """A node's name, or `unlinked` for a process's entities without one, `(cold)` when orma
    attached after the process started."""
    for n in w["nodes"]:
        if n["id"] == owner_id:
            return n["fqn"]
    pid = pid_of(owner_id)
    cold = any(p["pid"] == pid and p["cold"] for p in w["processes"])
    return f"{UNLINKED} (cold)" if cold else UNLINKED


def callback_labels(w):
    """`sub(/chatter)`, `srv(/add)`; a timer has no target and shows its function (`timer cb_fn`),
    or without one the handle (`<timer 0xaaab...>`). The function of a sub or srv is left out: a
    std::bind callback names only its type. Labels that repeat within a node get `#` and the
    handle's last six digits."""
    topic_names = {t["id"]: t["name"] for t in w["topics"]}
    labels = {}
    for c in w["callbacks"]:
        target = topic_names.get(c["topic"]) if c["topic"] else c.get("service")
        kind = {"service": "srv", "unknown": "cb"}.get(c["kind"], c["kind"])
        if c["kind"] in ("timer", "unknown"):
            head = kind
        else:
            head = f"{kind}({target})" if target else kind
        if target:
            labels[c["id"]] = head
        elif c["symbol"]:
            labels[c["id"]] = f"{head} {c['symbol']}"
        else:
            labels[c["id"]] = f"<{head} 0x{handle_of(c['id'])}>"
    seen = {}
    for c in w["callbacks"]:
        seen.setdefault((c["node"] or pid_of(c["id"]), labels[c["id"]]), []).append(c["id"])
    for ids in seen.values():
        if len(ids) > 1:
            for i in ids:
                labels[i] += f" #{handle_of(i)[-6:]}"
    return labels


def callbacks_in_order(w):
    """Callbacks with a node first, by node and label; those without one last, by process."""
    labels = callback_labels(w)
    names = {n["id"]: n["fqn"] for n in w["nodes"]}
    return sorted(
        w["callbacks"],
        key=lambda c: (
            c["node"] not in names,
            names.get(c["node"], ""),
            pid_of(c["id"]),
            labels[c["id"]],
        ),
    )


def _linked(flows, node, input_topic, output_topic):
    """Whether the window measured `input_topic` leading to `output_topic` inside `node`: one way of
    linking them is enough, and several may have seen it."""
    return any(
        (f["node"], f["input"], f["output"]) == (node, input_topic, output_topic) and _certain(f)
        for f in flows
    )


def _certain(flow):
    return not flow["ambiguous"] and flow["kind"] != "blind"


def merged(windows):
    """The nodes, topics and flows of all windows as one, for a graph of what was ever connected."""
    nodes, topics, flows = {}, {}, {}
    for w in windows:
        nodes.update((n["id"], n) for n in w["nodes"])
        for t in w["topics"]:
            seen = topics.setdefault(t["id"], {**t, "publishers": [], "subscribers": []})
            for side in ("publishers", "subscribers"):
                seen[side] = list(dict.fromkeys(seen[side] + t[side]))
        for f in w["flows"]:
            key = (f["node"], f["input"], f["output"], f["kind"])
            seen = flows.setdefault(key, {**f, "count": 0, "ambiguous": 0})
            seen["count"] += f["count"]
            seen["ambiguous"] += f["ambiguous"]
    return {"nodes": [*nodes.values()], "topics": [*topics.values()], "flows": [*flows.values()]}


def linked_chains(w):
    """The chains of topics that measured links make, from a topic no link leads to up to one no
    link leaves, longest first: `(chains, complete)`. A chain is `{"topics", "nodes", "messages",
    "unlinked"}`: the first node publishes the first topic, `messages` is of the link with the
    fewest, and `unlinked` are the nodes that take the last topic and publish without a measured
    link between the two, where the chain may go on. `complete` is as in find_paths."""
    names = {n["id"]: n["fqn"] for n in w["nodes"]}
    topics = {t["id"]: t for t in w["topics"]}
    after, inputs, outputs = {}, set(), set()
    for f in w["flows"]:
        known = f["input"] in topics and f["output"] in topics and f["node"] in names
        if known and f["input"] != f["output"] and _certain(f):
            link = (f["output"], names[f["node"]])
            links = after.setdefault(f["input"], {})
            links[link] = max(links.get(link, 0), f.get("count", 0))
            inputs.add(f["input"])
            outputs.add(f["output"])
    published = {}
    for t in w["topics"]:
        for node in t["publishers"]:
            published.setdefault(node, []).append(t["name"])

    def unlinked(topic):
        linked = {node for _, node in after.get(topic, {})}
        found = {names[n]: published[n] for n in topics[topic]["subscribers"]
                 if n in names and n in published and names[n] not in linked}  # fmt: skip
        return [{"node": n, "publishes": sorted(p)} for n, p in sorted(found.items())]

    # In a graph that is only a cycle no topic is first, so any may be.
    first = sorted(inputs - outputs) or sorted(inputs)
    stack = []
    for t in first:
        owners = {names.get(p, p) for p in topics[t]["publishers"]}
        stack.append(((t,), ("|".join(sorted(owners)) or "?",), None))
    found, steps = [], 0
    while stack and len(found) < MAX_PATHS and steps < MAX_STEPS:
        steps += 1
        path, nodes, messages = stack.pop()
        ahead = [(o, n, c) for (o, n), c in after.get(path[-1], {}).items() if o not in path]
        for topic, node, count in ahead:
            fewest = count if messages is None else min(messages, count)
            stack.append(((*path, topic), (*nodes, node), fewest))
        if not ahead and len(path) > 1:
            found.append(
                {
                    "topics": [topics[t]["name"] for t in path],
                    "nodes": list(nodes),
                    "messages": messages,
                    "unlinked": unlinked(path[-1]),
                }
            )
    found.sort(key=lambda c: (-len(c["topics"]), -c["messages"], c["topics"]))
    return found, not stack


def find_paths(w, start, end, via=(), max_nodes=16, skip_nodes=(), skip_topics=()):
    """The ways from node `start` to node `end` over the topics of `w`, each node once, as
    `(paths, complete)`. A path is `{"nodes", "topics", "unknown"}`, names in flow order;
    `unknown` counts the nodes on it where no flow shows the input leading to the output, so a
    subscriber and a publisher of one node may be unrelated. Fewest unknown first, then shortest.
    `complete` is False when MAX_PATHS or MAX_STEPS cut the search."""
    names = {n["id"]: n["fqn"] for n in w["nodes"]}
    topic_names = {t["id"]: t["name"] for t in w["topics"]}
    edges = {}
    for t in w["topics"]:
        if t["name"] in skip_topics:
            continue
        for publisher in t["publishers"]:
            for subscriber in t["subscribers"]:
                if publisher != subscriber and names.get(subscriber) not in skip_nodes:
                    edges.setdefault(publisher, []).append((t["id"], subscriber))
    # Hops to `end` from each node that reaches it, so the walk leaves dead ends at once.
    behind = {}
    for node, out in edges.items():
        for _, following in out:
            behind.setdefault(following, []).append(node)
    hops = {n: 0 for n, name in names.items() if name == end}
    level = list(hops)
    while level:
        reached = [n for node in level for n in behind.get(node, []) if n not in hops]
        for n in reached:
            hops.setdefault(n, hops[level[0]] + 1)
        level = list(dict.fromkeys(reached))
    stack = [(n, (n,), ()) for n, name in names.items() if name == start and n in hops]
    found = []
    complete = True
    for _ in range(MAX_STEPS):
        if not stack:
            break
        node, nodes, topics = stack.pop()
        if names.get(node) == end:
            if not set(via) <= {names.get(n) for n in nodes}:
                continue
            if len(found) == MAX_PATHS:
                complete = False
                break
            middle = range(1, len(nodes) - 1)
            found.append(
                {
                    "nodes": [names[n] for n in nodes],
                    "topics": [topic_names[t] for t in topics],
                    "unknown": sum(
                        not _linked(w["flows"], nodes[i], topics[i - 1], topics[i]) for i in middle
                    ),
                }
            )
            continue
        ahead = [
            (topic, n)
            for topic, n in edges.get(node, [])
            if n in hops and n not in nodes and len(nodes) + hops[n] < max_nodes
        ]
        # Nearest last: the stack then finds the short ways first.
        for topic, following in sorted(ahead, key=lambda e: -hops[e[1]]):
            stack.append((following, (*nodes, following), (*topics, topic)))
    else:
        complete = complete and not stack
    found.sort(key=lambda p: (p["unknown"], len(p["nodes"]), p["topics"]))
    return found, complete


def message_size(t):
    """Bytes per message: bandwidth over the publish rate, with `--bandwidth` only."""
    if t.get("bw_bps") is None or not t.get("pub_hz"):
        return None
    return t["bw_bps"] / t["pub_hz"]


def segment_warning(w, t):
    """Why Fast DDS may lose messages of the topic: they are larger than the largest shared memory
    segment of a publisher's process (design 20.16.5). None without `--bandwidth`, which gives the
    message size, or without such a publisher."""
    bytes_, pids = message_size(t), {pid_of(p) for p in t["publishers"]}
    if bytes_ is None:
        return None
    own = [
        (max(p["fastdds_shm"]["own_bytes"]), p["pid"])
        for p in w["processes"]
        if p["pid"] in pids and (p.get("fastdds_shm") or {}).get("own_bytes")
    ]
    small = [(segment, pid) for segment, pid in own if segment < bytes_]
    if not small:
        return None
    segment, pid = min(small)
    return (
        f"{t['name']}: a message of {bytes_ / 2**20:.2f} MiB does not fit the Fast DDS shared memory"
        f" segment of process {pid} ({segment / 2**20:.2f} MiB, segment_size)"
    )


def qos_text(profiles):
    """Each different QoS once (design 20.16.3), `-` when orma did not see the endpoints made."""
    texts = [
        f"{q['reliability']} {q['durability']} {q['history']}"
        + (f" {q['depth']}" if q["history"] == "keep_last" else "")
        for q in profiles or []
    ]
    return ", ".join(dict.fromkeys(texts)) or "-"


def publisher_qos(t, owner=None):
    """The QoS of the topic's publishers, or of those of one node."""
    return qos_text(p["qos"] for p in t.get("publisher_qos", []) if owner in (None, p["publisher"]))


LOST_BY = {
    "flux": "flux drops",
    "sequence": "skipped numbers",
    "count": "published - taken",
    "pairing": "not taken in 5 s",
}


def lost_by(s):
    """How the subscription's `lost` was counted, or "" without a count (design 20.16.8)."""
    return LOST_BY.get(s.get("lost_by"), "")


def counts(w, t, s):
    """Publishes of the topic's observed publishers and takes of the subscription in window `w`,
    and whether the window counts: both measured and the subscription connected (`lost` is not
    null) or taking. None for a count not measured."""
    secs = w["window_ns"] / 1e9
    published = None if t is None or t["pub_hz"] is None else t["pub_hz"] * secs
    received = None if s["recv_hz"] is None else s["recv_hz"] * secs
    usable = published is not None and received is not None
    return published, received, usable and (s["lost"] is not None or received > 0)


def ratio(published, received):
    """Takes over publishes, or None where publishes are not known or fewer than the takes by
    more than a boundary moves: a publisher orma does not observe sends to the subscription."""
    if published is None or received is None or published <= 0:
        return None
    if received > published * 1.02 + RATIO_SLACK:
        return None
    return min(1.0, received / published)


class Ratio:
    """Takes over publishes of one subscription over many windows. A run of usable windows
    counts from its second window: the subscription may have connected partway into the first."""

    def __init__(self):
        self.published = self.received = 0.0
        self.windows = 0
        self._was_usable = False

    def add(self, published, received, usable):
        if usable and self._was_usable:
            self.published += published
            self.received += received
            self.windows += 1
        self._was_usable = usable

    def value(self):
        return ratio(self.published, self.received) if self.windows else None
