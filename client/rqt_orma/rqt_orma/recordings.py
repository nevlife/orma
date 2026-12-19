"""Recordings: the list, the start form and stop."""

import orma_client
from orma_cli.cli import clock
from orma_client import OrmaError
from python_qt_binding.QtCore import Qt
from python_qt_binding.QtWidgets import (
    QCheckBox,
    QLabel,
    QComboBox,
    QDialog,
    QDialogButtonBox,
    QFileDialog,
    QFormLayout,
    QGridLayout,
    QHBoxLayout,
    QLineEdit,
    QListWidget,
    QListWidgetItem,
    QMessageBox,
    QPushButton,
    QSpinBox,
    QVBoxLayout,
    QWidget,
)

from .common import make_table, selected_key, set_rows, size

LIST_HEADS = ["id", "state", "kind", "methods", "targets", "elapsed", "size", "time left"]
LIST_HEADS += ["size left", "events", "lost", "owner", "end", "dir"]
ENDED_OK = ("user_stop", "max_duration", "max_size")
DURATIONS = (("s", 1), ("min", 60), ("h", 3600), ("d", 86400))
SIZES = (("KiB", 1 << 10), ("MiB", 1 << 20), ("GiB", 1 << 30))
# (field, label, unit shown first, units, orma-collectd's default). 0 shows "default" and sends
# nothing, as `orma record` without the option.
LIMITS = (
    ("max_duration_s", "Max duration (--max-duration)", "min", DURATIONS,
     "events 30 min, windows 24 h"),
    ("max_bytes", "Max size (--max-size)", "GiB", SIZES, "events 8 GiB, windows 1 GiB"),
    ("split_bytes", "Split size (--split-size)", "GiB", SIZES, "1 GiB"),
    ("split_duration_s", "Split duration (--split-duration)", "min", DURATIONS, "not split"),
    ("cache_bytes", "Write buffer (--cache)", "MiB", SIZES, "16 MiB"),
)  # fmt: skip


class UnitEdit(QWidget):
    """A number and its unit. With `none`, 0 shows `none` and means the option is not sent."""

    def __init__(self, value, unit, units, none, parent=None):
        super().__init__(parent)
        self.number = QSpinBox()
        self.number.setRange(0 if none else 1, 1_000_000)
        if none:
            self.number.setSpecialValueText(none)
        self.unit = QComboBox()
        for name, scale in units:
            self.unit.addItem(name, scale)
        row = QHBoxLayout(self)
        row.setContentsMargins(0, 0, 0, 0)
        row.addWidget(self.number, 1)
        row.addWidget(self.unit)
        self.number.setValue(value)
        self.unit.setCurrentIndex(self.unit.findText(unit))

    def value(self):
        """Seconds or bytes; None for "none"."""
        return self.number.value() * self.unit.currentData() or None

    def set_value(self, amount):
        """`amount` in the largest unit that holds it whole."""
        for i in reversed(range(self.unit.count())):
            if amount % self.unit.itemData(i) == 0:
                self.unit.setCurrentIndex(i)
                self.number.setValue(amount // self.unit.itemData(i))
                return


def duration(seconds):
    seconds = int(seconds)
    return f"{seconds // 3600}:{seconds // 60 % 60:02}:{seconds % 60:02}"


def targets_text(t):
    parts = ["all"] if t["all"] else [f"pids {' '.join(str(p) for p in t['pids'])}"]
    parts += [f"{k} {t[k]}" for k in ("node", "topic", "exclude") if t.get(k)]
    return ", ".join(parts)


def state_status(r):
    if r["state"] == "recording":
        return "run"
    if r["state"] == "truncated" or r.get("end_reason") == "error":
        return "error"
    return "ok" if r.get("end_reason") in ENDED_OK else "warn"


def choice(values):
    """The first value is the default and shows as chosen."""
    box = QComboBox()
    for value in values:
        box.addItem(value, value)
    return box


class RecordForm(QWidget):
    """The options of `orma record`, one widget each. An option left alone is not sent, so
    orma-collectd chooses it as for `orma record` without it. Without `pick_targets` it records
    all processes, as on several hosts at once."""

    def __init__(self, processes, remote, pick_targets=True, parent=None):
        super().__init__(parent)
        form = QFormLayout(self)
        self.method = choice(("auto", "uprobe", "preload", "lttng"))
        form.addRow("Method (--method)", self.method)
        self.all = QCheckBox("All processes (--all)")
        self.all.setChecked(True)
        self.filter = QLineEdit()
        self.filter.setPlaceholderText("filter processes")
        self.filter.textChanged.connect(self._filter)
        self.pids = QListWidget()
        for p in processes:
            item = QListWidgetItem(f"{p['pid']} {p['comm']}")
            item.setData(Qt.ItemDataRole.UserRole, p["pid"])
            item.setFlags(item.flags() | Qt.ItemFlag.ItemIsUserCheckable)
            item.setCheckState(Qt.CheckState.Unchecked)
            self.pids.addItem(item)
        self.all.toggled.connect(lambda on: self.pids.setEnabled(not on))
        self.node = QLineEdit()
        self.topic = QLineEdit()
        self.exclude = QLineEdit()
        if pick_targets:
            form.addRow("Targets", self.all)
            form.addRow("", self.filter)
            form.addRow("Processes (--pid)", self.pids)
            form.addRow("Node regex (--node)", self.node)
            form.addRow("Topic regex (--topic)", self.topic)
            form.addRow("Exclude regex (--exclude)", self.exclude)
        self.kind = choice(("events", "windows"))
        form.addRow("Kind (--kind)", self.kind)
        # On another host the directory is that host's: no file dialog, and the default there.
        self.dir = QLineEdit()
        self.dir.setPlaceholderText("absolute path on the host; empty: ~/.local/share/orma/records")
        row = QHBoxLayout()
        row.addWidget(self.dir)
        if not remote:
            browse = QPushButton("Browse...")
            browse.clicked.connect(self._browse)
            row.addWidget(browse)
        form.addRow("Directory (-o)", row)
        self.name = QLineEdit()
        self.name.setPlaceholderText("empty: orma-<start time, UTC>")
        form.addRow("Name (--name)", self.name)
        self.limits = {}
        for field, label, unit, units, default in LIMITS:
            self.limits[field] = UnitEdit(0, unit, units, none=f"default ({default})")
            form.addRow(label, self.limits[field])
        self.compression = choice(("none", "zstd"))
        form.addRow("Compression (--compression)", self.compression)
        # The opt-in collections. Partly checked is orma-collectd's choice and sends nothing.
        self.switches = {}
        extras = QGridLayout()
        for i, name in enumerate(orma_client.RECORD_SWITCHES):
            box = QCheckBox(name)
            box.setTristate(True)
            box.setCheckState(Qt.CheckState.PartiallyChecked)
            box.setToolTip("partly checked: " + ("on with ormad" if name == "sched" else "off"))
            self.switches[name] = box
            extras.addWidget(box, i // 3, i % 3)
        self.full = QPushButton("All (--full)")
        self.full.clicked.connect(lambda: [b.setChecked(True) for b in self.switches.values()])
        n = len(self.switches)
        extras.addWidget(self.full, n // 3, n % 3)
        form.addRow("Extra collection", extras)
        self.chains = QLineEdit()
        self.chains.setPlaceholderText("NAME=TOPIC,TOPIC,...[:first], space-separated")
        form.addRow("Chains (--chain)", self.chains)
        self.latest_nodes = QLineEdit()
        self.latest_nodes.setPlaceholderText("REGEX, space-separated")
        form.addRow("Latest-input nodes (--latest-node)", self.latest_nodes)

    def _filter(self, text):
        for i in range(self.pids.count()):
            item = self.pids.item(i)
            item.setHidden(text not in item.text())

    def _browse(self):
        path = QFileDialog.getExistingDirectory(self, "Recording directory")
        if path:
            self.dir.setText(path)

    def checked_pids(self):
        items = (self.pids.item(i) for i in range(self.pids.count()))
        return [
            i.data(Qt.ItemDataRole.UserRole)
            for i in items
            if i.checkState() == Qt.CheckState.Checked
        ]

    def fields(self):
        """The record_start fields, built the way `orma record` builds them."""
        pids = [] if self.all.isChecked() else self.checked_pids()
        regex = {k: getattr(self, k).text() or None for k in ("node", "topic", "exclude")}
        targets = None
        if self.all.isChecked() or pids or any(regex.values()):
            targets = orma_client.targets(self.all.isChecked(), pids, **regex)
        options = {field: edit.value() for field, edit in self.limits.items()}
        options.update(
            kind=self.kind.currentData(),
            dir=self.dir.text() or None,
            name=self.name.text() or None,
            compression=self.compression.currentData(),
            chains=[orma_client.parse_chain(c) for c in self.chains.text().split()] or None,
            latest_nodes=self.latest_nodes.text().split() or None,
        )
        options.update(
            (k, box.checkState() == Qt.CheckState.Checked)
            for k, box in self.switches.items()
            if box.checkState() != Qt.CheckState.PartiallyChecked
        )
        return orma_client.record_start(self.method.currentData(), targets, **options)


class RecordDialog(QDialog):
    def __init__(self, processes, remote, pick_targets=True, parent=None):
        super().__init__(parent)
        self.setWindowTitle("New recording")
        self.form = RecordForm(processes, remote, pick_targets)
        buttons = QDialogButtonBox(
            QDialogButtonBox.StandardButton.Ok | QDialogButtonBox.StandardButton.Cancel
        )
        buttons.button(QDialogButtonBox.StandardButton.Ok).setText("Start recording")
        buttons.accepted.connect(self.accept)
        buttons.rejected.connect(self.reject)
        layout = QVBoxLayout(self)
        layout.addWidget(self.form)
        layout.addWidget(buttons)
        self.fields = None

    def accept(self):
        try:
            self.fields = self.form.fields()
        except OrmaError as e:
            QMessageBox.warning(self, "New recording", str(e))
            return
        super().accept()


class RecordingsView(QWidget):
    def __init__(self, conn, parent=None):
        super().__init__(parent)
        self.conn = conn
        self.recordings = {}
        self.processes = []
        self.dialog = None
        self.remote = False
        self.table = make_table(LIST_HEADS)
        self.table.itemSelectionChanged.connect(self._selection)
        self.start_button = QPushButton("New recording...")
        self.stop_button = QPushButton("Stop")
        self.show_button = QPushButton("Show")
        self.show_button.setToolTip(
            "What `orma record show` prints: entities, warnings, event lines"
        )
        self.start_button.clicked.connect(self.open_form)
        self.stop_button.clicked.connect(self.stop_selected)
        self.show_button.clicked.connect(self.show_selected)
        self.shown = None
        buttons = QHBoxLayout()
        for b in (self.start_button, self.stop_button, self.show_button):
            buttons.addWidget(b)
        buttons.addStretch()
        layout = QVBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addLayout(buttons)
        layout.addWidget(self.table)
        self.set_connected(False)

    def set_connected(self, connected):
        self.start_button.setEnabled(connected)
        self._selection()

    def show_state(self, state):
        """`state.recordings` holds the recordings in progress and the recent ended ones,
        and arrives each window while one is in progress."""
        self.recordings = {r["id"]: r for r in state["recordings"]}
        self.refresh()

    def refresh(self):
        rows = []
        for r in self.recordings.values():
            elapsed, limits = r["elapsed_s"], r["limits"]
            recording = r["state"] == "recording"
            rows.append(
                (
                    r["id"],
                    [
                        r["id"],
                        (r["state"], state_status(r)),
                        r["kind"],
                        ",".join(r["methods"]) or "-",
                    ]
                    + [targets_text(r["targets"]), duration(elapsed), size(r["bytes"])]
                    + [duration(max(0, limits["max_duration_s"] - elapsed)) if recording else "-"]
                    + [size(max(0, limits["max_bytes"] - r["bytes"])) if recording else "-"]
                    + [r["totals"]["events"], r["totals"]["lost"]]
                    + [f"{r['owner']['client']}:{r['owner']['pid']}@{r['owner']['host']}"]
                    + [r.get("end_reason") or "-", r["dir"]],
                )
            )
        selected = selected_key(self.table)
        set_rows(self.table, rows)
        for row, (key, _) in enumerate(rows):
            if key == selected:
                self.table.selectRow(row)
        self._selection()

    def _selection(self):
        key = selected_key(self.table)
        connected = self.conn.client is not None
        r = self.recordings.get(key)
        self.stop_button.setEnabled(connected and r is not None and r["state"] == "recording")
        self.show_button.setEnabled(connected and r is not None)

    def open_form(self):
        self.dialog = RecordDialog(self.processes, self.remote, parent=self)
        self.dialog.accepted.connect(lambda: self.start(self.dialog.fields))
        self.dialog.open()

    def start(self, fields):
        self.conn.send("record_start", **fields)

    def stop_selected(self):
        self.conn.send("record_stop", record_id=selected_key(self.table))

    def show_selected(self):
        record_id = selected_key(self.table)
        self.conn.send(
            "record_show", on_reply=lambda m: self._show(record_id, m["table"]), record_id=record_id
        )

    def _show(self, record_id, table):
        self.shown = ShowDialog(record_id, table, self)
        self.shown.show()


class ShowDialog(QDialog):
    """A recording's entities, warnings and the event lines kept in it (design 20.17.3)."""

    def __init__(self, record_id, t, parent=None):
        super().__init__(parent)
        self.setWindowTitle(record_id)
        s = t["totals"]
        detail = f" ({t['end_detail']})" if t["end_detail"] else ""
        text = (
            f"{s['events']} events, {s['lost']} lost, {s['duration_s']:.1f} s, {size(s['bytes'])};"
            f" end: {t['end_reason'] or '-'}{detail}"
        )
        self.entities = make_table(["entity", "events", "lost", "Hz"])
        set_rows(self.entities, [(e["id"], [e["id"], e["events"], e["lost"],
                 "-" if e["hz"] is None else f"{e['hz']:.1f}"]) for e in t["entities"]])  # fmt: skip
        self.warnings = make_table(["kind", "text", "entities"], stretch=(1,))
        set_rows(self.warnings, [(str(i), [w["kind"], w["text"], ", ".join(w["ids"])])
                                 for i, w in enumerate(t["warnings"])])  # fmt: skip
        self.lines = make_table(["time", "level", "kind", "text"], stretch=(3,))
        set_rows(self.lines, [(str(i), [clock(m["t_real_ns"]), (m["level"], m["level"]),
                                        m["kind"], m["text"]])
                              for i, m in enumerate(t.get("event_lines", []))])  # fmt: skip
        layout = QVBoxLayout(self)
        layout.addWidget(QLabel(text))
        for title, table in (("Entities", self.entities), ("Warnings", self.warnings),
                             ("Event lines", self.lines)):  # fmt: skip
            layout.addWidget(QLabel(title))
            layout.addWidget(table)
        self.resize(900, 640)
        self.setAttribute(Qt.WidgetAttribute.WA_DeleteOnClose)
