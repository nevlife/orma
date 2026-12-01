"""Entity views of a `window`: process > node > callback, topics, subscriptions, executors,
threads, GPUs, the host, spans, chains, and orma's own cost."""

from orma_cli import cli
from orma_client import view
from python_qt_binding.QtCore import Qt, Signal
from python_qt_binding.QtGui import QKeySequence
from python_qt_binding.QtWidgets import (
    QCheckBox,
    QDialog,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QLineEdit,
    QPushButton,
    QShortcut,
    QSplitter,
    QTableWidget,
    QTabWidget,
    QTreeWidget,
    QVBoxLayout,
    QWidget,
)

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

TREE_HEADS = ["entity", "kind", "Hz", "expected"] + lat_heads() + ["CPU %"]
TREE_HEADS += ["RSS", "CUDA api", "CUDA sync", "futex"]
TOPIC_HEADS = ["topic", "transport", "pub Hz", "expected", "bandwidth", "drops", "record\ndrops"]
TOPIC_HEADS += ["ambiguous"] + lat_heads("hop ") + ["age\np99", "pub to DDS\np99", "DDS write\np99"]
SUB_HEADS = ["topic", "node", "recv Hz", "loss %", "lost", "intra %"] + lat_heads("hop ")
SUB_HEADS += lat_heads("wake ")
EXECUTOR_HEADS = ["process", "kind", "nodes", "callbacks", "busy %", "on-CPU %"]
EXECUTOR_HEADS += lat_heads("wait ") + lat_heads("dispatch ")
THREAD_HEADS = ["tid", "process", "name", "policy", "CPU %", "in cb\n%"] + lat_heads("sched ")
THREAD_HEADS += lat_heads("futex ") + ["bucket", "cpus"]
BPF_HEADS = ["program", "pid", "run time", "runs"]
MAP_HEADS = ["map", "used", "max", "memlock"]
MISSING_HEADS = ["pid", "method", "point", "reason"]


def process_of(entity_id):
    """`n:`, `c:`, `t:` and `e:` ids start with the process's `<pid>:<starttime>`."""
    return "p:" + ":".join(entity_id.split(":")[1:3])


def process_cells(p):
    comm = (
        f"{p['comm']} ({p['pid']})"
        if "ns_pid" not in p
        else f"{p['comm']} ({p['pid']}/{p['ns_pid']})"
    )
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


def gpu_lines(w):
    lines = []
    for g in cli.host_of(w)["gpus"]:
        mem = (
            "-"
            if g["mem_total_bytes"] is None
            else f"{size(g['mem_used_bytes'])}/{size(g['mem_total_bytes'])}"
        )
        parts = [f"util {num(g['util_pct'])}%", f"mem {mem}", cli.unit(g["clock_mhz"], " MHz")]
        parts += [cli.unit(g["temp_c"], " C"), cli.unit(g["power_w"], " W", "{:.1f}")]
        if g["throttle"]:
            parts.append("throttle " + ",".join(g["throttle"]))
        lines.append(f"GPU {g['index']} {g['name']}: " + ", ".join(parts))
    return "\n".join(lines) or "GPU: -"


def engines_line(w):
    engines = cli.host_of(w).get("engines", [])
    cells = [
        f"{e['name']} {cli.unit(e['clock_mhz'], ' MHz')} {num(e['active_pct'])}%" for e in engines
    ]
    return "engines (clock, powered): " + (", ".join(cells) or "-")


def thermal_line(w):
    zones = cli.host_of(w)["thermal"]
    return "temperature C: " + (
        ", ".join(f"{short_zone(t['name'])} {t['temp_c']:.1f}" for t in zones) or "-"
    )


def throttle_line(w):
    counts = cli.host_of(w)["throttle"]
    return "throttle counts: " + (", ".join(f"{k} {v}" for k, v in counts.items()) or "none")


class HostView(QWidget):
    def __init__(self, parent=None):
        super().__init__(parent)
        self.cpu = QLabel()
        self.memory_bus = QLabel()
        self.udp = QLabel()
        self.thermal = QLabel()
        self.throttle = QLabel()
        self.thermal.setWordWrap(True)
        self.net = make_table(cli.NET_HEADS, stretch=())
        make_sortable(self.net)
        layout = QVBoxLayout(self)
        for label in (self.cpu, self.memory_bus, self.thermal, self.throttle, self.udp):
            layout.addWidget(label)
        layout.addWidget(self.net, 1)

    def show_window(self, w):
        self.cpu.setText(cli.cpu_line(w))
        self.memory_bus.setText(cli.memory_bus_line(w))
        self.udp.setText(cli.udp_line(w))
        self.thermal.setText(thermal_line(w))
        self.throttle.setText(throttle_line(w))
        set_rows(self.net, keyed(cli.net_rows(w)))


class MonitorView(QTabWidget):
    detail_requested = Signal(str)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.tree = QTreeWidget()
        self.tree.setHeaderLabels(TREE_HEADS)
        for c, head in enumerate(TREE_HEADS):
            self.tree.headerItem().setToolTip(c, HEAD_TIPS.get(head, ""))
        self.tree.header().setSectionResizeMode(QHeaderView.Interactive)
        # Callback names run to hundreds of characters of C++ type; the full name is the tooltip.
        self.tree.header().setStretchLastSection(False)
        self.tree.header().setSectionResizeMode(0, QHeaderView.Stretch)
        self.tree.header().setMinimumSectionSize(40)
        self.tree.header().setSortIndicator(-1, Qt.AscendingOrder)
        self.tree.setSortingEnabled(True)
        self.tree.itemDoubleClicked.connect(
            lambda item, _: self.detail_requested.emit(item.data(0, KEY))
        )
        self.topics = make_table(TOPIC_HEADS)
        self.subscriptions = make_table(SUB_HEADS, stretch=(0, 1))
        self.executors = make_table(EXECUTOR_HEADS, stretch=(0, 2))
        self.threads = make_table(THREAD_HEADS, stretch=(1, 2))
        make_sortable(self.threads)
        self.gpus = QLabel()
        self.engines = QLabel()
        self.engines.setWordWrap(True)
        self.cuda = make_table(cli.CUDA_HEADS, stretch=(1,))
        self.copies = make_table(cli.COPY_HEADS, stretch=(1,))
        tables = QSplitter(Qt.Vertical)
        tables.addWidget(self.cuda)
        tables.addWidget(self.copies)
        gpu_tab = QWidget()
        gpu_layout = QVBoxLayout(gpu_tab)
        gpu_layout.addWidget(self.gpus)
        gpu_layout.addWidget(self.engines)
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
        cost = QTabWidget()
        cost.addTab(self.bpf, "eBPF")
        cost.addTab(self.maps, "Maps")
        cost.addTab(self.missing, "Probes missing")
        self.addTab(cost, "orma cost")
        self.infra = QCheckBox("Internal topics and services")
        self.infra.toggled.connect(lambda _: self._last and self.show_window(self._last))
        self.search = QLineEdit()
        self.search.setPlaceholderText("search")
        self.search.setClearButtonEnabled(True)
        self.search.textChanged.connect(lambda _: self._last and self.show_window(self._last))
        # Esc, or a click on a header, lets go of the selected row.
        QShortcut(QKeySequence(Qt.Key_Escape), self, self.clear_selection)
        self.tree.header().sectionClicked.connect(lambda _: self.clear_selection())
        self.selection = None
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
        if raw is not self._last:
            self.since.add(raw)
        self._last = raw
        w = view.visible(raw, self.selection, self.infra.isChecked())
        topics = {t["id"]: t["name"] for t in w["topics"]}
        self._fill_tree(w)
        set_rows(
            self.topics,
            [
                (
                    t["id"],
                    [t["name"], t["transport"], num(t["pub_hz"]), num(t["expected_hz"])]
                    + ["-" if t["bw_bps"] is None else size(t["bw_bps"]) + "/s"]
                    + [warn_if(t["drops"]["publish"]), warn_if(t["drops"]["record"])]
                    + [warn_if(t["drops"]["ambiguous"])]
                    + self.since.lat(t["id"], "hop", t["hop"])
                    + [p99(t["age_pub"]), p99(t.get("pub_to_dds"))]
                    + [p99(t.get("dds_write"))],
                )
                for t in w["topics"]
            ],
        )
        set_rows(
            self.subscriptions,
            [
                (
                    s["id"],
                    [topics[s["topic"]], view.owner_label(w, s["node"])]
                    + [num(s["recv_hz"]), warn_if(s["loss_pct"], num(s["loss_pct"]))]
                    + [warn_if(s["lost"]), num(s["intra_pct"])]
                    + self.since.lat(s["id"], "hop", s["hop"])
                    + self.since.lat(s["id"], "wake", s["wake"]),
                )
                for s in w["subscriptions"]
            ],
        )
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
        self.gpus.setText(gpu_lines(w))
        self.engines.setText(engines_line(w))
        set_rows(self.cuda, keyed(cli.cuda_rows(w)))
        set_rows(self.copies, [(f"{r[0]}:{r[2]}", r) for r in cli.copy_rows(w)])
        self.host.show_window(w)
        set_rows(self.spans, [(s["id"], row) for s, row in zip(w["spans"], cli.span_rows(w))])
        set_rows(self.chains, keyed(cli.chain_rows(w)))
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
        n = len(THREAD_HEADS)
        hide_empty(self.threads, range(n - 6, n - 2))
        n = len(TOPIC_HEADS)
        hide_empty(self.topics, [4] + list(range(n - 2, n)))
        self._apply_search()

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
        grow_columns(self.tree.header(), self.tree.sizeHintForColumn, first=1)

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
            add(p["id"], None, process_cells(p), "info" if p["exited"] else None)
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
        self.setAttribute(Qt.WA_DeleteOnClose)
