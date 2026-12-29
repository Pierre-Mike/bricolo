"""Tests for server.py's request guard: `python3 -m unittest` in this folder.
Importing server.py would load the model and start serving, so the tests
compile only `refused` out of the source and read the handler's methods."""

import ast
import pathlib
import unittest

TREE = ast.parse((pathlib.Path(__file__).parent / "server.py").read_text())


def load_refused():
    node = next(n for n in TREE.body if isinstance(n, ast.FunctionDef) and n.name == "refused")
    scope = {}
    exec(compile(ast.Module([node], []), "server.py", "exec"), scope)
    return scope["refused"]


refused = load_refused()


class RequestGuardTest(unittest.TestCase):
    """A web page the user visits must not drive the sidecar; the node, curl
    and scripts, which send no Origin, still do."""

    def test_refused_is_none_for_a_plain_loopback_request(self):
        for host in ("127.0.0.1:8700", "localhost:8700", "LOCALHOST:8700", "[::1]:8700"):
            self.assertIsNone(refused({"Host": host}, 8700), host)
        same = {"Host": "127.0.0.1:8700", "Origin": "http://localhost:8700", "Sec-Fetch-Site": "same-origin"}
        self.assertIsNone(refused(same, 8700))
        typed = {"Host": "127.0.0.1:8700", "Sec-Fetch-Site": "none"}
        self.assertIsNone(refused(typed, 8700))
        voice = {"Host": "127.0.0.1:8700", "X-Voice": "alba", "X-Format": "path"}
        self.assertIsNone(refused(voice, 8700))

    def test_refused_names_a_host_that_is_not_this_sidecar(self):
        for host in (None, "", "evil.example", "evil.example:8700", "127.0.0.1.evil.example:8700",
                     "127.0.0.1", "127.0.0.1:9999", "192.168.1.2:8700"):
            headers = {} if host is None else {"Host": host}
            self.assertIn("loopback only", refused(headers, 8700), host)

    def test_refused_names_a_request_from_another_site(self):
        for extra in ({"Origin": "https://evil.example"}, {"Origin": "null"},
                      {"Origin": "http://127.0.0.1:9999"}, {"Origin": "https://127.0.0.1:8700"},
                      {"Sec-Fetch-Site": "cross-site"}, {"Sec-Fetch-Site": "same-site"}):
            headers = dict({"Host": "127.0.0.1:8700"}, **extra)
            self.assertEqual(refused(headers, 8700), "cross-site request refused", extra)

    def test_every_method_asks_the_guard_first(self):
        handler = next(n for n in TREE.body if isinstance(n, ast.ClassDef) and n.name == "Handler")
        methods = [n for n in handler.body if isinstance(n, ast.FunctionDef) and n.name.startswith("do_")]
        self.assertEqual(sorted(m.name for m in methods), ["do_GET", "do_POST"])
        for method in methods:
            self.assertEqual(ast.unparse(method.body[0].test), "not self.allowed()", method.name)


if __name__ == "__main__":
    unittest.main()
