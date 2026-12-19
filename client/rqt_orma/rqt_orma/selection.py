"""Collection method and target selection (the `select` and `configure` requests). The
selection lives in orma-collectd and is shared by every client, so this view shows the
state's selection until the user edits it, and Apply sends it. Nodes, topics and chain topics
are picked from the names of the last windows; the picks go out as full-name regexes."""

import re

import orma_client
from orma_client import OrmaError
from python_qt_binding.QtCore import Qt
from python_qt_binding.QtWidgets import (
    QCheckBox,
    QComboBox,
    QDoubleSpinBox,
    QFormLayout,
    QGridLayout,
    QHBoxLayout,
    QLabel,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QPushButton,
    QTableWidgetItem,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from .common import make_table

HEADS = ["pid", "comm", "distro", "methods available", "method"]
EXTRAS = {
    "bandwidth": "DDS serialized size per topic (uprobe)",
    "sched": "CPU time inside callbacks and scheduling latency (ormad)",
    "malloc": "allocations per callback (preload only)",
    "pss": "proportional memory per process, read every 5 s",
    "gpu": "CUDA driver API calls: GPU tab, CUDA columns",
    "dds": "DDS write calls: DDS column of the topic delay",
    "rmw": "rmw publish and take calls: rmw columns of topics and subscriptions",
    "futex": "futex waits per thread (ormad): Threads tab",
    "loss": "DDS sample loss and history drops per subscription: Subscriptions tab",
}
NAMES = ("node", "topic", "exclude")
ALL_HELP = "Every live process; those not started with orma run get uprobe."
METHOD_HELP = "preload and lttng are offered only for a process started with them (orma run)."


def to_regex(names):
    return "|".join(re.escape(n) for n in names)


def from_regex(regex):
    return [re.sub(r"\\(.)", r"\1", n) for n in regex.split("|")] if regex else []


class NameList(QWidget):
    """Names with a check box each, filtered by a search line."""

    def __init__(self, on_edit, parent=None):
        super().__init__(parent)
        self.search = QLineEdit()
        self.search.setPlaceholderText("search")
        self.list = QListWidget()
        self.search.textChanged.connect(self._filter)
        self.list.itemChanged.connect(on_edit)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.search)
        layout.addWidget(self.list)

    def names(self):
        return [self.list.item(i).text() for i in range(self.list.count())]

    def checked(self):
        items = (self.list.item(i) for i in range(self.list.count()))
        return [i.text() for i in items if i.checkState() == Qt.CheckState.Checked]

    def set_names(self, names, checked):
        """The names in order with `checked` ticked; checked names not in `names` are kept."""
        self.list.blockSignals(True)
        self.list.clear()
        for name in sorted(set(names) | set(checked)):
            item = QListWidgetItem(name)
            item.setFlags(Qt.ItemFlag.ItemIsEnabled | Qt.ItemFlag.ItemIsUserCheckable)
            item.setCheckState(
                Qt.CheckState.Checked if name in checked else Qt.CheckState.Unchecked
            )
            self.list.addItem(item)
        self.list.blockSignals(False)
        self._filter(self.search.text())

    def _filter(self, text):
        for i in range(self.list.count()):
            item = self.list.item(i)
            item.setHidden(text.lower() not in item.text().lower())


class ChainEditor(QWidget):
    """Chains as a list; a new one is built by adding topics in order."""

    def __init__(self, on_edit, parent=None):
        super().__init__(parent)
        self.on_edit = on_edit
        self.list = QListWidget()
        self.name = QLineEdit()
        self.name.setPlaceholderText("chain name")
        self.topic = QComboBox()
        self.topic.setEditable(True)
        self.topics = []
        self.path = QLabel()
        self.path.setWordWrap(True)
        self.first = QCheckBox("first (planning-like nodes that drop the stamp)")
        add_topic = QPushButton("Add topic")
        clear = QPushButton("Clear")
        add_chain = QPushButton("Add chain")
        remove = QPushButton("Remove chain")
        add_topic.clicked.connect(self._add_topic)
        clear.clicked.connect(self._clear)
        add_chain.clicked.connect(self._add_chain)
        remove.clicked.connect(self._remove)
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.list)
        layout.addWidget(remove)
        layout.addWidget(self.name)
        row = QHBoxLayout()
        row.addWidget(self.topic, 1)
        row.addWidget(add_topic)
        layout.addLayout(row)
        layout.addWidget(self.path)
        layout.addWidget(self.first)
        row = QHBoxLayout()
        row.addWidget(clear)
        row.addWidget(add_chain)
        layout.addLayout(row)
        self.status = QLabel()
        layout.addWidget(self.status)

    def specs(self):
        return [self.list.item(i).text() for i in range(self.list.count())]

    def set_specs(self, specs):
        self.list.clear()
        self.list.addItems(specs)

    def set_topics(self, topics):
        current = self.topic.currentText()
        self.topic.clear()
        self.topic.addItems(sorted(topics))
        self.topic.setEditText(current)

    def _add_topic(self):
        topic = self.topic.currentText().strip()
        if topic:
            self.topics.append(topic)
            self.path.setText(" -> ".join(self.topics))

    def _clear(self):
        self.topics = []
        self.path.setText("")

    def _add_chain(self):
        chain = {
            "name": self.name.text().strip(),
            "topics": self.topics,
            "mode": "first" if self.first.isChecked() else "lineage",
        }
        try:
            spec = orma_client.format_chain(chain)
            orma_client.parse_chain(spec)
        except OrmaError as e:
            self.status.setText(str(e))
            return
        self.status.setText("")
        self.list.addItem(spec)
        self.name.clear()
        self._clear()
        self.on_edit()

    def _remove(self):
        for item in self.list.selectedItems():
            self.list.takeItem(self.list.row(item))
            self.on_edit()


class SelectionView(QWidget):
    def __init__(self, conn, parent=None):
        super().__init__(parent)
        self.conn = conn
        self.monitor = None
        self.processes = {}
        self.seen = {"node": set(), "topic": set()}
        self.edited = False
        self.all = QCheckBox("All processes")
        self.all.setToolTip(ALL_HELP)
        self.table = make_table(HEADS)
        self.table.horizontalHeaderItem(4).setToolTip(METHOD_HELP)
        self.window_s = QDoubleSpinBox()
        self.window_s.setRange(0.1, 60.0)
        self.window_s.setSingleStep(0.5)
        self.window_s.setSuffix(" s")
        self.extras = {name: QCheckBox(name) for name in EXTRAS}
        self.names = {name: NameList(self._edit) for name in NAMES}
        self.chains = ChainEditor(self._edit)
        self.apply_button = QPushButton("Apply")
        self.revert_button = QPushButton("Revert")
        self.apply_button.clicked.connect(self.apply)
        self.revert_button.clicked.connect(self.revert)
        self.all.toggled.connect(self._edit)
        self.all.toggled.connect(lambda on: self.table.setEnabled(not on))
        self.table.itemChanged.connect(self._edit)
        self.window_s.valueChanged.connect(self._edit)
        for name, box in self.extras.items():
            box.setToolTip(EXTRAS[name])
            box.toggled.connect(self._edit)
        options = QWidget()
        form = QFormLayout(options)
        form.addRow("Window", self.window_s)
        grid = QGridLayout()
        for i, box in enumerate(self.extras.values()):
            grid.addWidget(box, i // 2, i % 2)
        form.addRow("Extra", grid)
        self.side = QTabWidget()
        self.side.addTab(self.names["node"], "Nodes")
        self.side.addTab(self.names["topic"], "Topics")
        self.side.addTab(self.names["exclude"], "Exclude")
        self.side.addTab(self.chains, "Chains")
        side = QWidget()
        side.setMaximumWidth(440)
        column = QVBoxLayout(side)
        column.setContentsMargins(0, 0, 0, 0)
        column.addWidget(self.side, 1)
        column.addWidget(options)
        targets = QVBoxLayout()
        targets.addWidget(self.all)
        targets.addWidget(self.table)
        top = QHBoxLayout()
        top.addLayout(targets, 1)
        top.addWidget(side)
        buttons = QHBoxLayout()
        self.status = QLabel()
        buttons.addWidget(self.status, 1)
        buttons.addWidget(self.revert_button)
        buttons.addWidget(self.apply_button)
        layout = QVBoxLayout(self)
        layout.addLayout(top)
        layout.addLayout(buttons)
        self._loading = False
        self._set_edited(False)

    def _edit(self, *_):
        if not self._loading:
            self._set_edited(True)

    def _set_edited(self, edited):
        self.edited = edited
        self.status.setText("edited, not applied" if edited else "")
        self.revert_button.setEnabled(edited)

    def show_state(self, state):
        self.monitor = state["monitor"]
        if not self.edited:
            self.revert()

    def show_window(self, w):
        """Process rows and the names to pick follow the windows; an edit in progress stays."""
        known = {p["pid"]: p for p in w["processes"]}
        nodes = {n["fqn"] for n in w["nodes"]}
        topics = {t["name"] for t in w["topics"]}
        changed = set(known) != set(self.processes)
        changed |= not nodes <= self.seen["node"] or not topics <= self.seen["topic"]
        self.processes = known
        self.seen["node"] |= nodes
        self.seen["topic"] |= topics
        if changed:
            if self.edited:
                self._refresh_names(keep_checks=True)
            elif self.monitor is not None:
                self.revert()

    def _refresh_names(self, keep_checks):
        self._loading = True
        sel = self.monitor["selection"]
        for name, names in self.names.items():
            checked = names.checked() if keep_checks else from_regex(sel.get(name, ""))
            pool = self.seen["topic" if name == "topic" else "node"]
            names.set_names(pool, checked)
        self.chains.set_topics(self.seen["topic"])
        self._loading = False

    def revert(self):
        m = self.monitor
        self._loading = True
        selected = set(m["selection"]["pids"])
        pids = sorted(set(self.processes) | selected)
        self.table.setRowCount(len(pids))
        for row, pid in enumerate(pids):
            p = self.processes.get(pid)
            check = QTableWidgetItem(str(pid))
            check.setFlags(
                Qt.ItemFlag.ItemIsEnabled
                | Qt.ItemFlag.ItemIsSelectable
                | Qt.ItemFlag.ItemIsUserCheckable
            )
            check.setCheckState(
                Qt.CheckState.Checked if pid in selected else Qt.CheckState.Unchecked
            )
            check.setData(Qt.ItemDataRole.UserRole, pid)
            self.table.setItem(row, 0, check)
            cells = ["-", "-", "-"]
            if p is not None:
                cells = [p["comm"], p["ros"]["distro"] if p["ros"] else "-"]
                cells.append(", ".join(p["methods_available"]))
            for col, text in enumerate(cells, 1):
                self.table.setItem(row, col, QTableWidgetItem(text))
            method = QComboBox()
            method.addItem("auto", None)
            for name in p["methods_available"] if p is not None else ("uprobe", "preload", "lttng"):
                method.addItem(name, name)
            current = m["method_by_pid"].get(str(pid))
            method.setCurrentIndex(max(0, method.findData(current)))
            method.currentIndexChanged.connect(self._edit)
            self.table.setCellWidget(row, 4, method)
        self.all.setChecked(m["selection"]["all"])
        self.window_s.setValue(m["window_s"])
        for name, box in self.extras.items():
            box.setChecked(m[name])
        self.chains.set_specs([orma_client.format_chain(c) for c in m.get("chains", [])])
        self._loading = False
        self._refresh_names(keep_checks=False)
        self._set_edited(False)

    def apply(self):
        chains = [orma_client.parse_chain(spec) for spec in self.chains.specs()]
        pids, method_by_pid = [], {}
        names = {k: to_regex(n.checked()) for k, n in self.names.items() if n.checked()}
        # The names replace the table: the pids they matched come back checked in the state.
        if not self.all.isChecked() and not names:
            for row in range(self.table.rowCount()):
                item = self.table.item(row, 0)
                if item.checkState() == Qt.CheckState.Checked:
                    pid = item.data(Qt.ItemDataRole.UserRole)
                    pids.append(pid)
                    method = self.table.cellWidget(row, 4).currentData()
                    if method is not None:
                        method_by_pid[str(pid)] = method
        self.conn.send(
            "select",
            all=self.all.isChecked() and not names,
            pids=pids,
            method_by_pid=method_by_pid,
            **names,
        )
        changes = {}
        if self.window_s.value() != self.monitor["window_s"]:
            changes["window_s"] = self.window_s.value()
        for name, box in self.extras.items():
            if box.isChecked() != self.monitor[name]:
                changes[name] = box.isChecked()
        if chains != self.monitor.get("chains", []):
            changes["chains"] = chains
        if changes:
            self.conn.send("configure", **changes)
        self._set_edited(False)
