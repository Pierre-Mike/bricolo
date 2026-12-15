"""Tests for server.py: `python3 -m unittest` in this folder. No Rex needed."""

import json
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer

import server


def record(state, updated="2026-12-15T10:00:00Z", **extra):
    return {"state": state, "updated_at": updated, **extra}


class PureTest(unittest.TestCase):
    def test_unknown_state_is_idle(self):
        self.assertEqual(server.normalize_state("thinking"), "idle")

    def test_pick_most_urgent(self):
        picked = server.pick_record([record("working"), record("blocked"), record("done")])
        self.assertEqual(picked["state"], "blocked")

    def test_pick_newest_within_state(self):
        old, new = record("working", "2026-12-15T09:00:00Z"), record("working", "2026-12-15T11:00:00Z")
        self.assertIs(server.pick_record([old, new]), new)

    def test_pick_none(self):
        self.assertIsNone(server.pick_record([]))

    def test_stale_when_foreground_changed(self):
        self.assertTrue(server.is_stale(record("blocked", owner={"pid": 1}), {"pid": 2}))
        self.assertFalse(server.is_stale(record("blocked", owner={"pid": 1}), {"pid": 1}))
        self.assertFalse(server.is_stale(record("blocked"), {"pid": 2}))

    def test_status_lines(self):
        pane = server.pane_summary({"session_id": "s1", "label": "web"}, {"block_id": "b1"},
                                   record("blocked", kind="permission"), "Fix\tlogin")
        self.assertEqual(server.status_lines([pane]), "blocked\tpermission\tb1\tweb\tFix login\n")

    def test_last_lines(self):
        self.assertEqual(server.last_lines("a\nb\nc\n", 2), "b\nc\n")
        self.assertEqual(server.last_lines("   \n", 2), "")

    def test_project_name(self):
        self.assertEqual(server.project_name("/x/myapp/", ""), "myapp")
        self.assertEqual(server.project_name("/x/myapp", "web"), "web")


class HttpTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        server.ready.set()
        server.health_error = ""
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        cls.base = "http://127.0.0.1:%d" % cls.httpd.server_address[1]
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()

    def get(self, path, headers=None):
        request = urllib.request.Request(self.base + path, headers=headers or {})
        try:
            with urllib.request.urlopen(request) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            return e.code, e.read().decode()

    def test_health(self):
        self.assertEqual(json.loads(self.get("/health")[1]), {"ready": True})

    def test_needs_header(self):
        self.assertEqual(self.get("/status")[0], 403)

    def test_refuses_browsers(self):
        status, _ = self.get("/status", {"X-Bricolo": "1", "Origin": "https://evil.example"})
        self.assertEqual(status, 403)

    def test_focus_needs_block(self):
        request = urllib.request.Request(self.base + "/focus", data=b"", method="POST",
                                         headers={"X-Bricolo": "1"})
        with self.assertRaises(urllib.error.HTTPError) as caught:
            urllib.request.urlopen(request)
        self.assertEqual(caught.exception.code, 400)

    def test_capture_needs_block(self):
        self.assertEqual(self.get("/capture", {"X-Bricolo": "1"})[0], 400)


if __name__ == "__main__":
    unittest.main()
