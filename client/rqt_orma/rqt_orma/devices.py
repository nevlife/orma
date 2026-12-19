"""orma-app's window: on the left the hosts running orma-relay that mDNS finds, with recording on
several of them at once; on the right the full view of the host selected in the list."""

import posixpath

from orma_cli.cli import size
from python_qt_binding.QtCore import Qt, QTimer, Signal
from python_qt_binding.QtGui import QIcon
from python_qt_binding.QtWidgets import (
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QMessageBox,
    QPushButton,
    QSplitter,
    QStackedWidget,
    QTableWidgetItem,
    QVBoxLayout,
    QWidget,
)

from .common import KEY, icon, make_table
from .connection import Connection
from .hosts import Hosts
from .recordings import RecordDialog, duration
from .widget import OrmaWidget

RETRY_MS = 2000
REFRESH_MS = 1000
HEADS = ["", "name", "address", "connection", "recording", "CPU %", "memory", "last action"]
CPU_TIP = "The whole host's CPU in % of one CPU, of CPUs x 100 %"


def record_name(recording):
    """A recording's directory is `dir/name` on its host, a Linux path."""
    return posixpath.basename(recording["dir"])


def running(state):
    if state is None:
        return []
    return [r for r in state["recordings"] if r["state"] == "recording"]


def cpu_text(usage):
    if usage is None or usage["cpu_pct"] is None:
        return "-"
    return f"{usage['cpu_pct']:.0f} of {len(usage['cpus']) * 100}"


def memory_text(usage):
    m = usage and usage["memory"]
    if not m:
        return "-"
    used = m["total_bytes"] - m["available_bytes"]
    return f"{used * 100 / m['total_bytes']:.0f}% of {size(m['total_bytes'])}"


class Device:
    def __init__(self, name, address, conn):
        self.name = name
        self.address = address
        self.conn = conn
        self.checked = False
        self.closed = False
        self.state = None
        self.usage = None
        self.started = []  # ids of the recordings this app started here
        self.link = ("connecting", "info")
        self.result = ("", None)


class DeviceList(QWidget):
    """Each host has a connection of its own that takes `state` and `host` only. A `window`
    subscriber makes orma-collectd arm its sources, which costs the observed processes; `host`
    arms nothing (design 23.4)."""

    selected = Signal(str)  # the address of the host selected; an empty selection keeps it
    dropped = Signal(str)  # the address of a host mDNS no longer finds

    def __init__(self, parent=None):
        super().__init__(parent)
        self.devices = {}  # address -> Device
        self.dialog = None
        self.table = make_table(HEADS, stretch=())
        self.table.horizontalHeader().setSectionResizeMode(7, QHeaderView.ResizeMode.Stretch)
        self.table.horizontalHeaderItem(5).setToolTip(CPU_TIP)
        self.table.itemChanged.connect(self._check)
        self.table.itemSelectionChanged.connect(self._selected)
        buttons = QHBoxLayout()
        for text, slot in (("Start recording...", self.ask_start), ("Stop recording", self.stop)):
            button = QPushButton(text)
            button.clicked.connect(slot)
            buttons.addWidget(button)
        buttons.addStretch()
        layout = QVBoxLayout(self)
        layout.addLayout(buttons)
        layout.addWidget(self.table)

        self.hosts = Hosts(self)
        self.hosts.changed.connect(self._found)
        self.tick = QTimer(self)
        self.tick.setInterval(REFRESH_MS)
        self.tick.timeout.connect(self.refresh)
        self.tick.start()
        self.refresh()

    # Hosts

    def _device(self, name, address):
        device = self.devices.get(address)
        if device is None:
            device = Device(name, address, Connection(self))
            conn = device.conn
            # Signals from the reader thread are queued; one may arrive after the host is gone.
            conn.connected.connect(lambda _: device.closed or self._connected(device))
            conn.message.connect(lambda m: device.closed or self._message(device, m))
            conn.lost.connect(lambda reason: device.closed or self._lost(device, reason))
            self.devices[address] = device
            conn.open(False, address)
        return device

    def _connected(self, device):
        device.link = ("connected", "ok")
        device.conn.send("subscribe", streams=["state", "host"])
        self.refresh()

    def _message(self, device, m):
        if m["type"] == "state":
            device.state = m
            self.refresh()
        elif m["type"] == "host":
            device.usage = m["usage"]
            self.refresh()

    def _lost(self, device, reason):
        device.conn.drop()
        device.state = device.usage = None
        device.link = (f"disconnected ({reason})", "error")
        QTimer.singleShot(
            RETRY_MS, lambda: device.closed or device.conn.open(False, device.address)
        )
        self.refresh()

    def _found(self, found):
        names = {address: name for name, address in found}
        for address, name in names.items():
            self._device(name, address).name = name
        for device in list(self.devices.values()):
            if device.address not in names:
                device.closed = True
                device.conn.close()
                del self.devices[device.address]
                self.dropped.emit(device.address)
        self.refresh()

    # The table

    def ordered(self):
        return sorted(self.devices.values(), key=lambda d: (d.name, d.address))

    def checked(self):
        return [d for d in self.ordered() if d.checked]

    def _check(self, item):
        if item.column() == 0:
            self.devices[item.data(KEY)].checked = item.checkState() == Qt.CheckState.Checked

    def _selected(self):
        rows = self.table.selectionModel().selectedRows()
        if rows:
            self.selected.emit(self.table.item(rows[0].row(), 0).data(KEY))

    def refresh(self):
        devices = self.ordered()
        table = self.table
        table.blockSignals(True)
        if [table.item(r, 0).data(KEY) for r in range(table.rowCount())] != [
            d.address for d in devices
        ]:
            current = table.currentRow()
            current = table.item(current, 0).data(KEY) if current >= 0 else None
            table.setRowCount(len(devices))
            for row, device in enumerate(devices):
                for col in range(len(HEADS)):
                    item = QTableWidgetItem()
                    item.setData(KEY, device.address)
                    table.setItem(row, col, item)
                box = table.item(row, 0)
                box.setFlags(box.flags() | Qt.ItemFlag.ItemIsUserCheckable)
                if device.address == current:
                    table.selectRow(row)
        for row, device in enumerate(devices):
            table.item(row, 0).setCheckState(
                Qt.CheckState.Checked if device.checked else Qt.CheckState.Unchecked
            )
            recording = ", ".join(
                f"{record_name(r)} {duration(r['elapsed_s'])}" for r in running(device.state)
            )
            if device.state is None:
                recording = ("-", None)
            else:
                recording = (recording, "run") if recording else ("none", None)
            cells = [device.name, device.address, device.link, recording]
            cells += [cpu_text(device.usage), memory_text(device.usage), device.result]
            for col, cell in enumerate(cells, start=1):
                text, status = cell if isinstance(cell, tuple) else (cell, None)
                item = table.item(row, col)
                item.setText(text)
                item.setIcon(icon(status) if status else QIcon())
        table.blockSignals(False)
        for col in range(7):
            table.resizeColumnToContents(col)

    # Recording on several hosts

    def _result(self, device, text, status):
        device.result = (text, status)
        self.refresh()

    def _send(self, device, op, done, **fields):
        def failed(m):
            self._result(device, f"{op}: {m['code']}: {m['message']}", "error")

        if device.conn.client is None:
            self._result(device, f"{op}: not connected", "error")
            return
        device.conn.send(op, on_reply=done, on_error=failed, **fields)

    def ask_start(self):
        if not self.checked():
            QMessageBox.information(self, "Start recording", "Check the hosts to record on.")
            return
        # All processes: the pids differ between hosts.
        self.dialog = RecordDialog([], remote=True, pick_targets=False, parent=self)
        self.dialog.setWindowTitle(f"New recording on {len(self.checked())} hosts")
        self.dialog.accepted.connect(lambda: self.start(self.dialog.fields))
        self.dialog.open()

    def start(self, fields):
        """Sends the same record_start to every checked host and keeps each host's id."""

        def started(device, m):
            device.started.append(m["record_id"])
            self._result(device, f"started {m['record_id']}", "ok")

        for device in self.checked():
            self._result(device, "record_start: sent", "info")
            self._send(device, "record_start", lambda m, d=device: started(d, m), **fields)

    def stop(self):
        """Stops, on every checked host, the recordings this app started there and that still
        run. Recordings started elsewhere are left alone."""
        if not self.checked():
            QMessageBox.information(self, "Stop recording", "Check the hosts to stop on.")
            return
        for device in self.checked():
            live = {r["id"] for r in running(device.state)}
            ids = [i for i in device.started if i in live]
            device.started = ids
            if not ids:
                self._result(device, "record_stop: none started here", "info")
            for record_id in ids:
                self._result(device, "record_stop: sent", "info")
                self._send(
                    device,
                    "record_stop",
                    lambda _, d=device, i=record_id: self._stopped(d, i),
                    record_id=record_id,
                )

    def _stopped(self, device, record_id):
        if record_id in device.started:
            device.started.remove(record_id)
        self._result(device, f"stopped {record_id}", "ok")

    def shutdown(self):
        self.tick.stop()
        self.hosts.close()
        for device in self.devices.values():
            device.closed = True
            device.conn.close()
        self.devices.clear()


class Window(QSplitter):
    """The device list, and beside it the selected host's OrmaWidget. A host's widget is made
    when it is first selected and kept, so that going back does not reconnect; each one takes
    `window`, which arms the sources on that host (design 23.4)."""

    def __init__(self, parent=None):
        super().__init__(Qt.Orientation.Horizontal, parent)
        self.setWindowTitle("orma")
        self.devices = DeviceList()
        self.views = {}  # address -> OrmaWidget
        self.stack = QStackedWidget()
        self.empty = QLabel("Select a host in the list to see it here.")
        self.empty.setAlignment(Qt.AlignmentFlag.AlignCenter)
        self.stack.addWidget(self.empty)
        self.addWidget(self.devices)
        self.addWidget(self.stack)
        self.setStretchFactor(1, 1)
        # Wide enough for the list's columns, CPU and memory included.
        self.setSizes([780, 1020])
        self.devices.selected.connect(self.show_host)
        self.devices.dropped.connect(self.close_host)

    def show_host(self, address):
        view = self.views.get(address)
        if view is None:
            view = OrmaWidget(address=address, local=False, choose_host=False)
            self.views[address] = view
            self.stack.addWidget(view)
        self.stack.setCurrentWidget(view)

    def close_host(self, address):
        view = self.views.pop(address, None)
        if view is None:
            return
        if self.stack.currentWidget() is view:
            self.stack.setCurrentWidget(self.empty)
        self.stack.removeWidget(view)
        view.shutdown()
        view.deleteLater()

    def shutdown(self):
        """Closing the window says bye on every connection; recordings carry on."""
        for view in self.views.values():
            view.shutdown()
        self.devices.shutdown()
