import os
import shutil
import socket
import subprocess
import tempfile
from pathlib import Path

import pytest
from conftest import ORMA, Fake, wait_for
from python_qt_binding.QtCore import QSettings, Qt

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


@pytest.fixture
def window(app, tmp_path):
    from rqt_orma.devices import Window

    w = Window(QSettings(str(tmp_path / "orma-app.ini"), QSettings.IniFormat))
    w.resize(1280, 800)
    w.show()
    yield w
    w.shutdown()
    w.deleteLater()


def row(devices, address):
    texts = {}
    for r in range(devices.table.rowCount()):
        cells = [devices.table.item(r, c).text() for c in range(devices.table.columnCount())]
        texts[cells[2]] = cells
    return texts.get(address)


def check(devices, address):
    for r in range(devices.table.rowCount()):
        if devices.table.item(r, 2).text() == address:
            devices.table.item(r, 0).setCheckState(Qt.Checked)


def test_a_host_added_by_address_shows_its_state_and_stays(window, hosts, tmp_path):
    devices = window.devices
    host = hosts[0]
    assert devices.add(f"127.0.0.1:{host.port}") == host.address
    wait_for(lambda: (row(devices, host.address) or [""] * 7)[3] == "connected")
    wait_for(lambda: devices.devices[host.address].state is not None)
    devices.refresh()
    cells = row(devices, host.address)
    assert cells[1] == host.address and cells[4].startswith(GOLDEN_RECORDING + " 0:00:42")
    assert cells[5] == "-", "no window without an open tab"
    # The list takes state only: a window subscriber would arm the sources.
    assert [r["streams"] for r in host.requests("subscribe")] == [["state"]]

    window.open([(host.address, host.address)])
    view = devices.views[host.address]
    wait_for(lambda: view.window_msg is not None)
    devices.refresh()
    assert row(devices, host.address)[5] != "-"
    assert window.count() == 2 and window.tabText(1) == host.address
    window.close_tab(1)
    assert window.count() == 1 and not devices.views

    from rqt_orma.devices import DeviceList

    settings = QSettings(str(tmp_path / "orma-app.ini"), QSettings.IniFormat)
    again = DeviceList(settings)
    try:
        assert host.address in again.devices
    finally:
        again.shutdown()


def test_an_address_without_a_port_takes_the_relay_port(window):
    assert window.devices.add(" 10.255.255.1 ") == "10.255.255.1:7470"
    assert window.devices.add("[fe80::1]:9000") == "[fe80::1]:9000"
    assert window.devices.add("host:port") is None


def test_one_recording_on_two_hosts(window, hosts):
    from rqt_orma.recordings import RecordForm

    devices = window.devices
    for host in hosts:
        devices.add(host.address)
    for host in hosts:
        wait_for(lambda h=host: devices.devices[h.address].state is not None)
    devices.refresh()
    for host in hosts:
        check(devices, host.address)
    assert [d.address for d in devices.checked()] == sorted(h.address for h in hosts)

    form = RecordForm([], remote=True)
    form.name.setText("run1")
    devices.start(form.fields())
    wait_for(lambda: all(row(devices, h.address)[6] == "started r-fake-1" for h in hosts))
    sent = [h.requests("record_start")[-1] for h in hosts]
    assert sent[0]["name"] == sent[1]["name"] == "run1"
    assert {k: v for k, v in sent[0].items() if k != "id"} == {
        k: v for k, v in sent[1].items() if k != "id"
    }
    wait_for(lambda: all("run1 " in row(devices, h.address)[4] for h in hosts))

    devices.stop("run1")
    wait_for(lambda: all(row(devices, h.address)[6] == "stopped run1" for h in hosts))
    for host in hosts:
        stops = host.requests("record_stop")
        assert [r["record_id"] for r in stops] == ["r-fake-1"], "the other recording runs on"
    wait_for(lambda: all("run1" not in row(devices, h.address)[4] for h in hosts))
    assert all(row(devices, h.address)[4].startswith(GOLDEN_RECORDING) for h in hosts)


def test_a_host_that_fails_is_reported_on_its_row(window, hosts):
    from rqt_orma.recordings import RecordForm

    devices = window.devices
    good, gone = hosts
    for host in hosts:
        devices.add(host.address)
        wait_for(lambda h=host: devices.devices[h.address].state is not None)
    devices.refresh()
    for host in hosts:
        check(devices, host.address)
    gone.relay.kill()
    gone.relay.wait()
    wait_for(lambda: devices.devices[gone.address].conn.client is None)
    form = RecordForm([], remote=True)
    form.name.setText("run2")
    devices.start(form.fields())
    wait_for(lambda: row(devices, good.address)[6] == "started r-fake-1")
    assert row(devices, gone.address)[6] == "record_start: not connected"
    # An error answer lands on the host's row too.
    devices._send(devices.devices[good.address], "record_stop", None, record_id="r-none")
    wait_for(lambda: row(devices, good.address)[6].startswith("record_stop: bad_request"))
    devices.stop("no-such")
    assert row(devices, good.address)[6] == "record_stop: no recording no-such"
