"""rqt_orma without rqt, for a computer without ROS (a laptop): `python3 -m rqt_orma.app
[ADDRESS ...]`. One window holds one view per host side by side; each connects to that host's
orma-relay. Needs PySide6 (and zeroconf to list the hosts) where python_qt_binding is missing."""

import argparse
import sys
import types


def qt_binding():
    """Where ROS's python_qt_binding is missing, PySide6 under its name. Qt 6 moved QShortcut and
    QAction from QtWidgets to QtGui; the views import them from QtWidgets as Qt 5 has them."""
    try:
        import python_qt_binding  # noqa: F401
    except ImportError:
        pass
    else:
        return
    from PySide6 import QtCore, QtGui, QtWidgets

    # PySide6 loads its classes on first access, so the module forwards lookups (PEP 562).
    widgets = types.ModuleType("python_qt_binding.QtWidgets")
    widgets.__getattr__ = lambda name: getattr(QtWidgets, name)
    widgets.QShortcut, widgets.QAction = QtGui.QShortcut, QtGui.QAction
    package = types.ModuleType("python_qt_binding")
    package.QtCore, package.QtGui, package.QtWidgets = QtCore, QtGui, widgets
    sys.modules.update(
        {
            "python_qt_binding": package,
            "python_qt_binding.QtCore": QtCore,
            "python_qt_binding.QtGui": QtGui,
            "python_qt_binding.QtWidgets": widgets,
        }
    )


def main():
    parser = argparse.ArgumentParser(prog="python3 -m rqt_orma.app")
    parser.add_argument("address", nargs="*", help="orma-relay address[:port] of a host")
    parser.add_argument(
        "--local", action="store_true", help="also offer this computer's orma-collectd"
    )
    args = parser.parse_args()
    qt_binding()
    from python_qt_binding.QtCore import Qt
    from python_qt_binding.QtWidgets import (
        QApplication,
        QMainWindow,
        QPushButton,
        QSplitter,
        QToolBar,
    )

    from .widget import OrmaWidget

    app = QApplication(sys.argv[:1])
    window = QMainWindow()
    window.setWindowTitle("orma")
    split = QSplitter(Qt.Horizontal)
    window.setCentralWidget(split)
    views = []

    def add(address=None):
        view = OrmaWidget(address=address, local=args.local)
        views.append(view)
        split.addWidget(view)

    tools = QToolBar()
    button = QPushButton("Add host")
    button.clicked.connect(lambda: add())
    tools.addWidget(button)
    window.addToolBar(tools)
    for address in args.address or [None]:
        add(address)
    window.resize(1600, 1000)
    window.show()
    code = app.exec()
    for view in views:
        view.shutdown()
    sys.exit(code)


if __name__ == "__main__":
    main()
