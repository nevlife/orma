"""The rqt_orma main widget: a client of orma-collectd that shows `state`, `window`,
`event_line` and requested `detail` messages and nothing else."""

import datetime
import shutil

from orma_cli.cli import EXTRAS
from python_qt_binding.QtCore import Qt, QTimer
from python_qt_binding.QtWidgets import (
    QComboBox,
    QHBoxLayout,
    QHeaderView,
    QLabel,
    QPushButton,
    QSplitter,
    QTableWidgetItem,
    QTabWidget,
    QVBoxLayout,
    QWidget,
)

from .common import KEY, icon, make_table, ns, num, size
from .connection import Connection
from .hosts import Hosts
from .monitor import DetailDialog, MonitorView
from .recordings import RecordingsView
from .selection import SelectionView

RETRY_MS = 2000
THIS_HOST = "this computer"
MAX_EVENTS = 1000
ORMAD_STATUS = {"connected": "ok", "absent": "warn", "denied": "warn", "lost": "error"}


class StatusLabel(QWidget):
    """A Qt default status icon next to a text."""

    def __init__(self, parent=None):
        super().__init__(parent)
        self.icon = QLabel()
        self.text = QLabel()
        layout = QHBoxLayout(self)
        layout.setContentsMargins(0, 0, 0, 0)
        layout.addWidget(self.icon)
        layout.addWidget(self.text)

    def set(self, text, status):
        self.text.setText(text)
        side = self.text.fontMetrics().height()
        self.icon.setPixmap(icon(status).pixmap(side, side))


def graph_view():
    """The Graph tab needs pydot and Graphviz's `dot` program."""
    if shutil.which("dot") is None:
        return None
    try:
        from .graph import GraphView
    except ImportError:
        return None
    return GraphView()


class OrmaWidget(QWidget):
    def __init__(self, parent=None, address=None, local=True, choose_host=True):
        """`address` is another host's orma-relay; `local` offers this computer's orma-collectd
        (False where none runs, as on a laptop without ROS). Without `choose_host` the widget
        stays on `address` and shows no `host` box: orma-app picks the host in its list."""
        super().__init__(parent)
        self.setObjectName("OrmaWidget")
        self.setWindowTitle("orma")
        self.address = address
        self.local = local
        self.conn = Connection(self)
        self.closed = False
        self.state = None
        self.window_msg = None
        self.detail = None

        self.collectd = StatusLabel()
        self.ormad = StatusLabel()
        self.lttng = StatusLabel()
        self.monitor_label = QLabel()
        self.cost = StatusLabel()
        self.connect_button = QPushButton("Connect")
        self.connect_button.clicked.connect(lambda: self._open(start=True))
        self.host = QComboBox()
        self.host.setEditable(True)
        self.host.setMinimumContentsLength(28)
        self.host.lineEdit().setPlaceholderText("address:port")
        self.host.activated.connect(lambda i: self.set_address(self.host.itemData(i)))
        self.host.lineEdit().returnPressed.connect(
            lambda: self.set_address(self.host.currentText().strip())
        )
        bar = QHBoxLayout()
        self.hosts = None
        if choose_host:
            self.hosts = Hosts(self)
            self.hosts.changed.connect(self._show_hosts)
            self.host.setToolTip(
                "Hosts running orma-relay on this network"
                if self.hosts.available()
                else "Type address:port of an orma-relay (install zeroconf to list hosts)"
            )
            self._show_hosts([])
            bar.addWidget(QLabel("host"))
            bar.addWidget(self.host)
        for w in (self.collectd, self.ormad, self.lttng):
            bar.addWidget(w)
        bar.addStretch()
        bar.addWidget(self.connect_button)
        bar2 = QHBoxLayout()
        bar2.addWidget(self.monitor_label)
        bar2.addStretch()
        bar3 = QHBoxLayout()
        bar3.addWidget(self.cost)
        bar3.addStretch()

        self.monitor = MonitorView()
        self.monitor.detail_requested.connect(self.request_detail)
        self.graph = graph_view()
        self.recordings = RecordingsView(self.conn)
        self.selection = SelectionView(self.conn)
        self.tabs = QTabWidget()
        self.tabs.addTab(self.monitor, "Monitor")
        if self.graph is not None:
            self.tabs.addTab(self.graph, "Graph")
        self.tabs.addTab(self.recordings, "Recordings")
        self.tabs.addTab(self.selection, "Selection")
        self.events = make_table(["time", "level", "kind", "text", "entities"], stretch=())
        self.events.horizontalHeader().setSectionResizeMode(3, QHeaderView.ResizeMode.Stretch)
        split = QSplitter(Qt.Orientation.Vertical)
        split.addWidget(self.tabs)
        split.addWidget(self.events)
        split.setStretchFactor(0, 4)
        layout = QVBoxLayout(self)
        layout.addLayout(bar)
        layout.addLayout(bar2)
        layout.addLayout(bar3)
        layout.addWidget(split)

        self.retry = QTimer(self)
        self.retry.setSingleShot(True)
        self.retry.setInterval(RETRY_MS)
        self.retry.timeout.connect(lambda: self.closed or self._open(start=False))
        # Signals from the reader thread are queued; one may arrive after shutdown.
        self.conn.connected.connect(lambda server: self.closed or self._connected(server))
        self.conn.message.connect(lambda m: self.closed or self._message(m))
        self.conn.lost.connect(lambda reason: self.closed or self._lost(reason))
        self._set_connected(False)
        self.set_address(address)

    def _show_hosts(self, found):
        """This computer, the hosts mDNS found, and the address in use if typed in."""
        text = self.host.currentText()
        self.host.blockSignals(True)
        self.host.clear()
        if self.local:
            self.host.addItem(THIS_HOST, None)
        for name, address in found:
            self.host.addItem(f"{name}  {address}", address)
        known = [self.host.itemData(i) for i in range(self.host.count())]
        if self.address is not None and self.address not in known:
            self.host.addItem(self.address, self.address)
        index = self.host.findData(self.address)
        if index >= 0:
            self.host.setCurrentIndex(index)
        else:
            self.host.setEditText(text)
        self.host.blockSignals(False)

    def set_address(self, address):
        """Connects to `address`'s orma-relay, or with None to this computer's orma-collectd."""
        self.address = address or None
        if self.hosts is not None:
            self._show_hosts(sorted(self.hosts.found.values()))
        where = self.address or "this computer"
        self.setWindowTitle(f"orma ({where})")
        self.recordings.remote = self.address is not None
        if self.conn.client is not None or self.conn.isRunning():
            self.conn.close()
            self._set_connected(False)
        if self.address is None and not self.local:
            self.collectd.set("orma-collectd: choose a host", "info")
            return
        self._open(start=True)

    def _open(self, start):
        self.retry.stop()
        self.connect_button.setEnabled(False)
        where = f" at {self.address}" if self.address else ""
        self.collectd.set(f"orma-collectd{where}: connecting", "info")
        self.conn.open(start, self.address)

    def _set_connected(self, connected):
        self.connect_button.setEnabled(not connected)
        self.selection.setEnabled(connected)
        self.recordings.set_connected(connected)

    def _connected(self, server):
        where = f" at {self.address}" if self.address else ""
        self.collectd.set(
            f"orma-collectd{where}: connected ({server['server']} {server['version']})", "ok"
        )
        self.conn.send("subscribe", streams=["state", "window", "event_line"])
        self._set_connected(True)

    def _lost(self, reason):
        self.conn.drop()
        self.collectd.set(f"orma-collectd: disconnected ({reason})", "error")
        self.add_event("error", "connection", reason)
        self._set_connected(False)
        self.retry.start()

    def _message(self, m):
        kind = m["type"]
        if kind == "state":
            self.show_state(m)
        elif kind == "window":
            self.show_window(m)
        elif kind == "event_line":
            self.add_event(m["level"], m["kind"], m["text"], m["ids"], m["t_real_ns"])
        elif kind == "error":
            self.add_event("error", m["code"], m["message"])

    def show_state(self, s):
        self.state = s
        src, m = s["sources"], s["monitor"]
        self.ormad.set(f"ormad: {src['ormad']}", ORMAD_STATUS[src["ormad"]])
        lttng = src["lttng"] == "available"
        self.lttng.set(
            f"LTTng: {src['lttng']}, preload processes: {src['preload_processes']}",
            "ok" if lttng else "info",
        )
        selection = m["selection"]
        if selection["all"]:
            target = "all processes"
        else:
            target = (
                " ".join(f"{p}:{m['method_by_pid'].get(str(p), 'auto')}" for p in selection["pids"])
                or "none"
            )
        target += "".join(
            f" {k} {selection[k]}" for k in ("node", "topic", "exclude") if k in selection
        )
        extras = "".join(f", {k}" for k in EXTRAS if m.get(k))
        extras += "".join(f", chain {c['name']}" for c in m.get("chains", []))
        running = "running" if m["running"] else "idle"
        self.monitor_label.setText(
            f"monitor: {running}, window {m['window_s']:g} s, {target}{extras}"
        )
        self.recordings.show_state(s)
        self.selection.show_state(s)
        self.monitor.selection = selection
        self.monitor.state = s

    def show_window(self, w):
        self.window_msg = w
        self.monitor.show_window(w)
        if self.graph is not None:
            self.graph.show_window(w)
        self.recordings.processes = w["processes"]
        self.selection.show_window(w)
        a = w["agent"]
        bpf_ns = sum(b["run_time_ns"] for b in a["bpf"])
        ormad = a["ormad"]
        text = (
            f"orma cost: collectd {num(a['collectd']['cpu_pct'])}% {size(a['collectd']['rss_bytes'])}"
            f", ormad {num(ormad and ormad['cpu_pct'])}%, eBPF {ns(bpf_ns)}/window"
            f", ring drops {a['shm']['ring_drops']}, probes missing {len(a['probes_missing'])}"
        )
        if w["behind"]:
            text += ", behind"
        warn = w["behind"] or a["shm"]["ring_drops"] or a["probes_missing"]
        self.cost.set(text, "warn" if warn else "ok")

    def add_event(self, level, kind, text, ids=(), t_real_ns=None):
        when = (
            datetime.datetime.now()
            if t_real_ns is None
            else datetime.datetime.fromtimestamp(t_real_ns / 1e9)
        )
        table = self.events
        stamp = when.strftime("%H:%M:%S.%f")[:-3]
        # A repeat of the last event counts on its row instead of filling the table.
        top = [table.item(0, c) for c in range(4)] if table.rowCount() else None
        if top and [top[1].text(), top[2].text(), top[3].data(KEY)] == [level, kind, text]:
            repeats = top[3].data(KEY + 1) + 1
            top[3].setData(KEY + 1, repeats)
            top[3].setText(f"{text} (x{repeats})")
            top[0].setText(stamp)
            return
        if table.rowCount() >= MAX_EVENTS:
            table.removeRow(table.rowCount() - 1)
        table.insertRow(0)
        cells = [stamp, level, kind, text, ", ".join(ids)]
        for col, cell in enumerate(cells):
            item = QTableWidgetItem(cell)
            if col == 1:
                item.setIcon(icon(level))
            if col == 3:
                item.setData(KEY, text)
                item.setData(KEY + 1, 1)
            table.setItem(0, col, item)
        for col in (0, 1, 2, 4):
            table.resizeColumnToContents(col)

    def request_detail(self, entity):
        self.conn.send("detail", on_reply=self._detail, entity=entity, what="hist")

    def _detail(self, reply):
        self.detail = DetailDialog(reply, self)
        self.detail.show()

    def shutdown(self):
        """Closing the GUI only says bye; recordings carry on in orma-collectd."""
        self.closed = True
        self.retry.stop()
        if self.hosts is not None:
            self.hosts.close()
        self.conn.close()
