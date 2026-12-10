"""orma_client on a reader QThread, with each server message delivered as a Qt signal."""

import socket
import threading

import orma_client
from python_qt_binding.QtCore import QThread, Signal

CLIENT = "rqt_orma"


class Connection(QThread):
    connected = Signal(dict)
    message = Signal(dict)
    lost = Signal(str)

    def __init__(self, parent=None):
        super().__init__(parent)
        self.client = None
        self._replies = {}
        self._closing = False
        self._start_daemon = False
        self._address = None
        self._lock = threading.Lock()
        self.message.connect(self._route)

    def open(self, start_daemon, address=None):
        """Connects on the reader thread to this host's orma-collectd, starting it if
        `start_daemon`, or with `address` to another host's orma-relay."""
        self._closing = False
        self._start_daemon = start_daemon
        self._address = address
        self.start()

    def run(self):
        try:
            client = orma_client.connect(CLIENT, start=self._start_daemon, address=self._address)
        except (orma_client.OrmaError, OSError) as e:
            self.lost.emit(str(e))
            return
        with self._lock:
            if self._closing:
                client.close()
                return
            self.client = client
        self.connected.emit(client.server)
        try:
            while True:
                self.message.emit(client.next_message())
        except (orma_client.OrmaError, OSError) as e:
            if not self._closing:
                self.lost.emit(str(e))

    def send(self, op, on_reply=None, on_error=None, **fields):
        id = self.client.send(op, **fields)
        if on_reply is not None or on_error is not None:
            self._replies[id] = (on_reply, on_error)
        return id

    def _route(self, message):
        """Replies and errors go to their request's callbacks; an error without one stays with
        the widget's event line."""
        on_reply, on_error = self._replies.pop(message.get("id"), (None, None))
        callback = {"reply": on_reply, "error": on_error}.get(message["type"])
        if callback is not None and not self._closing:
            callback(message)

    def drop(self):
        """After `lost`: forget the dead socket without a bye."""
        self.wait()
        if self.client is not None:
            self.client.sock.close()
        self.client = None
        self._replies.clear()

    def close(self):
        """Sends bye and nothing else: recordings belong to orma-collectd."""
        with self._lock:
            self._closing = True
            client, self.client = self.client, None
        if client is not None:
            # Wakes the reader's recv; closing the fd alone does not.
            client.sock.shutdown(socket.SHUT_RD)
            try:
                client.close()
            except OSError:
                # orma-collectd went away first: there is nobody left to say bye to.
                client.sock.close()
        self.wait()
