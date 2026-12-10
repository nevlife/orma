"""rqt_orma without rqt, for a computer without ROS (a laptop): `orma-app`. The window lists the
hosts whose orma-relay mDNS finds and shows the one selected. Needs zeroconf, and PySide6 where
python_qt_binding is missing."""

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
    description = "List the hosts whose orma-relay mDNS finds and show the one selected."
    argparse.ArgumentParser(prog="orma-app", description=description).parse_args()
    qt_binding()
    from python_qt_binding.QtWidgets import QApplication

    from .devices import Window

    app = QApplication(sys.argv[:1])
    window = Window()
    window.resize(1600, 1000)
    window.show()
    code = app.exec()
    window.shutdown()
    sys.exit(code)


if __name__ == "__main__":
    main()
