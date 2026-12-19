"""Qt default icons for status, and the table helpers every view uses."""

import math
import re

from orma_cli.cli import lat, ns, num, p99, size  # noqa: F401  (re-exported for the views)
from python_qt_binding.QtCore import Qt
from python_qt_binding.QtGui import QIcon
from python_qt_binding.QtWidgets import (
    QAbstractItemView,
    QApplication,
    QHeaderView,
    QStyle,
    QTableWidget,
    QTableWidgetItem,
    QTreeWidgetItem,
)

KEY = Qt.ItemDataRole.UserRole
SORT = Qt.ItemDataRole.UserRole + 1
UNITS = {"": 1, "ns": 1, "us": 1e3, "ms": 1e6, "s": 1e9, "B": 1}
UNITS.update({"KiB": 1 << 10, "MiB": 1 << 20, "GiB": 1 << 30})
NUMBER = re.compile(r"(-?\d+(?:\.\d+)?)([A-Za-z]*)(?:/s)?")
# The order of orma_cli.cli.lat.
LAT_HEADS = ["p50", "p90", "p99", "max"]
# Numbers align right, so a value growing a digit does not move the others.
RIGHT = int(Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter)
STATUS_ICONS = {
    "ok": QStyle.StandardPixmap.SP_DialogApplyButton,
    "info": QStyle.StandardPixmap.SP_MessageBoxInformation,
    "warn": QStyle.StandardPixmap.SP_MessageBoxWarning,
    "error": QStyle.StandardPixmap.SP_MessageBoxCritical,
    "run": QStyle.StandardPixmap.SP_MediaPlay,
}


def icon(status):
    return QApplication.style().standardIcon(STATUS_ICONS[status])


def lat_heads(prefix=""):
    """A prefixed head takes two lines, so a column is as wide as its number."""
    return [f"{prefix.strip()}\n{h}" if prefix else h for h in LAT_HEADS]


def hide_empty(table, columns):
    """Hides the columns of an opt-in collection while no row has a value."""
    for c in columns:
        items = (table.item(r, c) for r in range(table.rowCount()))
        table.setColumnHidden(c, all(i is None or i.text() == "-" for i in items))


def warn_if(value, text=None):
    """A cell with the warning icon when `value` is a positive count."""
    shown = "-" if value is None else (text if text is not None else str(value))
    return (shown, "warn") if value else shown


def sort_key(text):
    """Numbers in the units of `ns` and `size` sort by value, and `-` (not measured) below them."""
    if text == "-":
        return (0, 0.0)
    m = NUMBER.fullmatch(text)
    if m and m.group(2) in UNITS:
        return (1, float(m.group(1)) * UNITS[m.group(2)])
    return (2, text)


class SortItem(QTableWidgetItem):
    # Equal values keep one order by entity id, so rows do not swap between windows.
    def __lt__(self, other):
        return (self.data(SORT), str(self.data(KEY))) < (other.data(SORT), str(other.data(KEY)))


class SortTreeItem(QTreeWidgetItem):
    def __lt__(self, other):
        column = self.treeWidget().sortColumn()
        mine = (sort_key(self.text(column)), str(self.data(0, KEY)))
        return mine < (sort_key(other.text(column)), str(other.data(0, KEY)))


def grow_columns(header, hint, columns):
    """Widens `columns` to their contents but never narrows them, so changing values do not move
    the columns under the reader."""
    for c in columns:
        wanted = max(hint(c), header.sectionSizeHint(c))
        if wanted > header.sectionSize(c):
            header.resizeSection(c, wanted)


def make_sortable(table):
    """Unsorted until a header is clicked; the order then holds across `set_rows`."""
    table.horizontalHeader().setSortIndicator(-1, Qt.SortOrder.AscendingOrder)
    table.setSortingEnabled(True)


HEAD_TIPS = {
    "Hz": "Runs or messages per second in the last window",
    "expected": "Expected rate: the publishing timer's, or one set by configure",
    "CPU %": "CPU use in the last window",
    "RSS": "Resident memory of the process (PSS when pss is on)",
    "bandwidth": "Bytes per second as DDS serialized them (bandwidth, uprobe)",
    "drops": "flux: publishes refused for a full channel or an oversized message",
    "record": "flux bag: messages the recorder dropped",
    "ambiguous": "Takes not paired with a publish: two publishers sent the same stamp",
    "hop": "Publish to take, since the start or Reset",
    "age": "Header stamp to publish",
    "pub to DDS": "publish() call to the start of the DDS write (dds)",
    "DDS write": "Time inside the DDS write call (dds)",
    "rmw publish": "Time inside the rmw_publish call (rmw)",
    "rmw take": "Time inside the rmw_take_with_info calls that took a message (rmw)",
    "loss %": "Messages published but not taken by this subscription, of all",
    "recv/pub": "Takes over the publishes of the observed publishers in the last window; - when "
    "not connected or when it took more than they sent. Transport loss and queue overflow "
    "together",
    "msg size": "Bytes per message: bandwidth over pub Hz (bandwidth); a warning when it exceeds the "
    "publisher's Fast DDS shared memory segment",
    "seq lost": "Publication sequence numbers skipped between takes in the last window: lost on "
    "the way or dropped by the history, not told apart (loss; not with Cyclone DDS)",
    "DDS lost": "Samples lost on the way to this reader in the last window, Fast DDS and Cyclone "
    "DDS (loss)",
    "evicted": "Samples the reader's history dropped before they were taken: depth or lifespan "
    "(loss, Fast DDS)",
    "publisher QoS": "The different QoS of the publishers orma saw made",
    "QoS": "The QoS the rmw gave it: reliability, durability, history and depth. - when orma did "
    "not see it made (an uprobe attached to a running process)",
    "lost": "Messages published but not taken by this subscription: seq lost where there is one",
    "intra %": "Messages taken through rclcpp intra-process, not DDS",
    "wake": "Publish to the subscriber thread's wake (rcl_wait return)",
    "busy %": "Wall time the executor spent in callbacks",
    "on-CPU %": "busy % less the time callbacks were off the CPU (sched)",
    "wait": "One wait of the executor for work",
    "dispatch": "Wake of the executor to the start of the callback",
    "in cb": "CPU use of the thread inside callbacks",
    "sched": "Runnable to running: time the thread waited for a CPU (sched)",
    "futex": "Time blocked in futex: mutex and condition waits (futex, ormad)",
    "policy": "Scheduling policy; FIFO and RR show their real-time priority",
    "calls Hz": "CUDA driver calls per second",
    "launch Hz": "Kernel launches per second",
    "memcpy": "Bytes per second copied by the cuMemcpy calls",
    "alloc Hz": "GPU and pinned memory allocations and frees per second",
    "errors": "CUDA calls that returned an error",
    "gpu mem": "GPU memory the process holds, from the allocations orma saw",
    "sync": "Time inside stream, context and event synchronize calls",
    "pinned": "Page-locked host memory the process holds",
    "register Hz": "cuMemHostRegister and unregister calls per second",
    "memory": "Kind of memory the copy touched: pageable, pinned, device, unknown",
    "rate": "Bytes per second copied with that kind of memory",
    "sync GB/s": "Bandwidth of the synchronous copies: bytes / time in the call",
    "async call": "Mean time an asynchronous copy call took to return",
}


def make_table(headers, stretch=(0,)):
    """Name columns in `stretch` share the width the number columns leave."""
    table = QTableWidget(0, len(headers))
    table.setHorizontalHeaderLabels(headers)
    for c, head in enumerate(headers):
        first = head.split("\n")[0]
        tip = HEAD_TIPS.get(first) or HEAD_TIPS.get(first.split(" ")[0])
        if tip:
            table.horizontalHeaderItem(c).setToolTip(tip)
    table.setEditTriggers(QAbstractItemView.EditTrigger.NoEditTriggers)
    table.setSelectionBehavior(QAbstractItemView.SelectionBehavior.SelectRows)
    table.setSelectionMode(QAbstractItemView.SelectionMode.SingleSelection)
    table.verticalHeader().setVisible(False)
    header = table.horizontalHeader()
    header.setSectionResizeMode(QHeaderView.ResizeMode.Interactive)
    header.setStretchLastSection(False)
    header.sectionClicked.connect(lambda _: table.clearSelection())
    table.stretch = stretch
    # The header of a selected row's columns would turn bold, every column for a row selection.
    table.horizontalHeader().setHighlightSections(False)
    return table


STATUS = Qt.ItemDataRole.UserRole + 2


def _fill(item, key, text, status):
    item.setText(text)
    item.setData(SORT, sort_key(text))
    item.setData(KEY, key)
    item.setData(STATUS, status)
    item.setIcon(icon(status) if status is not None else QIcon())
    item.setToolTip(text)
    item.setTextAlignment(
        RIGHT
        if sort_key(text)[0] < 2
        else int(Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter)
    )


def set_rows(table, rows):
    """`rows` are (key, cells); a cell is text or (text, status). The key goes on every item.
    A row whose key stays keeps its items, and only the cells whose text changed are written:
    rewriting every item each window took most of the UI thread on large tables."""
    header = table.horizontalHeader()
    # The selected row and the scroll stay on the same entity across windows.
    selected = selected_key(table)
    scroll = table.verticalScrollBar().value()
    # Sorting while filling moves rows under the indices being written.
    sortable = table.isSortingEnabled()
    table.setSortingEnabled(False)
    wanted = {key for key, _ in rows}
    # An unsorted table shows the rows in the order given, and repeated keys are rows each.
    fresh = not sortable or len(wanted) != len(rows)
    if fresh:
        table.setRowCount(0)
    gone = [r for r in range(table.rowCount()) if row_key(table, r) not in wanted]
    for r in reversed(gone):
        table.removeRow(r)
    at = {row_key(table, r): r for r in range(table.rowCount())}
    widened = set()
    for key, cells in rows:
        r = None if fresh else at.get(key)
        if r is None:
            r = table.rowCount()
            table.insertRow(r)
            at[key] = r
        for c, cell in enumerate(cells):
            text, status = cell if isinstance(cell, tuple) else (cell, None)
            text = str(text)
            item = table.item(r, c)
            if item is None:
                item = SortItem()
                _fill(item, key, text, status)
                table.setItem(r, c, item)
                widened.add(c)
            elif item.text() != text or item.data(STATUS) != status:
                if len(text) > len(item.text()):
                    widened.add(c)
                _fill(item, key, text, status)
    table.setSortingEnabled(sortable)
    if widened:
        grow_columns(header, table.sizeHintForColumn, widened)
    spare = table.viewport().width() - header.length()
    if spare > 0 and table.stretch:
        for c in table.stretch:
            header.resizeSection(c, header.sectionSize(c) + spare // len(table.stretch))
    if selected is not None:
        for r in range(table.rowCount()):
            if row_key(table, r) == selected:
                table.selectRow(r)
                break
    table.verticalScrollBar().setValue(scroll)


def row_key(table, row):
    item = table.item(row, 0)
    return None if item is None else item.data(KEY)


def selected_key(table):
    rows = table.selectionModel().selectedRows()
    return row_key(table, rows[0].row()) if rows else None


def quantile(counts, q, top):
    """The log2 histogram's quantile, interpolated in its bucket and capped at `top`, as
    orma-collectd computes a window's."""
    n = sum(counts)
    rank = min(max(math.ceil(q * n), 1), n)
    below = 0
    for i, c in enumerate(counts):
        if below + c >= rank:
            lo = 0 if i == 0 else 1 << i
            return min(lo + int(((2 << i) - lo) * (rank - below) / c), top)
        below += c
    return top


class Since:
    """Latency distributions summed over every window since the view started or was reset."""

    def __init__(self):
        self.reset()

    def reset(self):
        self.hists = {}
        self.maxes = {}

    # Latency fields per entity list: their maxima count while their tab is not in view.
    FIELDS = {
        "callbacks": ("duration",),
        "topics": ("hop",),
        "subscriptions": ("hop", "wake"),
        "executors": ("wait", "dispatch"),
        "threads": ("cpu_wait",),
    }

    def add(self, w):
        for kind, fields in self.FIELDS.items():
            for e in w.get(kind, []):
                for field in fields:
                    if e.get(field) is not None:
                        key = (e["id"], field)
                        self.maxes[key] = max(self.maxes.get(key, 0), e[field]["max_ns"])
        for entity, fields in (w.get("hists") or {}).items():
            for field, h in fields.items():
                old = self.hists.get((entity, field))
                counts = h["counts"]
                self.hists[(entity, field)] = (
                    counts if old is None else [a + b for a, b in zip(old, counts)]
                )

    def lat(self, entity, field, window):
        """p50, p90, p99 and max since the start; the window's own when it sent no histogram."""
        key = (entity, field)
        counts = self.hists.get(key)
        if not counts or not any(counts):
            return lat(window)
        top = self.maxes.get(key, 0)
        return [ns(quantile(counts, q, top)) for q in (0.5, 0.9, 0.99)] + [ns(top)]
