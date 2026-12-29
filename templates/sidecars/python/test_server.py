"""Tests for server.py: `python3 -m unittest` in this folder."""

import json
import threading
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer

import server


class ProcessTest(unittest.TestCase):
    def test_process(self):
        self.assertEqual(server.process("abc"), "ABC")


class HttpTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        server.warm_up()
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        cls.base = "http://127.0.0.1:%d" % cls.httpd.server_address[1]
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()

    def test_health(self):
        with urllib.request.urlopen(self.base + "/health") as r:
            self.assertEqual(json.load(r), {"ready": True})

    def test_post_process(self):
        request = urllib.request.Request(self.base + "/process", data="héllo".encode(), method="POST")
        with urllib.request.urlopen(request) as r:
            self.assertEqual(r.read().decode(), "HÉLLO")


class RequestGuardTest(unittest.TestCase):
    """A web page the user visits must not drive the sidecar; the node, curl
    and scripts, which send no Origin, still do."""

    @classmethod
    def setUpClass(cls):
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        cls.port = cls.httpd.server_address[1]
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()

    def status(self, method, path, headers):
        request = urllib.request.Request(
            f"http://127.0.0.1:{self.port}{path}", data=b"" if method == "POST" else None,
            headers=headers, method=method)
        try:
            with urllib.request.urlopen(request) as r:
                return r.status, r.read().decode()
        except urllib.error.HTTPError as e:
            with e:
                return e.code, e.read().decode()

    def test_refused_is_none_for_a_plain_loopback_request(self):
        for host in ("127.0.0.1:8700", "localhost:8700", "LOCALHOST:8700", "[::1]:8700"):
            self.assertIsNone(server.refused({"Host": host}, 8700), host)
        same = {"Host": "127.0.0.1:8700", "Origin": "http://localhost:8700", "Sec-Fetch-Site": "same-origin"}
        self.assertIsNone(server.refused(same, 8700))
        typed = {"Host": "127.0.0.1:8700", "Sec-Fetch-Site": "none"}
        self.assertIsNone(server.refused(typed, 8700))

    def test_refused_names_a_host_that_is_not_this_sidecar(self):
        for host in (None, "", "evil.example", "evil.example:8700", "127.0.0.1.evil.example:8700",
                     "127.0.0.1", "127.0.0.1:9999", "192.168.1.2:8700"):
            headers = {} if host is None else {"Host": host}
            self.assertIn("loopback only", server.refused(headers, 8700), host)

    def test_refused_names_a_request_from_another_site(self):
        for extra in ({"Origin": "https://evil.example"}, {"Origin": "null"},
                      {"Origin": "http://127.0.0.1:9999"}, {"Origin": "https://127.0.0.1:8700"},
                      {"Sec-Fetch-Site": "cross-site"}, {"Sec-Fetch-Site": "same-site"}):
            headers = dict({"Host": "127.0.0.1:8700"}, **extra)
            self.assertEqual(server.refused(headers, 8700), "cross-site request refused", extra)

    def test_a_cross_site_request_gets_403(self):
        for headers in ({"Origin": "https://evil.example"}, {"Sec-Fetch-Site": "cross-site"},
                        {"Host": f"evil.example:{self.port}"}):
            code, body = self.status("POST", "/process", headers)
            self.assertEqual(code, 403, headers)
            self.assertIn("error", json.loads(body))

    def test_a_plain_or_same_origin_request_is_answered(self):
        self.assertEqual(self.status("GET", "/health", {})[0], 200)
        own = {"Origin": f"http://127.0.0.1:{self.port}", "Sec-Fetch-Site": "same-origin"}
        self.assertEqual(self.status("GET", "/health", own)[0], 200)


if __name__ == "__main__":
    unittest.main()
