"""Fixed-place readouts for the GPU and Host tabs: each value keeps its place and its width as it
changes or goes missing, and a percentage shows as a bar."""

from python_qt_binding.QtCore import Qt
from python_qt_binding.QtWidgets import QGridLayout, QGroupBox, QLabel, QProgressBar

RIGHT = Qt.AlignmentFlag.AlignRight | Qt.AlignmentFlag.AlignVCenter


class Readout(QGroupBox):
    """Rows under a title. `columns` are (head, sample): the sample text sets the column's width.
    A cell is text, or (percent or None, text) for a bar. Without `keep`, rows are the last
    `set_rows` call's only: a list whose members change, as the other processes do."""

    def __init__(self, title, columns, parent=None, keep=True):
        super().__init__(title, parent)
        self.columns = columns
        self.keep = keep
        self.grid = QGridLayout(self)
        self.grid.setHorizontalSpacing(12)
        for c, (head, _) in enumerate(columns):
            if head:
                label = QLabel(head)
                label.setEnabled(False)
                label.setAlignment(Qt.AlignmentFlag.AlignLeft if c == 0 else RIGHT)
                self.grid.addWidget(label, 0, c)
        self.grid.setColumnStretch(len(columns), 1)
        # Rows stay at the top when a box beside this one is taller.
        self.grid.setRowStretch(999, 1)
        self.rows = {}

    def _cell(self, c, bar):
        width = self.fontMetrics().horizontalAdvance(self.columns[c][1]) + 8
        if bar:
            widget = QProgressBar()
            widget.setRange(0, 1000)
            widget.setFixedWidth(max(width, 120))
        else:
            widget = QLabel()
            widget.setMinimumWidth(width)
            widget.setAlignment(
                Qt.AlignmentFlag.AlignLeft | Qt.AlignmentFlag.AlignVCenter if c == 0 else RIGHT
            )
        return widget

    def set_rows(self, rows):
        """`rows` are (key, cells). A row once shown keeps its place, with `-` while its key is
        missing, so a value that comes and goes does not move the others."""
        given = dict(rows)
        if not self.keep:
            for key in [k for k in self.rows if k not in given]:
                for widget in self.rows.pop(key):
                    self.grid.removeWidget(widget)
                    widget.deleteLater()
        order = list(self.rows) + [key for key, _ in rows if key not in self.rows]
        rows = [(key, given.get(key) or self._missing(key)) for key in order]
        for r, (key, cells) in enumerate(rows, 1):
            widgets = self.rows.get(key)
            if widgets is None:
                widgets = [self._cell(c, isinstance(cell, tuple)) for c, cell in enumerate(cells)]
                self.rows[key] = widgets
            for c, (widget, cell) in enumerate(zip(widgets, cells)):
                self.grid.addWidget(widget, r, c)
                if isinstance(cell, tuple):
                    pct, text = cell
                    widget.setValue(0 if pct is None else int(min(max(pct, 0), 100) * 10))
                    widget.setFormat(text)
                else:
                    widget.setText(str(cell))

    def _missing(self, key):
        """The row's name with `-` in every value cell."""
        name = self.rows[key][0].text()
        return [name] + [
            (None, "-") if isinstance(w, QProgressBar) else "-" for w in self.rows[key][1:]
        ]
