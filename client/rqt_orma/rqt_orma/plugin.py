import sys

from rclpy.signals import (
    SignalHandlerOptions,
    get_current_signal_handlers_options,
    install_signal_handlers,
    uninstall_signal_handlers,
)
from rqt_gui.main import Main
from rqt_gui_py.plugin import Plugin

from .widget import OrmaWidget


def leave_sigint_to_qt_gui():
    """qt_gui's SIGINT handler closes rqt, and closing the plugin says bye.

    rclpy's own handler (rclpy 10.0.11) wakes rqt_gui_py's spinner before it shuts the context,
    so the spinner's next wait set can fail, and an exception out of a QThread aborts rqt.
    """
    options = get_current_signal_handlers_options()
    if options in (SignalHandlerOptions.ALL, SignalHandlerOptions.SIGINT):
        uninstall_signal_handlers()
        if options == SignalHandlerOptions.ALL:
            install_signal_handlers(SignalHandlerOptions.SIGTERM)


class Orma(Plugin):
    def __init__(self, context):
        super().__init__(context)
        leave_sigint_to_qt_gui()
        self.setObjectName("Orma")
        self._widget = OrmaWidget()
        if context.serial_number() > 1:
            self._widget.setWindowTitle(f"orma ({context.serial_number()})")
        context.add_widget(self._widget)

    def shutdown_plugin(self):
        self._widget.shutdown()

    # The host each instance shows is kept in the perspective, so that a layout of several
    # instances, one per host, comes back as it was.
    def save_settings(self, plugin_settings, instance_settings):
        instance_settings.set_value("address", self._widget.address or "")

    def restore_settings(self, plugin_settings, instance_settings):
        address = instance_settings.value("address", "")
        if address:
            self._widget.set_address(address)


def main():
    sys.exit(Main().main(sys.argv, standalone="rqt_orma.plugin.Orma"))
