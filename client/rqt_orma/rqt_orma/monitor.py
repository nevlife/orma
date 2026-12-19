"""Entity views of a `window`: process > node > callback, topics, subscriptions, executors,
threads, GPUs, the host, spans, chains, and orma's own cost."""

from orma_cli import cli, consistency
from orma_client import view
from python_qt_binding.QtCore import Qt, Signal
from python_qt_binding.QtGui import QKeySequence
from python_qt_binding.QtWidgets import (
    QCheckBox,
    QDialog,
    QGridLayout,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QPushButton,
    QSplitter,
    QTableWidget,
    QTabWidget,
    QTreeWidget,
    QVBoxLayout,
    QWidget,
)

try:
    from python_qt_binding.QtGui import QShortcut  # Qt 6
except ImportError:
    from python_qt_binding.QtWidgets import QShortcut  # Qt 5

from .common import (
    HEAD_TIPS,
    hide_empty,
    RIGHT,
    Since,
    SortTreeItem,
    grow_columns,
    KEY,
    icon,
    lat,
    lat_heads,
    make_sortable,
    make_table,
    ns,
    num,
    p99,
    row_key,
    set_rows,
    size,
    warn_if,
)
from .readout import Readout

TREE_HEADS = ["entity", "kind", "Hz", "expected"] + lat_heads() + ["CPU %"]
TREE_HEADS += ["RSS", "CUDA api", "CUDA sync", "futex"]
TOPIC_HEADS = ["topic", "transport", "pub Hz", "expected", "bandwidth", "msg size", "drops"]
TOPIC_HEADS += ["record\ndrops"]
TOPIC_HEADS += ["ambiguous"] + lat_heads("hop ") + ["age\np99", "pub to DDS\np99", "DDS write\np99"]
TOPIC_HEADS += ["rmw publish\np99", "publisher QoS"]
SUB_HEADS = ["topic", "node", "recv Hz", "recv/pub\n%", "loss %", "lost", "lost by", "intra %"]
SUB_HEADS += lat_heads("hop ")
SUB_HEADS += lat_heads("wake ") + ["rmw take\np99", "seq lost", "DDS lost", "evicted", "QoS"]
EXECUTOR_HEADS = ["process", "kind", "nodes", "callbacks", "busy %", "on-CPU %"]
EXECUTOR_HEADS += lat_heads("wait ") + lat_heads("dispatch ")
THREAD_HEADS = ["tid", "process", "name", "policy", "CPU %", "in cb\n%"] + lat_heads("sched ")
THREAD_HEADS += lat_heads("futex ") + ["bucket", "cpus"]
BPF_HEADS = ["program", "pid", "run time", "runs"]
MAP_HEADS = ["map", "used", "max", "memlock"]
MISSING_HEADS = ["pid", "method", "point", "reason"]
CHECK_HEADS = ["rule", "entity", "detail"]
NOT_LIVE = (
    "Not checked live: taken_over_published (only a recording made with --all and uprobe sees"
    " every publisher). long_window compares with the configured window."
)


def process_of(entity_id):
    """`n:`, `c:`, `t:` and `e:` ids start with the process's `<pid>:<starttime>`."""
    return "p:" + ":".join(entity_id.split(":")[1:3])


def process_cells(p, mark=None):
    comm = (
        f"{p['comm']} ({p['pid']})"
        if "ns_pid" not in p
        else f"{p['comm']} ({p['pid']}/{p['ns_pid']})"
    )
    if mark:
        comm += f", {view.restart_text(mark)}"
    flags = [f for f in ("exited", "cold") if p[f]]
    kind = ", ".join(([p["method"]] if p["method"] else []) + flags) or "-"
    rss = size(p["rss_bytes"]) if p["pss_bytes"] is None else f"{size(p['pss_bytes'])} PSS"
    return [comm, kind, "-", "-"] + ["-"] * 4 + [num(p["cpu_pct"]), rss] + ["-"] * 3


def node_cells(n):
    return [n["fqn"], "node", num(n["cb_hz"]), "-"] + ["-"] * 4 + [num(n["cpu_pct"])] + ["-"] * 4


def callback_cells(c, label, since):
    return (
        [label, c["kind"], num(c["hz"]), num(c["expected_hz"])]
        + since.lat(c["id"], "duration", c["duration"])
        + ["-", "-"]
        + cli.cuda_cells(c.get("cuda"))
        + [ns(c.get("futex_mean_ns"))]
    )


def keyed(rows):
    return [(str(row[0]), row) for row in rows]


def short_zone(name):
    return name[: -len("-thermal")] if name.endswith("-thermal") else name


def pct_bar(value, text=None):
    return (value, "-" if value is None else (text or f"{value:.1f}%"))


def gpu_rows(w):
    return [
        (
            g["index"],
            [f"{g['index']} {g['name']}", pct_bar(g["util_pct"])]
            + [
                "-"
                if g["mem_total_bytes"] is None
                else f"{size(g['mem_used_bytes'])}/{size(g['mem_total_bytes'])}"
            ]
            + [
                cli.unit(g["clock_mhz"], " MHz"),
                cli.unit(g["temp_c"], " C"),
                cli.unit(g["power_w"], " W", "{:.1f}"),
            ]
            + [",".join(g["throttle"]) or "-"],
        )
        for g in cli.host_of(w)["gpus"]
    ]


def engine_rows(w):
    return [
        (e["name"], [e["name"], cli.unit(e["clock_mhz"], " MHz"), pct_bar(e["active_pct"])])
        for e in cli.host_of(w).get("engines", [])
    ]


def usage_rows(w):
    """The whole machine from the window's `host.usage`: CPU in % of one CPU, memory, swap."""
    usage = cli.host_of(w).get("usage") or {}
    rows = []
    cpu, n = usage.get("cpu_pct"), len(usage.get("cpus", []))
    if cpu is not None and n:
        rows.append(("use", [f"CPU use ({n})", pct_bar(cpu / n, f"{cpu:.0f}% of {n * 100}%")]))
    m = usage.get("memory")
    if m is not None:
        used, total = m["total_bytes"] - m["available_bytes"], m["total_bytes"]
        text = f"{size(used)} of {size(total)}"
        rows.append(("memory", ["memory used", pct_bar(used * 100 / total, text)]))
        swap, total = m["swap_total_bytes"] - m["swap_free_bytes"], m["swap_total_bytes"]
        pct = swap * 100 / total if total else None
        rows.append(("swap", ["swap used", pct_bar(pct, f"{size(swap)} of {size(total)}")]))
        if m.get("shmem_bytes") is not None:
            rows.append(("shmem", ["shmem (tmpfs, shared)", size(m["shmem_bytes"])]))
    return rows


def shm_rows(w):
    """`/dev/shm` by the name's owner; smallest and largest are of the segments."""
    s = (cli.host_of(w).get("usage") or {}).get("dev_shm")
    if s is None:
        return []
    total = "all (first files only)" if s["truncated"] else "all"
    rows = [("", [total, str(s["files"]), size(s["bytes"]), size(s["allocated_bytes"]), ""])]
    for g in s["groups"]:
        span = f"{size(g['min_file_bytes'])} .. {size(g['max_file_bytes'])}"
        cells = [g["name"], str(g["files"]), size(g["bytes"]), size(g["allocated_bytes"]), span]
        rows.append((g["name"], cells))
    return rows


def system_rows(w):
    host = cli.host_of(w)
    mhz = [m for m in host["cpu_mhz"] if m is not None]
    cpu = f"{min(mhz)} / {sum(mhz) / len(mhz):.0f} / {max(mhz)} MHz" if mhz else "-"
    rows = usage_rows(w) + [("cpu", [f"CPU clock ({len(host['cpu_mhz'])})", cpu])]
    bus = host.get("memory_bus")
    if bus is not None:
        gbps = bus.get("gbps")
        text = f"{bus['util_pct']:.1f}%" + ("" if gbps is None else f", {gbps:.1f} GB/s")
        rows.append(
            ("bus", [f"memory bus ({bus['clock_mhz']} MHz)", pct_bar(bus["util_pct"], text)])
        )
    u = host.get("udp")
    if u is not None:
        errors = f"{u['in_errors']} / {u['rcvbuf_errors']} / {u['sndbuf_errors']} / {u['no_ports']}"
        rows.append(("udp", ["UDP in / rcvbuf / sndbuf / no port", errors]))
    for source, rail, watts in cli.power_rows(w):
        rows.append(
            (
                f"power:{source}:{rail}",
                [f"power {source} {rail}", watts if rail != "-" else f"- ({watts})"],
            )
        )
    counts = ", ".join(f"{k} {v}" for k, v in host["throttle"].items())
    rows.append(("throttle", ["throttle counts", counts or "none"]))
    return rows


def other_rows(w):
    """The host's CPU by who used it, then the processes orma does not observe (design 20.17.1)."""
    split = cli.split_line(w)
    rows = [("split", ["CPU by process", split.removeprefix("cpu by process: ")])] if split else []
    for r in cli.other_rows(w):
        rows.append(
            (
                f"{r[0]}:{r[1]}",
                [
                    f"{r[1]} ({r[0]})" if r[0] != "-" else r[1],
                    f"{r[2]}{'' if r[2] == '-' else '%'}, {r[3]}",
                ],
            )
        )
    return rows


def cpu_rows(w):
    host = cli.host_of(w)
    busy = (host.get("usage") or {}).get("cpus", [])
    rows = []
    for n in range(max(len(busy), len(host["cpu_mhz"]))):
        pct = busy[n] if n < len(busy) else None
        mhz = host["cpu_mhz"][n] if n < len(host["cpu_mhz"]) else None
        rows.append((n, [f"cpu{n}", pct_bar(pct), cli.unit(mhz, " MHz")]))
    return rows


def disk_rows(w):
    disks = (cli.host_of(w).get("usage") or {}).get("disks", [])
    return [
        (d["name"], [d["name"], cli.rate(d["read_bps"]), cli.rate(d["write_bps"])]) for d in disks
    ]


def thermal_rows(w):
    return [
        (t["name"], [short_zone(t["name"]), pct_bar(t["temp_c"], f"{t['temp_c']:.1f} C")])
        for t in cli.host_of(w)["thermal"]
    ]


def net_rows(w):
    """Interfaces that moved anything; the idle ones are one line."""
    rows = []
    for n in cli.host_of(w)["net"]:
        if not (n["rx_bps"] or n["tx_bps"]):
            continue
        faults = n["rx_drops"] + n["tx_drops"] + n["rx_errors"] + n["tx_errors"]
        rows.append(
            (
                n["name"],
                [n["name"], cli.rate(n["rx_bps"]), cli.rate(n["tx_bps"])]
                + [num(n["rx_pps"]), num(n["tx_pps"]), str(faults)],
            )
        )
    return rows


def idle_interfaces(w):
    idle = [n["name"] for n in cli.host_of(w)["net"] if not (n["rx_bps"] or n["tx_bps"])]
    return "idle: " + (", ".join(idle) or "-")


def message_size(w, t):
    text = size(view.message_size(t))
    return (text, "warn") if view.segment_warning(w, t) else text


class HostView(QWidget):
    """The window's host, whichever host that is: nothing here reads this computer."""

    def __init__(self, parent=None):
        super().__init__(parent)
        self.system = Readout(
            "System", [("", "UDP in / rcvbuf / sndbuf / no port"), ("", "000.0%, 00.0 GB/s")]
        )
        self.cpus = Readout("CPU", [("cpu", "cpu11"), ("use", ""), ("clock", "0000 MHz")])
        self.disks = Readout(
            "Disk", [("disk", "nvme0n1"), ("read", "000.0MiB/s"), ("write", "000.0MiB/s")]
        )
        self.thermal = Readout("Temperature", [("zone", "soc0-thermal"), ("", "000.0 C")])
        heads = [("/dev/shm", "all (first files only)"), ("files", "00000")]
        heads += [("size", "000.0MiB"), ("allocated", "000.0MiB")]
        self.shm = Readout("Shared memory", heads + [("segments", "000.0KiB .. 000.0MiB")])
        heads = [("interface", "tailscale0"), ("rx", "000.0MiB/s"), ("tx", "000.0MiB/s")]
        heads += [("rx pps", "00000.0"), ("tx pps", "00000.0"), ("drops+errors", "000000")]
        self.net = Readout("Network", heads)
        self.others = Readout(
            "Other processes",
            [("process", "gnome-shell (12345)"), ("", "000.0%, 000.0MiB")],
            keep=False,
        )
        self.idle = QLabel()
        self.idle.setWordWrap(True)
        self.net.grid.addWidget(self.idle, 100, 0, 1, len(heads))
        layout = QGridLayout(self)
        layout.addWidget(self.system, 0, 0)
        layout.addWidget(self.thermal, 0, 1)
        layout.addWidget(self.cpus, 0, 2, 2, 1)
        layout.addWidget(self.disks, 1, 0, 1, 2)
        layout.addWidget(self.net, 2, 0, 1, 2)
        layout.addWidget(self.shm, 3, 0, 1, 2)
        layout.addWidget(self.others, 4, 0, 1, 2)
        layout.setRowStretch(5, 1)
        layout.setColumnStretch(3, 1)

    def show_window(self, w):
        self.system.set_rows(system_rows(w))
        self.cpus.set_rows(cpu_rows(w))
        self.disks.set_rows(disk_rows(w))
        self.thermal.set_rows(thermal_rows(w))
        self.net.set_rows(net_rows(w))
        self.shm.set_rows(shm_rows(w))
        self.others.set_rows(other_rows(w))
        self.idle.setText(idle_interfaces(w))


class MonitorView(QTabWidget):
    detail_requested = Signal(str)
    RENDER_HIDDEN = False

    def __init__(self, parent=None):
        super().__init__(parent)
        self.tree = QTreeWidget()
        self.tree.setHeaderLabels(TREE_HEADS)
        for c, head in enumerate(TREE_HEADS):
            self.tree.headerItem().setToolTip(c, HEAD_TIPS.get(head, ""))
        self.tree.header().setSectionResizeMode(QHeaderView.ResizeMode.Interactive)
        # Callback names run to hundreds of characters of C++ type; the full name is the tooltip.
        self.tree.header().setStretchLastSection(False)
        self.tree.header().setSectionResizeMode(0, QHeaderView.ResizeMode.Stretch)
        self.tree.header().setMinimumSectionSize(40)
        self.tree.header().setSortIndicator(-1, Qt.SortOrder.AscendingOrder)
        self.tree.setSortingEnabled(True)
        self.tree.itemDoubleClicked.connect(
            lambda item, _: self.detail_requested.emit(item.data(0, KEY))
        )
        self.topics = make_table(TOPIC_HEADS)
        self.subscriptions = make_table(SUB_HEADS, stretch=(0, 1))
        self.executors = make_table(EXECUTOR_HEADS, stretch=(0, 2))
        self.threads = make_table(THREAD_HEADS, stretch=(1, 2))
        make_sortable(self.threads)
        heads = [
            ("gpu", "0 gpu"),
            ("util", ""),
            ("memory", "00.0GiB/00.0GiB"),
            ("clock", "0000 MHz"),
        ]
        heads += [("temp", "000 C"), ("power", "00.0 W"), ("throttle", "throttle")]
        self.gpus = Readout("GPU", heads)
        self.engines = Readout(
            "Engines", [("engine", "nvjpg1"), ("clock", "0000 MHz"), ("powered", "")]
        )
        self.cuda = make_table(cli.CUDA_HEADS, stretch=(1,))
        self.copies = make_table(cli.COPY_HEADS, stretch=(1,))
        tables = QSplitter(Qt.Orientation.Vertical)
        tables.addWidget(self.cuda)
        tables.addWidget(self.copies)
        gpu_tab = QWidget()
        gpu_layout = QVBoxLayout(gpu_tab)
        top = QHBoxLayout()
        top.addWidget(self.gpus)
        top.addWidget(self.engines)
        top.addStretch()
        gpu_layout.addLayout(top)
        gpu_layout.addWidget(tables, 1)
        self.host = HostView()
        self.spans = make_table(cli.SPAN_HEADS)
        self.chains = make_table(cli.CHAIN_HEADS)
        self.bpf = make_table(BPF_HEADS)
        self.maps = make_table(MAP_HEADS)
        self.missing = make_table(MISSING_HEADS)
        for table in (self.topics, self.subscriptions, self.executors):
            make_sortable(table)
        for table in (self.cuda, self.copies, self.spans, self.chains, self.bpf, self.maps):
            make_sortable(table)
        make_sortable(self.missing)
        self.checks = make_table(CHECK_HEADS, stretch=(1, 2))
        make_sortable(self.checks)
        checks_tab = QWidget()
        checks_layout = QVBoxLayout(checks_tab)
        checks_layout.setContentsMargins(0, 0, 0, 0)
        checks_layout.addWidget(self.checks)
        note = QLabel(NOT_LIVE)
        note.setWordWrap(True)
        checks_layout.addWidget(note)
        for table in (self.topics, self.subscriptions, self.executors, self.threads):
            table.cellDoubleClicked.connect(
                lambda row, _, t=table: self.detail_requested.emit(row_key(t, row))
            )
        self.addTab(self.tree, "Processes")
        self.addTab(self.topics, "Topics")
        self.addTab(self.subscriptions, "Subscriptions")
        self.addTab(self.executors, "Executors")
        self.addTab(self.threads, "Threads")
        self.addTab(gpu_tab, "GPU")
        self.addTab(self.host, "Host")
        self.addTab(self.spans, "Spans")
        self.addTab(self.chains, "Chains")
        self.addTab(checks_tab, "Checks")
        cost = QTabWidget()
        cost.addTab(self.bpf, "eBPF")
        cost.addTab(self.maps, "Maps")
        cost.addTab(self.missing, "Probes missing")
        self.addTab(cost, "orma cost")
        self._fills = {
            self.tree: self._fill_tree,
            self.topics: self._fill_topics,
            self.subscriptions: self._fill_subscriptions,
            self.executors: self._fill_executors,
            self.threads: self._fill_threads,
            gpu_tab: self._fill_gpu,
            self.host: self.host.show_window,
            self.spans: self._fill_spans,
            self.chains: self._fill_chains,
            cost: self._fill_cost,
        }
        self.currentChanged.connect(lambda _: self._last and self.show_window(self._last))
        self.infra = QCheckBox("Internal topics and services")
        self.infra.toggled.connect(lambda _: self._last and self.show_window(self._last))
        self.search = QLineEdit()
        self.search.setPlaceholderText("search")
        self.search.setClearButtonEnabled(True)
        self.search.textChanged.connect(lambda _: self._last and self.show_window(self._last))
        # Esc, or a click on a header, lets go of the selected row.
        QShortcut(QKeySequence(Qt.Key.Key_Escape), self, self.clear_selection)
        self.tree.header().sectionClicked.connect(lambda _: self.clear_selection())
        self.selection = None
        self.state = None  # the last `state`: its lives mark restarted processes
        self.marks = {}
        self.findings = None  # None until a window after the first
        self.collapsed = set()
        self._items = {}
        self._last = None
        self.since = Since()
        reset = QPushButton("Reset p50-max")
        reset.setToolTip("Latency columns sum every window since the start; start over from now.")
        reset.clicked.connect(self.since.reset)
        corner = QWidget()
        row = QHBoxLayout(corner)
        row.setContentsMargins(0, 0, 0, 0)
        row.addWidget(self.search)
        row.addWidget(self.infra)
        row.addWidget(reset)
        self.setCornerWidget(corner)

    def clear_selection(self):
        self.tree.setCurrentItem(None)
        self.tree.clearSelection()
        for table in self.findChildren(QTableWidget):
            table.clearSelection()

    def show_window(self, raw):
        """Only the tab in view is filled: the others are filled from the last window when they
        are shown. Filling every table each window took most of the UI thread."""
        if raw is not self._last:
            self.since.add(raw)
            self._check(raw)
        self._last = raw
        self.marks = view.restart_marks(self.state, raw)
        w = view.visible(raw, self.selection, self.infra.isChecked())
        current = self.currentWidget()
        for tab, fill in self._fills.items():
            if self.RENDER_HIDDEN or tab is current:
                fill(w)
        self._apply_search()

    def _check(self, raw):
        """The consistency rules of design 20.17.8 on each window but the first (design
        20.17.12), counted in the tab's title even while another tab is in view."""
        first = self.findings is None
        self.findings = []
        if not first:
            cpus = len((raw.get("host") or {}).get("cpu_mhz") or []) or 1
            window_s = ((self.state or {}).get("monitor") or {}).get("window_s")
            usual = window_s * 1e9 if window_s else None
            self.findings = consistency.window_findings(raw, cpus, False, usual)
        index = self.indexOf(self.checks.parentWidget())
        self.setTabText(index, f"Checks ({len(self.findings)})" if self.findings else "Checks")
        self.setTabIcon(index, icon("warn") if self.findings else icon("ok"))
        set_rows(
            self.checks,
            [(f"{r}:{e}", [(r, "warn"), e, d]) for r, e, d in self.findings],
        )

    def _fill_topics(self, w):
        set_rows(
            self.topics,
            [
                (
                    t["id"],
                    [t["name"], t["transport"], num(t["pub_hz"]), num(t["expected_hz"])]
                    + ["-" if t["bw_bps"] is None else size(t["bw_bps"]) + "/s"]
                    + [message_size(w, t)]
                    + [warn_if(t["drops"]["publish"]), warn_if(t["drops"]["record"])]
                    + [warn_if(t["drops"]["ambiguous"])]
                    + self.since.lat(t["id"], "hop", t["hop"])
                    + [p99(t["age_pub"]), p99(t.get("pub_to_dds"))]
                    + [p99(t.get("dds_write")), p99(t.get("rmw_publish"))]
                    + [view.publisher_qos(t)],
                )
                for t in w["topics"]
            ],
        )
        n = len(TOPIC_HEADS)
        hide_empty(self.topics, [4, 5] + list(range(n - 4, n)))

    def _fill_subscriptions(self, w):
        topics = {t["id"]: t for t in w["topics"]}

        def received(s):
            published, taken, usable = view.counts(w, topics.get(s["topic"]), s)
            r = view.ratio(published, taken) if usable else None
            return num(None if r is None else r * 100)

        set_rows(
            self.subscriptions,
            [
                (
                    s["id"],
                    [topics[s["topic"]]["name"], view.owner_label(w, s["node"])]
                    + [num(s["recv_hz"]), received(s), warn_if(s["loss_pct"], num(s["loss_pct"]))]
                    + [warn_if(s["lost"]), view.lost_by(s), num(s["intra_pct"])]
                    + self.since.lat(s["id"], "hop", s["hop"])
                    + self.since.lat(s["id"], "wake", s["wake"])
                    + [p99(s.get("rmw_take")), warn_if(s.get("seq_lost"))]
                    + [warn_if(s.get("transport_lost")), warn_if(s.get("history_evicted"))]
                    + [view.qos_text(s.get("qos"))],
                )
                for s in w["subscriptions"]
            ],
        )
        n = len(SUB_HEADS)
        hide_empty(self.subscriptions, range(n - 5, n))

    def _fill_executors(self, w):
        comms = {p["pid"]: f"{p['comm']} ({p['pid']})" for p in w["processes"]}
        names = {n["id"]: n["fqn"] for n in w["nodes"]}
        set_rows(
            self.executors,
            [
                (
                    e["id"],
                    [comms.get(view.pid_of(e["id"]), "-"), e["kind"]]
                    + [", ".join(names.get(n, n) for n in e["nodes"]) or "-", len(e["callbacks"])]
                    + [num(e["busy_pct"]), num(e["oncpu_pct"])]
                    + self.since.lat(e["id"], "wait", e["wait"])
                    + self.since.lat(e["id"], "dispatch", e["dispatch"]),
                )
                for e in w["executors"]
            ],
        )

    def _fill_threads(self, w):
        comms = {p["pid"]: f"{p['comm']} ({p['pid']})" for p in w["processes"]}
        threads = [(t, comms.get(view.pid_of(t["id"]), "-")) for t in w["threads"]]
        set_rows(
            self.threads,
            [
                (
                    t["id"],
                    [
                        t["tid"],
                        comm,
                        t["name"],
                        t["policy"] if t["policy"] == "other" else f"{t['policy']} {t['prio']}",
                        num(t["cpu_pct"]),
                    ]
                    + [num(t["in_callback_cpu_pct"])]
                    + self.since.lat(t["id"], "cpu_wait", t["cpu_wait"])
                    + lat(t.get("futex"))
                    + [t["bucket"], ",".join(str(c) for c in t["cpus"])],
                )
                for t, comm in threads
            ],
        )
        n = len(THREAD_HEADS)
        hide_empty(self.threads, range(n - 6, n - 2))

    def _fill_gpu(self, w):
        self.gpus.set_rows(gpu_rows(w))
        self.engines.set_rows(engine_rows(w))
        set_rows(self.cuda, keyed(cli.cuda_rows(w)))
        set_rows(self.copies, [(f"{r[0]}:{r[2]}", r) for r in cli.copy_rows(w)])

    def _fill_spans(self, w):
        set_rows(self.spans, [(s["id"], row) for s, row in zip(w["spans"], cli.span_rows(w))])

    def _fill_chains(self, w):
        set_rows(self.chains, keyed(cli.chain_rows(w)))

    def _fill_cost(self, w):
        a = w["agent"]
        set_rows(
            self.bpf,
            [
                (b["prog"], [b["prog"], b["pid"] or "all", ns(b["run_time_ns"]), b["run_cnt"]])
                for b in a["bpf"]
            ],
        )
        set_rows(
            self.maps,
            [
                (m["name"], [m["name"], m["used"], m["max"], size(m["memlock_bytes"])])
                for m in a["maps"]
            ],
        )
        set_rows(
            self.missing,
            [
                (m["point"], [(m["pid"], "warn"), m["method"], m["point"], m["reason"]])
                for m in a["probes_missing"]
            ],
        )

    def _apply_search(self):
        """Rows of every tab that contain the search text; a tree row shows with its match."""
        text = self.search.text().strip().lower()
        for table in self.findChildren(QTableWidget):
            for r in range(table.rowCount()):
                cells = (table.item(r, c) for c in range(table.columnCount()))
                hit = not text or any(c is not None and text in c.text().lower() for c in cells)
                table.setRowHidden(r, not hit)

        def show(item, shown_above):
            hit = shown_above or not text
            hit = hit or any(text in item.text(c).lower() for c in range(item.columnCount()))
            below = [show(item.child(i), hit) for i in range(item.childCount())]
            item.setHidden(not (hit or any(below)))
            return hit or any(below)

        for i in range(self.tree.topLevelItemCount()):
            show(self.tree.topLevelItem(i), False)

    def _fit_value_columns(self):
        grow_columns(
            self.tree.header(), self.tree.sizeHintForColumn, range(1, self.tree.columnCount())
        )

    def _fill_tree(self, w):
        """Rebuilt every window; expansion, selection and scroll carry over by entity id."""
        tree = self.tree
        for key, item in self._items.items():
            if item.childCount() and not item.isExpanded():
                self.collapsed.add(key)
            elif item.isExpanded():
                self.collapsed.discard(key)
        selected = tree.currentItem().data(0, KEY) if tree.currentItem() else None
        scroll = tree.verticalScrollBar().value()
        tree.clear()
        items = {}

        def add(key, parent, cells, status=None):
            item = SortTreeItem(tree if parent is None else items[parent], [str(c) for c in cells])
            item.setData(0, KEY, key)
            for column, cell in enumerate(cells):
                item.setToolTip(column, str(cell))
            for column in range(2, len(cells)):
                item.setTextAlignment(column, RIGHT)
            if status:
                item.setIcon(0, icon(status))
            items[key] = item
            return item

        for p in w["processes"]:
            mark = self.marks.get(p["pid"])
            add(p["id"], None, process_cells(p, mark), "info" if p["exited"] or mark else None)
        for n in w["nodes"]:
            add(n["id"], process_of(n["id"]), node_cells(n))
        labels = view.callback_labels(w)
        for c in view.callbacks_in_order(w):
            parent = c["node"]
            if parent not in items:
                process = process_of(c["id"])
                parent = process + ":" + view.UNLINKED
                if parent not in items:
                    label = view.owner_label(w, process)
                    add(parent, process, [label] + ["-"] * (len(TREE_HEADS) - 1))
            add(c["id"], parent, callback_cells(c, labels[c["id"]], self.since))
        for key, item in items.items():
            item.setExpanded(key not in self.collapsed)
            if key == selected:
                tree.setCurrentItem(item)
        # CUDA and futex are opt-in: their columns show once a row has a value.
        for column in range(len(TREE_HEADS) - 3, len(TREE_HEADS)):
            tree.setColumnHidden(column, all(i.text(column) == "-" for i in items.values()))
        self._fit_value_columns()
        tree.verticalScrollBar().setValue(scroll)
        self._items = items


class DetailDialog(QDialog):
    def __init__(self, reply, parent=None):
        super().__init__(parent)
        self.setWindowTitle(f"{reply['entity']} ({reply['what']})")
        layout = QVBoxLayout(self)
        rows = []
        for field, hist in sorted(reply["hists"].items()):
            for i, count in enumerate(hist["counts"]):
                if count:
                    rows.append((field, [field, f"{ns(1 << i)} - {ns(2 << i)}", count]))
        self.table = make_table(["field", "bucket", "count"])
        set_rows(self.table, rows)
        layout.addWidget(self.table)
        self.resize(480, 360)
        self.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose)
