import os
import re
import signal
import socket
import subprocess
import sys
import time

import orma_client
import pytest
from conftest import HERE, ORMA, PACKAGE, Fake, golden, wait_for, without_id
from python_qt_binding.QtCore import QPoint, QPointF, Qt
from python_qt_binding.QtGui import QWheelEvent
from rqt_orma.dotgraph import InteractiveGraphicsView
from rqt_orma.graph import hops
from rqt_orma.monitor import MonitorView

MonitorView.RENDER_HIDDEN = True

STATE_RECORD = "r-20261008-153012-1"
CALLBACK = "c:4021:771234:ros:55a0c1d0"


def table_texts(table):
    return [
        [table.item(r, c).text() for c in range(table.columnCount())]
        for r in range(table.rowCount())
    ]


def column(table, col):
    return [row[col] for row in table_texts(table)]


def tree_texts(item, depth=0):
    out = [("  " * depth) + item.text(0)]
    for i in range(item.childCount()):
        out += tree_texts(item.child(i), depth + 1)
    return out


def last(fake, op):
    return without_id([r for r in fake.requests() if r["op"] == op][-1])


def test_initial_state(gui, fake):
    """On open the GUI shows the daemon's state: the recording in progress and the monitor."""
    ops = fake.ops()
    assert ops == ["hello", "subscribe"]
    hello = fake.requests()[0]
    assert hello["client"] == "rqt_orma" and hello["pid"] == os.getpid()
    assert without_id(fake.requests()[1]) == without_id(golden("client", "subscribe"))

    row = table_texts(gui.recordings.table)[0]
    assert row[:5] == [STATE_RECORD, "recording", "events", "uprobe,preload", "pids 4021"]
    assert row[5:9] == ["0:00:42", "100.0MiB", "0:29:18", "7.9GiB"]
    assert row[9:12] == ["1200000", "0", "rqt_orma:5555@orin"]
    assert gui.ormad.text.text() == "ormad: connected"
    assert gui.monitor_label.text() == (
        "monitor: running, window 1 s, 4021:preload, sched, gpu, futex, chain perception"
    )

    tree = gui.monitor.tree
    lines = []
    for i in range(tree.topLevelItemCount()):
        lines += tree_texts(tree.topLevelItem(i))
    # The golden state's lives: camera_node took the place of an ended one (design 20.17.11).
    assert lines == [
        "camera_node (4021), restarted 1x, 30 s ago",
        "  /camera/driver",
        "    sub(/scan)",
        "  unlinked",
        "    flux(/image)",
        "listener (5100/12)",
    ]
    callback = tree.topLevelItem(0).child(0).child(0)
    assert [callback.text(c) for c in range(2, 12)] == [
        "10.0", "10.0", "1.0ms", "1.6ms", "2.1ms", "2.0ms", "-", "-", "-", "-",
    ]  # fmt: skip
    assert column(gui.monitor.topics, 0) == ["/scan", "/image"]
    assert table_texts(gui.monitor.subscriptions)[0][:6] == [
        "/scan", "/camera/driver", "10.0", "100.0", "0.0", "0",
    ]  # fmt: skip
    assert table_texts(gui.monitor.topics)[0][4:6] == ["281.2KiB/s", "28.1KiB"]
    assert column(gui.monitor.executors, 1) == ["rclcpp"]
    assert column(gui.monitor.threads, 0) == ["4025"]
    assert column(gui.monitor.missing, 2) == ["rclcpp_intra_publish"]
    assert table_texts(gui.events)[0][1:4] == [
        "warn", "probe_missing", "rclcpp_intra_publish not exported by libtracetools.so",
    ]  # fmt: skip

    selection = gui.selection.table
    assert [selection.item(r, 0).checkState() for r in range(2)] == [
        Qt.CheckState.Checked,
        Qt.CheckState.Unchecked,
    ]
    assert selection.cellWidget(0, 4).currentData() == "preload"
    assert not gui.selection.all.isChecked()


FORMS = {
    "record_start_windows": {"kind": "windows", "max_duration_s": "86400"},
    "record_start_all": {
        "method": "preload",
        "pids": [4021],
        "kind": "events",
        "dir": "/home/u/rec",
        "name": "run1",
        "max_duration_s": "600",
        "max_bytes": "4294967296",
        "split_bytes": "1073741824",
        "split_duration_s": "60",
        "cache_bytes": "16777216",
        "compression": "zstd",
        "bandwidth": True,
        "sched": False,
        "malloc": True,
        "pss": True,
    },
}


def fill(form, values):
    for key, value in values.items():
        if key == "pids":
            form.all.setChecked(False)
            for i in range(form.pids.count()):
                item = form.pids.item(i)
                item.setCheckState(
                    Qt.CheckState.Checked
                    if item.data(Qt.ItemDataRole.UserRole) in value
                    else Qt.CheckState.Unchecked
                )
        elif key in form.limits:
            form.limits[key].set_value(int(value))
        elif key in ("node", "topic", "exclude", "dir", "name"):
            getattr(form, key).setText(value)
        elif key in form.switches:
            form.switches[key].setChecked(value)
        else:
            box = getattr(form, key)
            box.setCurrentIndex(box.findData(value))


def start_from_form(gui, values):
    gui.recordings.start_button.click()
    dialog = gui.recordings.dialog
    fill(dialog.form, values)
    dialog.accept()


@pytest.mark.parametrize("name", FORMS)
def test_form_matches_cli_golden(gui, fake, name):
    """What `orma record` sends with these options, the form sends too; the form also sends
    the values it shows for the options left alone."""
    start_from_form(gui, FORMS[name])
    wait_for(lambda: "r-fake-1" in column(gui.recordings.table, 0))
    want = without_id(golden("client", name))
    if "targets" in want:
        # The golden's node, topic and exclude, which orma refuses until they are applied.
        want["targets"] = {k: want["targets"][k] for k in ("all", "pids")}
    sent = last(fake, "record_start")
    assert {k: sent[k] for k in want} == want


def test_an_untouched_form_sends_the_values_it_shows(gui, fake):
    start_from_form(gui, {})
    wait_for(lambda: "record_start" in fake.ops())
    sent = last(fake, "record_start")
    assert sent["method"] == "auto" and sent["targets"]["all"] and sent["kind"] == "events"
    assert sent["dir"] == os.path.expanduser("~") and sent["name"].startswith("orma_")
    assert (sent["max_duration_s"], sent["max_bytes"], sent["cache_bytes"]) == (
        86400, 8 << 30, 16 << 20,
    )  # fmt: skip
    assert "split_bytes" not in sent and "split_duration_s" not in sent
    extras = ("bandwidth", "gpu", "dds", "sched", "rmw", "futex", "malloc", "pss", "loss")
    assert [sent[k] for k in extras] == [True, True, True] + [False] * 6


def test_stop(gui, fake):
    gui.recordings.table.selectRow(0)
    assert gui.recordings.stop_button.isEnabled()
    gui.recordings.stop_button.click()
    wait_for(lambda: table_texts(gui.recordings.table)[0][1] == "finalized")
    assert last(fake, "record_stop") == without_id(golden("client", "record_stop"))
    assert not gui.recordings.stop_button.isEnabled()


def test_reconnect_shows_state(gui, fake, runtime):
    """A new orma-collectd (its state no longer has r-fake-1) is drawn from its own state."""
    start_from_form(gui, {})
    wait_for(lambda: "r-fake-1" in column(gui.recordings.table, 0))
    fake.stop()
    wait_for(lambda: gui.collectd.text.text().startswith("orma-collectd: disconnected"))
    assert not gui.recordings.start_button.isEnabled()
    assert table_texts(gui.events)[0][1:3] == ["error", "connection"]
    again = Fake(fake.socket_path, fake.log)
    try:
        wait_for(lambda: gui.collectd.text.text().startswith("orma-collectd: connected"))
        wait_for(lambda: column(gui.recordings.table, 0) == [STATE_RECORD])
        assert fake.ops().count("hello") == 2
        assert gui.recordings.start_button.isEnabled()
    finally:
        again.stop()


def test_close_sends_no_stop(gui, fake):
    start_from_form(gui, {})
    wait_for(lambda: "r-fake-1" in column(gui.recordings.table, 0))
    gui.shutdown()
    wait_for(lambda: fake.ops()[-1] == "bye")
    assert "record_stop" not in fake.ops()
    with orma_client.connect("test", start=False) as c:
        states = {r["id"]: r["state"] for r in c.state["recordings"]}
    assert states == {STATE_RECORD: "recording", "r-fake-1": "recording"}


def test_kill_keeps_recording(fake, runtime):
    env = dict(os.environ, PYTHONPATH=f"{PACKAGE}:{os.environ.get('PYTHONPATH', '')}")
    gui = subprocess.Popen(
        [sys.executable, str(HERE / "gui_process.py")], stdout=subprocess.PIPE, text=True, env=env
    )
    assert gui.stdout.readline() == "recording r-fake-1\n"
    gui.send_signal(signal.SIGKILL)
    gui.wait()
    assert "record_stop" not in fake.ops() and "bye" not in fake.ops()
    with orma_client.connect("test", start=False) as c:
        assert {r["id"]: r["state"] for r in c.state["recordings"]}["r-fake-1"] == "recording"


def test_detail_matches_golden(gui, fake):
    tree = gui.monitor.tree
    item = tree.topLevelItem(0).child(0).child(0)
    tree.itemDoubleClicked.emit(item, 0)
    wait_for(lambda: gui.detail is not None)
    assert last(fake, "detail") == without_id(golden("client", "detail"))
    assert column(gui.detail.table, 2) == ["3", "40", "120", "30", "2"]
    assert column(gui.detail.table, 1)[0] == "16.4us - 32.8us"


def test_select_and_configure(gui, fake):
    gui.selection.all.setChecked(True)
    gui.selection.window_s.setValue(0.5)
    assert gui.selection.edited
    gui.selection.apply_button.click()
    wait_for(lambda: "configure" in fake.ops())
    assert last(fake, "select") == without_id(golden("client", "select_all"))
    assert last(fake, "configure") == {"op": "configure", "window_s": 0.5}
    wait_for(lambda: gui.monitor_label.text().startswith("monitor: running, window 0.5 s, all"))
    assert not gui.selection.edited


def test_threads_sort_by_value_and_search_by_name(app):
    from rqt_orma.monitor import MonitorView

    w = golden("server", "window")
    base = w["threads"][0]
    w["threads"] = [
        dict(base, id=f"t:4021:771234:{tid}", tid=tid, name=name, cpu_pct=cpu)
        for tid, name, cpu in ((11, "recv", 9.5), (12, "tev", None), (13, "recv", 10.0))
    ]
    w["threads"][1]["cpu_wait"] = dict(base["cpu_wait"], p99_ns=2_000_000)
    monitor = MonitorView()
    monitor.show_window(w)
    threads = monitor.threads
    assert column(threads, 0) == ["11", "12", "13"]
    threads.sortItems(4, Qt.SortOrder.DescendingOrder)
    assert column(threads, 0) == ["13", "11", "12"]
    threads.sortItems(8, Qt.SortOrder.DescendingOrder)
    assert column(threads, 0)[0] == "12"
    monitor.show_window(w)
    assert column(threads, 0)[0] == "12"
    monitor.search.setText("recv")
    shown = [threads.item(r, 0).text() for r in range(3) if not threads.isRowHidden(r)]
    assert sorted(shown) == ["11", "13"]
    threads.selectRow(0)
    monitor.clear_selection()
    assert not threads.selectionModel().selectedRows()


def test_the_wheel_zooms_the_graph(gui):
    view = InteractiveGraphicsView()
    at = QPointF(50, 50)
    button, key, phase = Qt.MouseButton.NoButton, Qt.KeyboardModifier.NoModifier, Qt.ScrollPhase
    turn = QPoint(0, 120)
    view.wheelEvent(QWheelEvent(at, at, QPoint(), turn, button, key, phase.NoScrollPhase, False))
    assert view.transform().m11() == pytest.approx(1.2)


def test_graph_walk(gui):
    graph = gui.graph
    assert not graph.scene.items()
    gui.tabs.setCurrentWidget(graph)
    assert graph.scene.items()
    publisher = "n:3900:770001:55aa0000"
    graph.start.setCurrentIndex(graph.start.findData(publisher))
    graph.start.activated.emit(graph.start.currentIndex())
    assert graph.next.count() == 1
    assert graph.next.itemText(0) == "/scan -> /camera/driver"
    graph.add_button.click()
    assert table_texts(graph.hops) == [
        ["1", "transport", "/scan -> /camera/driver", "131.1us", "327.7us", "524.3us", "400.0us", "210.0us", "100% (largest)"]
    ]  # fmt: skip
    assert graph.e2e.text() == "e2e (sum of hop means): 210.0us"
    graph.back_button.click()
    assert graph.hops.rowCount() == 0


def lat_of(mean):
    return {
        "n": 1,
        "mean_ns": mean,
        "p50_ns": mean,
        "p90_ns": mean,
        "p99_ns": mean,
        "p999_ns": mean,
        "max_ns": mean,
    }


def flow(node, a, b, kind="sync", ambiguous=0):
    return {
        "node": node,
        "input": a,
        "output": b,
        "kind": kind,
        "ambiguous": ambiguous,
        "dwell": lat_of(5),
    }


@pytest.mark.parametrize(
    "flows,work",
    [
        ([flow("B", "t1", "t2")], ("callback (sync)", 5)),
        ([flow("B", "t1", "t2", "stamp")], ("dwell (stamp)", 5)),
        ([flow("B", "t1", "t2", "blind")], ("blind", None)),
        ([flow("B", "t1", "t2", ambiguous=2)], ("ambiguous", None)),
        ([flow("B", "t1", "t2"), flow("B", "t1", "t2", "stamp")], ("ambiguous", None)),
        ([flow("B", "t0", "t2")], ("no link", None)),
    ],
)
def test_hops_never_invent_a_link(flows, work):
    w = {
        "nodes": [{"id": n, "fqn": "/" + n.lower()} for n in "ABC"],
        "topics": [{"id": "t1", "name": "/t1"}, {"id": "t2", "name": "/t2"}],
        "subscriptions": [
            {"topic": "t1", "node": "B", "hop": lat_of(1)},
            {"topic": "t2", "node": "C", "hop": None},
        ],
        "flows": flows,
    }
    rows = hops(w, [(None, "A"), ("t1", "B"), ("t2", "C")])
    assert [(r[1], r[3] and r[3]["mean_ns"]) for r in rows] == [
        ("transport", 1),
        work,
        ("transport", None),
    ]


def test_rqt_loads_plugin(app, fake, tmp_path):
    """rqt finds the plugin through its plugin.xml export, and closing rqt only says bye."""
    env = dict(os.environ, QT_QPA_PLATFORM="offscreen", XDG_CONFIG_HOME=str(tmp_path))
    log = open(tmp_path / "rqt.log", "w+")
    rqt = subprocess.Popen(
        ["rqt", "--standalone", "rqt_orma"],
        env=env,
        stdout=subprocess.DEVNULL,
        stderr=log,
    )
    wait_for(lambda: "subscribe" in fake.ops(), timeout=30)
    # qt_gui's SIGINT handler closes rqt inside whatever Python code runs next. While startup still
    # paints, that can be qt_gui's own eventFilter on a paint event, and Qt then flushes the
    # detached plugin widget and dies of SIGSEGV. The test is about discovery and the bye.
    time.sleep(3)
    rqt.send_signal(signal.SIGINT)
    code = rqt.wait(30)
    log.seek(0)
    text = log.read()
    # rqt_gui_py's own spinner thread (Lyrical) can still be in spin_once when SIGINT shuts the
    # context; its RCLError aborts rqt before the plugin closes, so no bye is sent and the server
    # sees the connection end. 1 to 4 runs in 10 in a container; never seen on the host.
    upstream = code == -signal.SIGABRT and "rclpy_spinner.py" in text and "RCLError" in text
    assert code == 0 or upstream, text[-2000:]
    bye = [] if upstream else ["bye"]
    assert fake.ops() == ["hello", "subscribe", *bye]
    assert fake.requests()[0]["client"] == "rqt_orma"


def test_select_new_options_and_chains(gui, fake):
    selection = gui.selection
    assert selection.extras["gpu"].isChecked() and not selection.extras["dds"].isChecked()
    chains = selection.chains
    assert chains.specs() == ["perception=/camera/image,/detections,/tracks"]
    selection.extras["dds"].setChecked(True)
    chains.name.setText("x")
    chains.topic.setEditText("/a")
    chains._add_topic()
    chains._add_chain()
    assert chains.status.text().startswith("chain 'x=/a'")
    assert chains.specs() == ["perception=/camera/image,/detections,/tracks"]
    chains._clear()
    chains.list.setCurrentRow(0)
    chains._remove()
    chains.name.setText("r")
    for topic in ("/obstacle", "/trajectory"):
        chains.topic.setEditText(topic)
        chains._add_topic()
    chains.first.setChecked(True)
    chains._add_chain()
    selection.apply_button.click()
    wait_for(lambda: "configure" in fake.ops())
    assert last(fake, "configure") == {
        "op": "configure",
        "dds": True,
        "chains": [{"name": "r", "topics": ["/obstacle", "/trajectory"], "mode": "first"}],
    }
    wait_for(lambda: gui.monitor_label.text().endswith("gpu, dds, futex, chain r"))


def test_form_sends_new_options(gui, fake):
    gui.recordings.start_button.click()
    form = gui.recordings.dialog.form
    form.switches["gpu"].setChecked(True)
    form.switches["futex"].setChecked(True)
    form.chains.setText("a=/x,/y b=/p,/q:first")
    form.latest_nodes.setText("/fusion /planner")
    gui.recordings.dialog.accept()
    wait_for(lambda: "record_start" in fake.ops())
    sent = last(fake, "record_start")
    assert sent["gpu"] and sent["futex"]
    assert sent["chains"] == [
        {"name": "a", "topics": ["/x", "/y"], "mode": "lineage"},
        {"name": "b", "topics": ["/p", "/q"], "mode": "first"},
    ]
    assert sent["latest_nodes"] == ["/fusion", "/planner"]


def lat_ns(p50, p99):
    return {
        "n": 4,
        "mean_ns": p50,
        "p50_ns": p50,
        "p90_ns": p50,
        "p99_ns": p99,
        "p999_ns": p99,
        "max_ns": p99,
    }


def test_new_tabs(app):
    from rqt_orma.monitor import MonitorView

    w = golden("server", "window")
    callback = w["callbacks"][0]
    callback["cuda"] = {
        "calls": 3, "launches": 2, "memcpy_bytes": 0, "api_mean_ns": 250_000, "sync_mean_ns": 0,
    }  # fmt: skip
    callback["futex_mean_ns"] = 12_000
    w["threads"][0]["futex"] = lat_ns(1_000, 7_000)
    w["topics"][0]["dds_write"] = lat_ns(5_000, 20_000)
    w["topics"][0]["rmw_publish"] = lat_ns(400_000, 450_000)
    w["subscriptions"][0]["rmw_take"] = lat_ns(550_000, 1_600_000)
    w["subscriptions"][0].update(seq_lost=15, transport_lost=3, history_evicted=12)
    qos = {"history": "keep_last", "depth": 1, "reliability": "best_effort",
           "durability": "volatile"}  # fmt: skip
    w["subscriptions"][0]["qos"] = [qos]
    w["topics"][0]["publisher_qos"] = [{"publisher": "n:1", "qos": dict(qos, depth=5)}]
    w["processes"][0]["gpu_mem_bytes"] = 512 << 20
    w["processes"][0]["cuda"] = {
        "calls_hz": 60.0, "launch_hz": 30.0, "memcpy_bps": 1048576.0, "alloc_hz": 0.0,
        "errors": 0, "sync": None,
        "copies": [
            {"kind": "pageable", "calls_hz": 30.0, "bps": 1048576.0, "sync_gbps": 2.5,
             "async_call_mean_ns": None},
        ],
    }  # fmt: skip
    w["spans"] = [
        {
            "id": "s:4021:771234:1", "name": "preprocess", "pid": 4021, "node": callback["node"],
            "callback": callback["id"], "parent": None, "hz": 10.0,
            "duration": lat_ns(800_000, 1_200_000),
        }
    ]  # fmt: skip
    w["chains"] = [
        {
            "name": "perception", "mode": "lineage", "topics": ["/scan", "/tracks"], "count": 10,
            "e2e": lat_ns(20_000_000, 31_000_000), "steps": [lat_ns(20_000_000, 31_000_000)],
            "broken": 0,
        }
    ]  # fmt: skip
    w["host"] = {
        "cpu_mhz": [1200, 2200],
        "thermal": [{"name": "cpu-thermal", "temp_c": 61.5}],
        "throttle": {},
        "net": [],
        "udp": None,
        "memory_bus": {"util_pct": 53.04, "clock_mhz": 3199},
        "engines": [{"name": "vic", "clock_mhz": 729, "active_pct": 12.5}],
        "usage": golden("server", "host")["usage"],
        "gpus": [
            {
                "index": 0, "name": "Orin", "util_pct": None, "mem_used_bytes": None,
                "mem_total_bytes": None, "clock_mhz": 918, "temp_c": None, "power_w": None,
                "throttle": [],
            }
        ],
    }  # fmt: skip
    monitor = MonitorView()
    monitor.show_window(w)
    item = monitor.tree.topLevelItem(0).child(0).child(0)
    assert [item.text(c) for c in range(10, 13)] == ["250.0us", "0ns", "12.0us"]
    assert table_texts(monitor.threads)[0][-3] == "7.0us"
    assert table_texts(monitor.topics)[0][-4:-1] == ["-", "20.0us", "450.0us"]
    assert table_texts(monitor.subscriptions)[0][-5:-1] == ["1.6ms", "15", "3", "12"]
    assert table_texts(monitor.topics)[0][-1] == "best_effort volatile keep_last 5"
    assert table_texts(monitor.subscriptions)[0][-1] == "best_effort volatile keep_last 1"
    assert readout_texts(monitor.gpus) == [["0 Orin", "-", "-", "918 MHz", "-", "-", "-"]]
    assert readout_texts(monitor.engines) == [["vic", "729 MHz", "12.5%"]]
    assert table_texts(monitor.cuda)[0][:2] == ["4021", "camera_node"]
    assert table_texts(monitor.cuda)[0][7] == "512.0MiB"
    assert table_texts(monitor.copies) == [
        ["4021", "camera_node", "pageable", "30.0", "1.0MiB/s", "2.5", "-"]
    ]
    assert readout_texts(monitor.host.system)[-3:] == [
        ["CPU clock (2)", "1200 / 1700 / 2200 MHz"],
        ["memory bus (3199 MHz)", "53.0%"],
        ["throttle counts", "none"],
    ]
    # The window's host, not this computer: CPU in % of one CPU of 4, memory, swap.
    assert readout_texts(monitor.host.system)[:3] == [
        ["CPU use (4)", "188% of 400%"],
        ["memory used", "14.9GiB of 61.7GiB"],
        ["swap used", "0B of 30.9GiB"],
    ]
    assert readout_texts(monitor.host.cpus) == [
        ["cpu0", "62.5%", "1200 MHz"],
        ["cpu1", "50.0%", "2200 MHz"],
        ["cpu2", "-", "-"],
        ["cpu3", "75.0%", "-"],
    ]
    assert readout_texts(monitor.host.disks) == [["nvme0n1", "4.0KiB/s", "1.0MiB/s"]]
    assert readout_texts(monitor.host.thermal) == [["cpu", "61.5 C"]]
    # A zone that stops reporting keeps its row with "-", so the rows below do not move.
    w["host"]["thermal"] = []
    monitor.show_window(w)
    assert readout_texts(monitor.host.thermal) == [["cpu", "-"]]
    assert readout_texts(monitor.host.shm) == []
    w["host"]["usage"] = golden("server", "window_jetson")["host"]["usage"]
    monitor.show_window(w)
    assert ["shmem (tmpfs, shared)", "1.2GiB"] in readout_texts(monitor.host.system)
    assert readout_texts(monitor.host.shm) == [
        ["all", "6", "2.6MiB", "1.3MiB", ""],
        ["fastdds", "5", "2.6MiB", "1.3MiB", "512.2KiB .. 2.0MiB"],
        ["orma", "1", "2.0KiB", "4.0KiB", "2.0KiB .. 2.0KiB"],
    ]
    assert readout_texts(monitor.host.others) == []
    w["other_processes"] = {
        "named": [{"pid": 900, "comm": "chrome", "cpu_pct": 100.0, "rss_bytes": 1 << 30}],
        "rest_count": 3, "rest_cpu_pct": None, "rest_rss_bytes": 1 << 20, "unattributed_cpu_pct": None,
    }  # fmt: skip
    monitor.show_window(w)
    rows = readout_texts(monitor.host.others)
    assert rows[1:] == [["chrome (900)", "100.0%, 1.0GiB"], ["rest (3)", "-, 1.0MiB"]]
    assert rows[0][0] == "CPU by process" and "rest (3) -" in rows[0][1]
    # The named processes change from window to window: one that left, and the rest's old
    # count, are not kept as rows of "-".
    w["other_processes"] = dict(w["other_processes"], rest_count=4, named=[
        {"pid": 901, "comm": "gzip", "cpu_pct": 50.0, "rss_bytes": 1 << 20}])  # fmt: skip
    monitor.show_window(w)
    assert readout_texts(monitor.host.others)[1:] == [
        ["gzip (901)", "50.0%, 1.0MiB"],
        ["rest (4)", "-, 1.0MiB"],
    ]
    assert table_texts(monitor.spans)[0][:4] == ["preprocess", "-", "sub(/scan)", "/camera/driver"]
    assert table_texts(monitor.chains) == [
        ["perception", "lineage", "10", "20.0ms", "20.0ms", "31.0ms", "31.0ms", "/tracks:31.0ms", "0"]
    ]  # fmt: skip
    tabs = [monitor.tabText(i) for i in range(monitor.count())]
    assert tabs[5:9] == ["GPU", "Host", "Spans", "Chains"]


def test_select_picked_nodes_and_topics(gui, fake):
    selection = gui.selection
    nodes, topics = selection.names["node"], selection.names["topic"]
    wait_for(lambda: nodes.names() and topics.names())
    nodes.list.item(0).setCheckState(Qt.CheckState.Checked)
    topics.list.item(0).setCheckState(Qt.CheckState.Checked)
    assert selection.edited
    selection.apply_button.click()
    wait_for(lambda: "select" in fake.ops())
    sent = last(fake, "select")
    assert sent["node"] == re.escape(nodes.names()[0]) and not sent["all"]
    assert sent["topic"] == re.escape(topics.names()[0])


def test_columns_grow_but_do_not_shrink_and_the_tree_sorts_by_value(app):
    from python_qt_binding.QtWidgets import QTreeWidget
    from rqt_orma.common import SortTreeItem, make_table, set_rows

    table = make_table(["a", "b"])
    set_rows(table, [("k", ["123456789.0", "x"])])
    wide = table.horizontalHeader().sectionSize(0)
    set_rows(table, [("k", ["1", "x"])])
    assert table.horizontalHeader().sectionSize(0) == wide

    tree = QTreeWidget()
    tree.setHeaderLabels(["name", "Hz"])
    tree.setSortingEnabled(True)
    for name, hz in (("a", "9.0"), ("b", "10.0"), ("c", "-")):
        tree.addTopLevelItem(SortTreeItem([name, hz]))
    tree.sortByColumn(1, Qt.SortOrder.DescendingOrder)
    assert [tree.topLevelItem(i).text(0) for i in range(3)] == ["b", "a", "c"]


def test_latency_columns_sum_the_windows_since_the_start(app):
    from rqt_orma.common import Since

    since = Since()

    def window(counts, max_ns):
        lat = {"p50_ns": max_ns, "p90_ns": max_ns, "p99_ns": max_ns, "max_ns": max_ns}
        hists = {"c:1": {"duration": {"scheme": "log2", "counts": counts}}}
        return {"callbacks": [{"id": "c:1", "duration": lat}], "hists": hists}, lat

    one = [0] * 40
    one[10] = 1  # one sample in [1024, 2048) ns
    for _ in range(99):
        since.add(window(one, 1500)[0])
    slow = [0] * 40
    slow[20] = 1  # one sample near 1 ms
    w, last = window(slow, 1_500_000)
    since.add(w)
    p50, p90, p99, top = since.lat("c:1", "duration", last)
    assert (p50, p90, p99, top) == ("1.5us", "2.0us", "2.0us", "1.5ms")
    since.reset()
    window = last
    assert since.lat("c:1", "duration", window) == ["1.5ms"] * 4


def test_zero_rate_has_no_sign_and_numbers_align_right(app):
    from rqt_orma.common import RIGHT, make_table, num, set_rows

    assert num(-0.0) == "0.0" and num(-0.04) == "0.0" and num(-1.0) == "-1.0"
    table = make_table(["topic", "Hz"])
    set_rows(table, [("t", ["/a", num(-0.0)])])
    assert table.item(0, 1).text() == "0.0"
    assert table.item(0, 1).textAlignment() == RIGHT
    assert table.item(0, 0).textAlignment() != RIGHT


def test_rows_keep_their_order_and_selection_across_windows(app):
    from rqt_orma.common import make_sortable, make_table, selected_key, set_rows

    table = make_table(["topic", "node"])
    make_sortable(table)
    table.sortItems(0, Qt.SortOrder.AscendingOrder)
    a, b = ("s:1", ["/clock", "/x"]), ("s:2", ["/clock", "/y"])
    set_rows(table, [a, b])
    table.selectRow(1)
    chosen = selected_key(table)
    for rows in ([b, a], [a, b], [b, a]):
        set_rows(table, rows)
        assert [table.item(r, 1).text() for r in range(2)] == ["/x", "/y"]
        assert selected_key(table) == chosen


def readout_texts(readout):
    rows = sorted(
        readout.rows.values(),
        key=lambda ws: readout.grid.getItemPosition(readout.grid.indexOf(ws[0]))[0],
    )
    return [[w.format() if hasattr(w, "format") else w.text() for w in ws] for ws in rows]


def test_checks_count_the_broken_rules_of_each_window_but_the_first(app):
    monitor = MonitorView()
    w = golden("server", "window")
    w["subscriptions"][0]["lost"] = -1
    monitor.show_window(w)
    checks = monitor.indexOf(monitor.checks.parentWidget())
    assert monitor.tabText(checks) == "Checks" and table_texts(monitor.checks) == []
    monitor.show_window(dict(w))
    assert monitor.tabText(checks) == "Checks (1)"
    assert table_texts(monitor.checks) == [["negative", "subscriptions.lost", "-1"]]
    monitor.show_window(golden("server", "window"))
    assert monitor.tabText(checks) == "Checks"


def test_show_lists_a_recordings_event_lines(gui, fake):
    gui.recordings.table.selectRow(0)
    gui.recordings.show_button.click()
    wait_for(lambda: gui.recordings.shown is not None)
    shown = gui.recordings.shown
    assert last(fake, "record_show") == {"op": "record_show", "record_id": STATE_RECORD}
    assert [row[1:] for row in table_texts(shown.lines)] == [
        ["warn", "record_limit", "recording r-fake-2 ended, MaxSize"]
    ]
    assert column(shown.warnings, 0) == ["empty_target", "probe_missing"]
    assert column(shown.entities, 0) == ["p:4021:8812345", "p:4022:8812399"]


def test_a_repeated_event_counts_on_one_row(gui):
    before = gui.events.rowCount()
    for _ in range(5):
        gui.add_event("error", "ormad_error", "bad batch")
    gui.add_event("warn", "other", "different")
    assert gui.events.rowCount() == before + 2
    assert gui.events.item(1, 3).text() == "bad batch (x5)"


def test_only_the_tab_in_view_is_filled(app):
    w = golden("server", "window")
    monitor = MonitorView()
    monitor.RENDER_HIDDEN = False
    monitor.show_window(w)
    assert monitor.tree.topLevelItemCount() and monitor.topics.rowCount() == 0
    monitor.setCurrentWidget(monitor.topics)
    assert monitor.topics.rowCount() == len(w["topics"])


def test_another_host_through_orma_relay(app, fake):
    """A host chosen by address is reached through its orma-relay; its recordings' directory is
    that host's."""
    from rqt_orma.recordings import RecordForm
    from rqt_orma.widget import OrmaWidget

    subprocess.run(
        ["cargo", "build", "--release", "--locked", "-p", "orma-relay"], cwd=ORMA, check=True
    )
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        port = s.getsockname()[1]
    relay = subprocess.Popen([ORMA / "target/release/orma-relay", "--no-mdns", "--port", str(port)])
    widget = OrmaWidget(local=False)
    try:
        assert widget.conn.client is None, "no host chosen, nothing to connect to"
        assert widget.collectd.text.text() == "orma-collectd: choose a host"

        def listening():
            with socket.socket() as s:
                return s.connect_ex(("127.0.0.1", port)) == 0

        wait_for(listening)
        widget.set_address(f"127.0.0.1:{port}")
        wait_for(lambda: widget.window_msg is not None)
        assert widget.collectd.text.text().startswith(
            f"orma-collectd at 127.0.0.1:{port}: connected"
        )
        assert fake.ops()[:2] == ["hello", "subscribe"]
        assert widget.recordings.remote
        assert widget.host.currentData() == f"127.0.0.1:{port}"
        form = RecordForm([], remote=True)
        assert form.dir.text() == ""
    finally:
        widget.shutdown()
        widget.deleteLater()
        relay.kill()
        relay.wait()


def test_a_message_larger_than_the_segment_warns():
    from rqt_orma.monitor import message_size

    w = golden("server", "window")
    w["topics"][0].update(publishers=["n:4021:771234:1"], bw_bps=20e6, pub_hz=10.0)
    for own, cell in ((552960, ("1.9MiB", "warn")), (4 << 20, "1.9MiB")):
        w["processes"][0]["fastdds_shm"] = {"own_bytes": [own], "opened": 1}
        assert message_size(w, w["topics"][0]) == cell
