"""The hosts whose orma-relay announces itself with mDNS (`_orma._tcp`). Without the zeroconf
package the list stays empty; rqt_orma's `host` box still takes `address:port` typed in."""

from python_qt_binding.QtCore import QObject, Signal

SERVICE = "_orma._tcp.local."


class Hosts(QObject):
    # [(name, "address:port")], sorted by name; emitted from zeroconf's thread, so queued.
    changed = Signal(list)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.found = {}
        try:
            from zeroconf import ServiceBrowser, Zeroconf
        except ImportError:
            self.zeroconf = None
            return
        self.zeroconf = Zeroconf()
        self.browser = ServiceBrowser(self.zeroconf, SERVICE, handlers=[self._on_change])

    def available(self):
        return self.zeroconf is not None

    def _on_change(self, zeroconf, service_type, name, state_change):
        from zeroconf import IPVersion, ServiceStateChange

        if state_change is ServiceStateChange.Removed:
            self.found.pop(name, None)
        else:
            info = zeroconf.get_service_info(service_type, name, timeout=2000)
            if info is None:
                return
            addresses = [
                a for a in info.parsed_addresses(IPVersion.V4Only) if not a.startswith("127.")
            ]
            if not addresses:
                return
            self.found[name] = (name.removesuffix("." + SERVICE), f"{addresses[0]}:{info.port}")
        self.changed.emit(sorted(self.found.values()))

    def close(self):
        if self.zeroconf is not None:
            self.zeroconf.close()
