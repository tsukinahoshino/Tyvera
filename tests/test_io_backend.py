import selectors
import socket
import unittest
from unittest.mock import patch

from tyvera.io_backend import IOBackend


class WatchLifecycleTests(unittest.TestCase):
    def setUp(self):
        self.backend = IOBackend()
        self.addCleanup(self.backend.shutdown)
        self.stream = socket.socket()
        self.addCleanup(self.stream.close)

    def test_failed_registration_allows_retry(self):
        with patch.object(self.backend._selector, "register", side_effect=OSError):
            with self.assertRaises(OSError):
                self.backend.watch(self.stream, selectors.EVENT_READ, lambda: None)
        self.assertFalse(self.backend.has_pending)
        self.backend.watch(self.stream, selectors.EVENT_READ, lambda: None)
        self.backend.unwatch(self.stream, selectors.EVENT_READ)
        self.assertFalse(self.backend.has_pending)

    def test_invalid_event_leaves_no_pending_watch(self):
        with self.assertRaises(ValueError):
            self.backend.watch(self.stream, 0, lambda: None)
        self.assertFalse(self.backend.has_pending)
