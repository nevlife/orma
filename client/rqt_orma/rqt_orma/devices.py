"""orma-app's window: a list of hosts running orma-relay, one tab per opened host, and one
recording started or stopped on several hosts at once."""

import posixpath

import orma_client
from orma_cli.cli import num
from python_qt_binding.QtCore import Qt, QTimer, Signal
from python_qt_binding.QtGui import QIcon
from python_qt_binding.QtWidgets import (
    QHBoxLayout,
    QHeaderView,
    QInputDialog,
    QMessageBox,
    QPushButton,
    QTabBar,
    QTableWidgetItem,
    QTabWidget,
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
HEADS = ["", "name", "address", "connection", "recording", "CPU %", "last action"]
CPU_TIP = "Sum of the monitored processes' CPU, from the host's open tab"


def normal_address(address):
    """`host:port`, the form mDNS gives, so that a host typed in and found is one row."""
    host, port = orma_client.parse_address(address.strip())
    return f"[{host}]:{port}" if ":" in host else f"{host}:{port}"


def record_name(recording):
    """A recording's directory is `dir/name` on its host, a Linux path."""
    return posixpath.basename(recording["dir"])


def running(state):
    if state is None:
        return []
    return [r for r in state["recordings"] if r["state"] == "recording"]


class Device:
    def __init__(self, name, address, conn):
        self.name = name
        self.address = address
        self.conn = conn
        self.found = False  # announced by mDNS
        self.added = False  # added by address, kept in the settings
        self.checked = False
        self.closed = False
        self.state = None
        self.link = ("connecting", "info")
        self.result = ("", None)


class DeviceList(QWidget):
    """Each host has a connection of its own that takes `state` only: a `window` subscriber makes
    orma-collectd arm its sources, which costs the observed processes (design 23.4)."""

    open_requested = Signal(list)  # [(name, address)]

    def __init__(self, settings, parent=None):
        super().__init__(parent)
        self.settings = settings
        self.devices = {}  # address -> Device
        self.views = {}  # address -> the OrmaWidget of its open tab, for the CPU column
        self.last_name = None
        self.dialog = None
        self.table = make_table(HEADS, stretch=())
        for col in (4, 6):
            self.table.horizontalHeader().setSectionResizeMode(col, QHeaderView.Stretch)
        self.table.horizontalHeaderItem(5).setToolTip(CPU_TIP)
        self.table.itemChanged.connect(self._check)
        self.table.cellDoubleClicked.connect(
            lambda row, _: self.open_requested.emit([self._pair(self._row_device(row))])
        )
        buttons = QHBoxLayout()
        for text, slot in (
            ("Add address...", self.ask_address),
            ("Remove", self.remove_checked),
            ("Open", self.open_checked),
            ("Start recording...", self.ask_start),
            ("Stop recording", self.ask_stop),
        ):
            button = QPushButton(text)
            button.clicked.connect(slot)
            buttons.addWidget(button)
        buttons.addStretch()
        layout = QVBoxLayout(self)
        layout.addLayout(buttons)
        layout.addWidget(self.table)

        self.hosts = Hosts(self)
        self.hosts.changed.connect(self._found)
        for address in str(settings.value("addresses", "") or "").split():
            self._device(address, address).added = True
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
        device.conn.send("subscribe", streams=["state"])
        self.refresh()

    def _message(self, device, m):
        if m["type"] == "state":
            device.state = m
            self.refresh()

    def _lost(self, device, reason):
        device.conn.drop()
        device.state = None
        device.link = (f"disconnected ({reason})", "error")
        QTimer.singleShot(
            RETRY_MS, lambda: device.closed or device.conn.open(False, device.address)
        )
        self.refresh()

    def _drop(self, device):
        device.closed = True
        device.conn.close()
        del self.devices[device.address]

    def _found(self, found):
        names = {address: name for name, address in found}
        for address, name in names.items():
            device = self._device(name, address)
            device.name, device.found = name, True
        for device in list(self.devices.values()):
            if device.found and device.address not in names:
                device.found = False
                if not device.added:
                    self._drop(device)
        self.refresh()

    def _save(self):
        added = sorted(d.address for d in self.devices.values() if d.added)
        self.settings.setValue("addresses", " ".join(added))

    def add(self, address):
        """Adds and keeps `address:port` of an orma-relay; returns its address, or None if
        `address` does not parse."""
        try:
            address = normal_address(address)
        except ValueError:
            return None
        self._device(address, address).added = True
        self._save()
        self.refresh()
        return address

    def ask_address(self):
        text, ok = QInputDialog.getText(self, "Add host", "orma-relay address[:port]")
        if ok and text.strip() and self.add(text) is None:
            QMessageBox.warning(self, "Add host", f"Not an address: {text}")

    def remove_checked(self):
        """Forgets the checked hosts' addresses; a host mDNS still finds stays."""
        for device in self.checked():
            device.added = False
            if not device.found:
                self._drop(device)
        self._save()
        self.refresh()

    # The table

    def ordered(self):
        return sorted(self.devices.values(), key=lambda d: (d.name, d.address))

    def checked(self):
        return [d for d in self.ordered() if d.checked]

    def _row_device(self, row):
        return self.devices[self.table.item(row, 0).data(KEY)]

    @staticmethod
    def _pair(device):
        return device.name, device.address

    def _check(self, item):
        if item.column() == 0:
            self.devices[item.data(KEY)].checked = item.checkState() == Qt.Checked

    def _cpu(self, device):
        view = self.views.get(device.address)
        if view is None or view.address != device.address or view.window_msg is None:
            return "-"
        return num(sum(p["cpu_pct"] or 0 for p in view.window_msg["processes"]))

    def refresh(self):
        devices = self.ordered()
        table = self.table
        table.blockSignals(True)
        if [table.item(r, 0).data(KEY) for r in range(table.rowCount())] != [
            d.address for d in devices
        ]:
            table.setRowCount(len(devices))
            for row, device in enumerate(devices):
                for col in range(len(HEADS)):
                    item = QTableWidgetItem()
                    item.setData(KEY, device.address)
                    table.setItem(row, col, item)
                box = table.item(row, 0)
                box.setFlags(box.flags() | Qt.ItemIsUserCheckable)
        for row, device in enumerate(devices):
            table.item(row, 0).setCheckState(Qt.Checked if device.checked else Qt.Unchecked)
            recording = ", ".join(
                f"{record_name(r)} {duration(r['elapsed_s'])}" for r in running(device.state)
            )
            if device.state is None:
                recording = ("-", None)
            else:
                recording = (recording, "run") if recording else ("none", None)
            cells = [device.name, device.address, device.link, recording, self._cpu(device)]
            for col, cell in enumerate(cells + [device.result], start=1):
                text, status = cell if isinstance(cell, tuple) else (cell, None)
                item = table.item(row, col)
                item.setText(text)
                item.setIcon(icon(status) if status else QIcon())
        table.blockSignals(False)
        for col in (0, 1, 2, 3, 5):
            table.resizeColumnToContents(col)

    def open_checked(self):
        self.open_requested.emit([self._pair(d) for d in self.checked()])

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
        # The pids differ between hosts, so the form offers none to pick.
        self.dialog = RecordDialog([], remote=True, parent=self)
        self.dialog.setWindowTitle(f"New recording on {len(self.checked())} hosts")
        self.dialog.accepted.connect(lambda: self.start(self.dialog.fields))
        self.dialog.open()

    def start(self, fields):
        """Sends the same record_start to every checked host. The name is what stop finds the
        recording by on each host, so one is required."""
        if not fields.get("name"):
            QMessageBox.warning(self, "Start recording", "Give the recording a name.")
            return
        self.last_name = fields["name"]
        for device in self.checked():
            self._result(device, "record_start: sent", "info")
            self._send(
                device,
                "record_start",
                lambda m, d=device: self._result(d, f"started {m['record_id']}", "ok"),
                **fields,
            )

    def ask_stop(self):
        names = sorted({record_name(r) for d in self.checked() for r in running(d.state)})
        if not names:
            QMessageBox.information(
                self, "Stop recording", "No recording in progress on the checked hosts."
            )
            return
        if len(names) == 1:
            self.stop(names[0])
            return
        current = names.index(self.last_name) if self.last_name in names else 0
        name, ok = QInputDialog.getItem(self, "Stop recording", "Recording", names, current, False)
        if ok:
            self.stop(name)

    def stop(self, name):
        """Sends record_stop for the recording called `name` on every checked host."""
        for device in self.checked():
            ids = [r["id"] for r in running(device.state) if record_name(r) == name]
            if not ids:
                self._result(device, f"record_stop: no recording {name}", "warn")
            for record_id in ids:
                self._result(device, "record_stop: sent", "info")
                self._send(
                    device,
                    "record_stop",
                    lambda _, d=device: self._result(d, f"stopped {name}", "ok"),
                    record_id=record_id,
                )

    def shutdown(self):
        self.tick.stop()
        self.hosts.close()
        for device in list(self.devices.values()):
            self._drop(device)


class Window(QTabWidget):
    """The device list as the first tab, then one tab per opened host."""

    def __init__(self, settings, local=False, parent=None):
        super().__init__(parent)
        self.setWindowTitle("orma")
        self.local = local
        self.devices = DeviceList(settings)
        self.addTab(self.devices, "Devices")
        self.setTabsClosable(True)
        for side in (QTabBar.LeftSide, QTabBar.RightSide):
            self.tabBar().setTabButton(0, side, None)
        self.tabCloseRequested.connect(self.close_tab)
        self.devices.open_requested.connect(self.open)

    def open(self, hosts):
        """A tab per host in `hosts` ([(name, address)]), or the one already open."""
        for name, address in hosts:
            view = self.devices.views.get(address)
            if view is None:
                view = OrmaWidget(address=address, local=self.local)
                self.devices.views[address] = view
                self.addTab(view, name)
            self.setCurrentWidget(view)

    def close_tab(self, index):
        view = self.widget(index)
        self.removeTab(index)
        for address, v in list(self.devices.views.items()):
            if v is view:
                del self.devices.views[address]
        view.shutdown()
        view.deleteLater()

    def shutdown(self):
        """Closing the window says bye on every connection; recordings carry on."""
        for view in self.devices.views.values():
            view.shutdown()
        self.devices.shutdown()
