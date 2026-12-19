import os
import shutil
import socket
import subprocess
import tempfile
from pathlib import Path

import pytest
from conftest import ORMA, Fake, wait_for, without_id
from python_qt_binding.QtCore import QObject, Qt, Signal

RELAY = ORMA / "target/release/orma-relay"
GOLDEN_RECORDING = "orma-20261008-153012"


@pytest.fixture(scope="module")
def relay_binary():
    command = ["cargo", "build", "--release", "--locked", "-p", "orma-relay"]
    subprocess.run(command, cwd=ORMA, check=True)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


class Host:
    """A fake orma-collectd in a runtime directory of its own, behind an orma-relay."""

    def __init__(self):
        # mkdtemp's short /tmp path: unix socket paths stop at 108 bytes.
        self.runtime = Path(tempfile.mkdtemp(prefix="orma-"))
        (self.runtime / "orma").mkdir()
        self.fake = Fake(self.runtime / "orma" / "collectd.sock", self.runtime / "fake.log")
        self.port = free_port()
        self.address = f"127.0.0.1:{self.port}"
        env = dict(os.environ, XDG_RUNTIME_DIR=str(self.runtime))
        self.relay = subprocess.Popen([RELAY, "--no-mdns", "--port", str(self.port)], env=env)

        def listening():
            with socket.socket() as s:
                return s.connect_ex(("127.0.0.1", self.port)) == 0

        wait_for(listening)

    def requests(self, op):
        return [r for r in self.fake.requests() if r["op"] == op]

    def stop(self):
        self.relay.kill()
        self.relay.wait()
        self.fake.stop()
        shutil.rmtree(self.runtime)


@pytest.fixture
def hosts(app, relay_binary):
    made = [Host(), Host()]
    yield made
    for host in made:
        host.stop()


class NoMdns(QObject):
    """Stands in for the mDNS browser, which would find the relays on the real network."""

    changed = Signal(list)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.found = {}

    def close(self):
        pass


@pytest.fixture
def window(app, monkeypatch):
    from rqt_orma import devices
    from rqt_orma.devices import Window

    monkeypatch.setattr(devices, "Hosts", NoMdns)
    w = Window()
    w.resize(1600, 900)
    w.show()
    yield w
    w.shutdown()
    w.deleteLater()


def found(window, hosts):
    """What the mDNS browser reports: the only way a host gets on the list."""
    window.devices.hosts.changed.emit([(f"h{i}", h.address) for i, h in enumerate(hosts)])
    for host in hosts:
        wait_for(lambda h=host: window.devices.devices[h.address].state is not None)
    window.devices.refresh()


def row(devices, address):
    texts = {}
    for r in range(devices.table.rowCount()):
        cells = [devices.table.item(r, c).text() for c in range(devices.table.columnCount())]
        texts[cells[2]] = cells
    return texts.get(address)


def select(devices, address):
    for r in range(devices.table.rowCount()):
        if devices.table.item(r, 2).text() == address:
            devices.table.selectRow(r)


def check(devices, address):
    for r in range(devices.table.rowCount()):
        if devices.table.item(r, 2).text() == address:
            devices.table.item(r, 0).setCheckState(Qt.CheckState.Checked)


def test_hosts_come_from_mdns_only_with_their_usage(window, hosts):
    from python_qt_binding.QtWidgets import QPushButton

    devices = window.devices
    buttons = [b.text() for b in devices.findChildren(QPushButton)]
    assert buttons == ["Start recording...", "Stop recording"], "no adding by address"
    assert not hasattr(devices, "add") and not hasattr(devices, "settings")
    host = hosts[0]
    found(window, [host])
    wait_for(lambda: devices.devices[host.address].usage is not None)
    devices.refresh()
    cells = row(devices, host.address)
    assert cells[1:4] == ["h0", host.address, "connected"]
    assert cells[4].startswith(GOLDEN_RECORDING + " 0:00:42")
    assert cells[5:7] == ["188 of 400", "24% of 61.7GiB"], "golden host usage"
    # The list takes state and host only: a window subscriber would arm the sources.
    assert [r["streams"] for r in host.requests("subscribe")] == [["state", "host"]]
    devices.hosts.changed.emit([])
    wait_for(lambda: row(devices, host.address) is None)


def test_selecting_a_host_shows_its_full_view(window, hosts):
    from rqt_orma.widget import OrmaWidget

    devices = window.devices
    found(window, hosts)
    assert window.stack.currentWidget() is window.empty
    select(devices, hosts[0].address)
    first = window.stack.currentWidget()
    assert isinstance(first, OrmaWidget) and first.address == hosts[0].address
    assert first.hosts is None, "the list picks the host, not a box in the view"
    tabs = [first.tabs.tabText(i) for i in range(first.tabs.count())]
    graph = ["Graph"] if shutil.which("dot") else []
    assert tabs == ["Monitor"] + graph + ["Recordings", "Selection"]
    wait_for(lambda: first.window_msg is not None)
    assert first.events.rowCount() > 0
    if graph:
        first.tabs.setCurrentWidget(first.graph)
        assert first.graph.scene.items()
    select(devices, hosts[1].address)
    assert window.stack.currentWidget().address == hosts[1].address
    select(devices, hosts[0].address)
    assert window.stack.currentWidget() is first
    assert hosts[0].fake.ops().count("hello") == 2, "the list and one view, no reconnect"
    devices.hosts.changed.emit([("h1", hosts[1].address)])
    wait_for(lambda: hosts[0].address not in window.views)
    assert window.stack.currentWidget() is window.empty


def test_the_form_sends_pss_and_all_checks_every_extra(app):
    from orma_cli.cli import EXTRAS
    from rqt_orma.recordings import RecordForm

    form = RecordForm([], remote=True, pick_targets=False)
    assert form.fields()["pss"] is False
    form.full.click()
    fields = form.fields()
    assert {k: fields[k] for k in EXTRAS} == dict.fromkeys(EXTRAS, True)


def test_the_dialog_records_all_processes():
    from python_qt_binding.QtWidgets import QLabel
    from rqt_orma.recordings import RecordDialog

    dialog = RecordDialog([], remote=True, pick_targets=False)
    labels = [w.text() for w in dialog.findChildren(QLabel)]
    assert not [t for t in labels if "--pid" in t or "--node" in t or "Targets" in t]
    dialog.form.name.setText("run1")
    assert dialog.form.fields()["targets"] == {"all": True, "pids": []}


def test_stop_stops_the_recordings_this_app_started(window, hosts):
    from rqt_orma.recordings import RecordForm

    devices = window.devices
    found(window, hosts)
    for host in hosts:
        check(devices, host.address)
    assert {d.address for d in devices.checked()} == {h.address for h in hosts}

    devices.start(RecordForm([], remote=True, pick_targets=False).fields())
    wait_for(lambda: all(row(devices, h.address)[7] == "started r-fake-1" for h in hosts))
    sent = [h.requests("record_start")[-1] for h in hosts]
    assert without_id(sent[0]) == without_id(sent[1])
    assert all(d.started == ["r-fake-1"] for d in devices.devices.values())
    wait_for(lambda: all(len(running(devices, h)) == 2 for h in hosts))

    devices.stop()
    wait_for(lambda: all(row(devices, h.address)[7] == "stopped r-fake-1" for h in hosts))
    for host in hosts:
        stops = host.requests("record_stop")
        assert [r["record_id"] for r in stops] == ["r-fake-1"], "the golden recording runs on"
    wait_for(lambda: all(len(running(devices, h)) == 1 for h in hosts))
    devices.stop()
    assert all(row(devices, h.address)[7] == "record_stop: none started here" for h in hosts)
    assert all(len(h.requests("record_stop")) == 1 for h in hosts)


def running(devices, host):
    from rqt_orma.devices import running

    return running(devices.devices[host.address].state)


def test_a_host_that_fails_is_reported_on_its_row(window, hosts):
    from rqt_orma.recordings import RecordForm

    devices = window.devices
    good, gone = hosts
    found(window, hosts)
    for host in hosts:
        check(devices, host.address)
    gone.relay.kill()
    gone.relay.wait()
    wait_for(lambda: devices.devices[gone.address].conn.client is None)
    devices.start(RecordForm([], remote=True, pick_targets=False).fields())
    wait_for(lambda: row(devices, good.address)[7] == "started r-fake-1")
    assert row(devices, gone.address)[7] == "record_start: not connected"
    # An error answer lands on the host's row too.
    devices._send(devices.devices[good.address], "record_stop", None, record_id="r-none")
    wait_for(lambda: row(devices, good.address)[7].startswith("record_stop: bad_request"))
