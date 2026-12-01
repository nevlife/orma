"""Collection method and target selection (the `select` and `configure` requests). The
selection lives in orma-collectd and is shared by every client, so this view shows the
state's selection until the user edits it, and Apply sends it."""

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
    QPushButton,
    QScrollArea,
    QSplitter,
    QTableWidgetItem,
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
    "futex": "futex waits per thread (ormad): Threads tab",
}
NAMES = ("node", "topic", "exclude")
ALL_HELP = (
    "Checked: every process is listed, but no uprobe is attached, so values come only from "
    "processes started with preload or lttng. To see the others, uncheck it and tick them."
)
METHOD_HELP = (
    "uprobe attaches to a running process. preload and lttng are offered only for a process "
    "started with them (orma run), as their library loads at process start."
)
HELP = {
    "node": "Processes with a node whose full name matches, e.g. /planning/.*|/fast_lio. "
    "Replaces the table. Only nodes orma saw start match: open this UI before the nodes.",
    "topic": "Publishers and subscribers of the matching topics, e.g. /cmd_vel.*. "
    "With a node regex, a process matching either is taken.",
    "exclude": "Leaves out processes whose nodes all match, e.g. /rqt_.*|/transform_listener_.*",
    "window": "Span of one window: every value in the other tabs covers this length.",
    "chains": "Topic sequences timed stage by stage (Chains tab), e.g. "
    "plan=/velodyne_points,/cmd_vel_planned:first. Without :first a message is followed by its "
    "stamp; with it, each first-topic message waits for the next publish of every topic.",
}


def help_label(text):
    label = QLabel(text)
    label.setWordWrap(True)
    label.setEnabled(False)
    return label


class SelectionView(QWidget):
    def __init__(self, conn, parent=None):
        super().__init__(parent)
        self.conn = conn
        self.monitor = None
        self.processes = {}
        self.edited = False
        self.all = QCheckBox("All processes")
        self.table = make_table(HEADS)
        self.window_s = QDoubleSpinBox()
        self.window_s.setRange(0.1, 60.0)
        self.window_s.setSingleStep(0.5)
        self.window_s.setSuffix(" s")
        self.all.setToolTip(ALL_HELP)
        self.table.horizontalHeaderItem(4).setToolTip(METHOD_HELP)
        self.extras = {name: QCheckBox(name) for name in EXTRAS}
        self.names = {name: QLineEdit() for name in NAMES}
        self.chains = QLineEdit()
        self.chains.setPlaceholderText("NAME=TOPIC,TOPIC,...[:first], space-separated")
        self.apply_button = QPushButton("Apply")
        self.revert_button = QPushButton("Revert")
        self.apply_button.clicked.connect(self.apply)
        self.revert_button.clicked.connect(self.revert)
        self.all.toggled.connect(self._edit)
        self.all.toggled.connect(lambda on: self.table.setEnabled(not on))
        self.table.itemChanged.connect(self._edit)
        self.window_s.valueChanged.connect(self._edit)
        for box in self.extras.values():
            box.toggled.connect(self._edit)
        for edit in [*self.names.values(), self.chains]:
            edit.textEdited.connect(self._edit)
        options = QFormLayout()
        fields = [
            ("Node regex", self.names["node"], "node"),
            ("Topic regex", self.names["topic"], "topic"),
            ("Exclude regex", self.names["exclude"], "exclude"),
            ("Window", self.window_s, "window"),
            ("Chains", self.chains, "chains"),
        ]
        for label, field, key in fields:
            options.addRow(label, field)
            options.addRow("", help_label(HELP[key]))
        extras = QGridLayout()
        for row, (name, box) in enumerate(self.extras.items()):
            extras.addWidget(box, row, 0)
            note = help_label(EXTRAS[name])
            note.setWordWrap(False)
            extras.addWidget(note, row, 1)
        options.addRow("Extra collection", extras)
        buttons = QHBoxLayout()
        self.status = QLabel()
        buttons.addWidget(self.status, 1)
        buttons.addWidget(self.revert_button)
        buttons.addWidget(self.apply_button)
        left = QWidget()
        targets = QVBoxLayout(left)
        targets.addWidget(self.all)
        targets.addWidget(help_label(ALL_HELP))
        targets.addWidget(self.table)
        form = QWidget()
        form.setLayout(options)
        scroll = QScrollArea()
        scroll.setWidgetResizable(True)
        scroll.setWidget(form)
        right = QWidget()
        settings = QVBoxLayout(right)
        settings.addWidget(scroll)
        settings.addLayout(buttons)
        split = QSplitter(Qt.Horizontal)
        split.addWidget(left)
        split.addWidget(right)
        split.setStretchFactor(0, 3)
        split.setStretchFactor(1, 2)
        layout = QVBoxLayout(self)
        layout.addWidget(split)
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

    def show_processes(self, processes):
        """Rows follow the window's processes plus selected pids that are not in it."""
        known = {p["pid"]: p for p in processes}
        if set(known) != set(self.processes):
            self.processes = known
            if not self.edited:
                self.revert()

    def revert(self):
        m = self.monitor
        self._loading = True
        selected = set(m["selection"]["pids"])
        pids = sorted(set(self.processes) | selected)
        self.table.setRowCount(len(pids))
        for row, pid in enumerate(pids):
            p = self.processes.get(pid)
            check = QTableWidgetItem(str(pid))
            check.setFlags(Qt.ItemIsEnabled | Qt.ItemIsSelectable | Qt.ItemIsUserCheckable)
            check.setCheckState(Qt.Checked if pid in selected else Qt.Unchecked)
            check.setData(Qt.UserRole, pid)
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
        for name, edit in self.names.items():
            edit.setText(m["selection"].get(name, ""))
        self.window_s.setValue(m["window_s"])
        for name, box in self.extras.items():
            box.setChecked(m[name])
        self.chains.setText(" ".join(orma_client.format_chain(c) for c in m.get("chains", [])))
        self._loading = False
        self._set_edited(False)

    def apply(self):
        try:
            chains = [orma_client.parse_chain(spec) for spec in self.chains.text().split()]
        except OrmaError as e:
            self.status.setText(str(e))
            return
        pids, method_by_pid = [], {}
        names = {k: e.text() for k, e in self.names.items() if e.text()}
        # The names replace the table: the pids they matched come back checked in the state.
        if not self.all.isChecked() and not names:
            for row in range(self.table.rowCount()):
                item = self.table.item(row, 0)
                if item.checkState() == Qt.Checked:
                    pid = item.data(Qt.UserRole)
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
