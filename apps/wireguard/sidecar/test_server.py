"""Tests for server.py with a fake helper, pinger and clock: `python3 -m unittest`."""

import json
import os
import tempfile
import threading
import time
import unittest
import urllib.error
import urllib.request
from http.server import ThreadingHTTPServer

import server
import test_wg

MS = "# ms\n10.2.0.1/32\n52.96.0.0/12\n2603:1000::/24\n"


class Fake:
    """A pretend helper + network. `dead` servers never answer through the tunnel."""

    def __init__(self):
        self.calls, self.up_on, self.dead, self.gateway_ok = [], None, set(), True
        self.ks = "off"
        self.flaky = {}  # endpoint -> how many more "up"s fail to verify
        self.blind = False
        self.ep = {}  # endpoint -> (ms, loss)
        self.rx = self.tx = 0  # the tunnel's byte counters

    def helper(self, *args):
        self.calls.append(args)
        if args[0] == "up":
            with open(args[1]) as f:
                text = f.read()
            assert "DNS" not in text and "0.0.0.0/0" not in text
            self.up_on = server.wg.endpoint_host(text)
            self.blind = self.flaky.get(self.up_on, 0) > 0
            if self.blind:
                self.flaky[self.up_on] -= 1
            return True, "up utun9"
        if args[0] == "down":
            self.up_on = None
            return True, "down"
        if args[0] == "killswitch":
            if args[1] in ("on", "off"):
                self.ks = args[1]
            return True, self.ks if args[1] == "status" else "killswitch " + args[1]
        if args[0] == "show":
            if self.up_on is None:
                return True, "down"
            return True, (f"priv\tpub\t51820\toff\n"
                          f"peer\t(none)\t{self.up_on}:51820\t0.0.0.0/0\t1\t{self.rx}\t{self.tx}\t25\n")
        return False, "?"

    def pinger(self, target):
        if self.up_on is None or self.up_on in self.dead or not self.gateway_ok or self.blind:
            return None
        return 40.0

    def ep_ping(self, host):
        return self.ep.get(host, (None, 1.0))


def make_home(servers):
    home = tempfile.mkdtemp()
    os.makedirs(os.path.join(home, "servers"))
    os.makedirs(os.path.join(home, "routes"))
    for name, ip in servers.items():
        with open(os.path.join(home, "servers", name + ".conf"), "w") as f:
            f.write(test_wg.CONF.replace("62.93.176.131", ip))
    with open(os.path.join(home, "routes", "microsoft.txt"), "w") as f:
        f.write(MS)
    with open(os.path.join(home, "routes", "microsoft.domains"), "w") as f:
        f.write("office365.com\n")
    return home


class EngineTest(unittest.TestCase):
    def setUp(self):
        self.home = make_home({"US-MA-215": "1.1.1.1", "US-NY-837": "2.2.2.2", "US-FL-316": "3.3.3.3"})
        self.fake = Fake()
        self.fake.ep = {"1.1.1.1": (130, 0), "2.2.2.2": (120, 0), "3.3.3.3": (160, 0)}
        self.now = [1000.0]
        self.e = server.Engine(home=self.home, helper=self.fake.helper, pinger=self.fake.pinger,
                               ep_ping=self.fake.ep_ping, probe=lambda h: 200.0,
                               clock=lambda: self.now[0], sleep=lambda s: None,
                               app_conns=lambda markers: self.conns, link=lambda: self.link[0])
        self.conns = []
        self.link = ["en9 172.20.10.1"]

    def silence(self):
        self.e.tick()
        self.now[0] += self.e.settings["fail_secs"]
        self.e.tick()

    def test_average_speed_from_counters(self):
        self.e.connect()
        self.assertIsNone(self.e.status()["avg_down_bps"])
        self.fake.rx, self.fake.tx = 1_000, 500
        self.e.tick()  # first reading: the baseline
        self.assertIsNone(self.e.status()["avg_down_bps"])
        self.now[0] += server.TRAFFIC_SECS
        self.fake.rx, self.fake.tx = 1_000 + 1_250_000, 500 + 125_000
        self.e.tick()
        st = self.e.status()
        self.assertEqual((st["avg_down_bps"], st["avg_up_bps"]), (1_000_000, 100_000))
        # only "show" is called for it: no ping, no probe, nothing on the network
        shows = [c for c in self.fake.calls if c[0] == "show"]
        self.assertEqual(len(shows), 2)
        # counters restart (new interface): keep the last average, new baseline
        self.now[0] += server.TRAFFIC_SECS
        self.fake.rx = self.fake.tx = 0
        self.e.tick()
        self.assertEqual(self.e.status()["avg_down_bps"], 1_000_000)
        self.e.disconnect()
        self.assertIsNone(self.e.status()["avg_down_bps"])

    def test_short_silence_is_tolerated(self):
        self.e.connect()
        self.fake.gateway_ok = False
        self.e.tick()
        self.now[0] += 10
        self.e.tick()
        self.assertEqual(self.e.status()["state"], "up")
        self.assertEqual(len([c for c in self.fake.calls if c[0] == "up"]), 1)

    def test_connect_passes_config_and_domains(self):
        self.e.connect()
        st = self.e.status()
        self.assertEqual((st["state"], st["server"], st["ms_ok"]), ("up", "US-MA-215", True))
        up = [c for c in self.fake.calls if c[0] == "up"][-1]
        self.assertEqual(up[0], "up")
        self.assertTrue(up[2].endswith("microsoft.domains"))
        self.assertEqual(oct(os.stat(up[1]).st_mode & 0o777), "0o600")
        self.assertEqual(self.e.load_settings()["wanted"], "up")

    def test_kill_switch_follows_the_tunnel(self):
        self.e.connect()
        self.assertEqual(self.fake.ks, "on")
        self.assertTrue(self.e.status()["blocking"])
        self.e.disconnect()
        self.assertEqual(self.fake.ks, "off")
        off_at = self.fake.calls.index(("killswitch", "off"))
        self.assertLess(off_at, self.fake.calls.index(("down",)))  # unblock, then go direct

    def test_kill_switch_on_even_when_connect_fails(self):
        self.fake.dead.add("1.1.1.1")
        self.e.connect()
        self.assertEqual((self.e.status()["state"], self.fake.ks), ("failed", "on"))

    def test_kill_switch_setting_off(self):
        self.e.set(kill_switch=False)
        self.e.connect()
        self.assertEqual(self.fake.ks, "off")
        self.e.set(kill_switch=True)
        self.e.apply_kill_switch()
        self.assertEqual(self.fake.ks, "on")

    def test_start_blocks_before_reconnecting(self):
        self.e.set(wanted="up")
        self.e.start()
        self.assertEqual(self.fake.calls[1], ("killswitch", "on"))

    def learned(self):
        try:
            with open(os.path.join(self.home, "routes", "learned.txt")) as f:
                return f.read()
        except FileNotFoundError:
            return ""

    def test_watcher_pins_a_direct_connection(self):
        ip = server.wg.ipaddress.ip_address
        self.e.connect()
        ups = len([c for c in self.fake.calls if c[0] == "up"])
        self.conns = [("Teams", ip("4.150.223.98")), ("Teams", ip("52.98.159.242")),  # second is covered
                      ("Teams", ip("192.168.8.1")), ("Windows App", ip("4.150.223.99"))]  # same /24
        self.e.watch()
        self.assertIn("4.150.223.0/24  # Teams reached 4.150.223.98", self.learned())
        self.assertEqual(self.learned().count("\n"), 1)
        ups_after = [c for c in self.fake.calls if c[0] == "up"]
        self.assertEqual(len(ups_after), ups + 1)
        with open(ups_after[-1][1]) as f:
            self.assertIn("4.150.223.0/24", f.read())
        st = self.e.status()
        self.assertEqual((st["caught"], st["last_catch"]), (1, "Teams → 4.150.223.0/24"))
        self.e.watch()  # now covered: nothing more
        self.assertEqual(len([c for c in self.fake.calls if c[0] == "up"]), ups + 1)

    def test_watcher_leaves_direct_ranges_alone(self):
        ip = server.wg.ipaddress.ip_address
        with open(os.path.join(self.home, "routes", "direct.txt"), "w") as f:
            f.write("# Cloudflare\n104.18.18.0/23\n")
        self.e.connect()
        self.conns = [("Teams", ip("104.18.19.203")), ("Teams", ip("4.150.223.98"))]
        self.e.watch()
        self.assertNotIn("104.18", self.learned())
        self.assertIn("4.150.223.0/24", self.learned())

    def test_watcher_idle_when_off_or_down(self):
        ip = server.wg.ipaddress.ip_address
        self.conns = [("Teams", ip("4.150.223.98"))]
        self.e.watch()  # tunnel down
        self.e.connect()
        self.e.set(app_watch=False)
        self.e.watch()
        self.assertEqual(self.learned(), "")

    def test_learned_routes_survive_a_reconnect(self):
        with open(os.path.join(self.home, "routes", "learned.txt"), "w") as f:
            f.write("4.150.223.96/27  # Teams\n")
        self.e.connect()
        up = [c for c in self.fake.calls if c[0] == "up"][-1]
        with open(up[1]) as f:
            self.assertIn("4.150.223.96/27", f.read())

    def test_disconnect(self):
        self.e.connect()
        self.e.disconnect()
        self.assertEqual(self.e.status()["state"], "down")
        self.assertEqual(self.e.load_settings()["wanted"], "down")

    def test_failed_switch_goes_back_and_marks_bad(self):
        self.e.connect()
        self.fake.dead.add("2.2.2.2")
        self.e.connect("US-NY-837")
        st = self.e.status()
        self.assertEqual((st["state"], st["server"]), ("up", "US-MA-215"))
        self.assertIn("US-NY-837 failed", st["error"])
        self.assertNotIn("US-NY-837", [r["name"] for r in self.e.best()])

    def test_first_connect_failure_is_failed_not_down(self):
        self.fake.dead.add("1.1.1.1")
        self.e.connect()
        self.assertEqual(self.e.status()["state"], "failed")
        self.assertNotEqual(self.fake.calls[-1][0], "down")  # fail closed: routes stay

    def test_tick_recovers_on_next_fastest(self):
        self.e.connect()
        self.fake.dead.add("1.1.1.1")
        self.silence()
        st = self.e.status()
        self.assertEqual((st["state"], st["server"]), ("up", "US-NY-837"))
        self.assertNotIn(("down",), self.fake.calls)  # never opened the routes

    def test_recovery_keeps_the_preference_and_goes_home(self):
        self.e.connect()
        self.fake.dead.add("1.1.1.1")
        self.silence()
        st = self.e.status()
        self.assertEqual((st["state"], st["server"], st["preferred"]), ("up", "US-NY-837", "US-MA-215"))
        self.assertEqual(self.e.load_settings()["server"], "US-MA-215")
        self.e.tick()
        self.assertEqual(self.e.status()["server"], "US-NY-837")  # too soon to go home
        self.fake.dead.discard("1.1.1.1")
        self.now[0] += server.HOME_RETRY_SECS
        self.e.tick()
        self.assertEqual(self.e.status()["server"], "US-MA-215")

    def test_go_home_stays_put_when_home_still_fails(self):
        self.e.connect()
        self.fake.dead.add("1.1.1.1")
        self.silence()
        self.now[0] += server.HOME_RETRY_SECS
        self.e.tick()
        st = self.e.status()
        self.assertEqual((st["state"], st["server"]), ("up", "US-NY-837"))

    def test_recovery_retries_the_chosen_server_first(self):
        self.e.connect()
        self.fake.flaky["1.1.1.1"] = 2  # two failed attempts, then it answers
        self.fake.gateway_ok = False
        self.e.tick()
        self.now[0] += self.e.settings["fail_secs"]
        self.fake.gateway_ok = True
        self.e.tick()
        st = self.e.status()
        self.assertEqual((st["state"], st["server"]), ("up", "US-MA-215"))

    def test_network_change_restarts_the_silence_count(self):
        self.e.connect()
        self.e.tick()
        self.fake.gateway_ok = False
        self.now[0] += self.e.settings["fail_secs"] - 1
        self.e.tick()
        self.link[0] = "en0 192.168.8.1"  # the Mac moves to another link
        self.now[0] += 2
        self.e.tick()
        self.assertEqual(self.e.status()["state"], "up")  # silence counts from the change
        self.now[0] += self.e.settings["fail_secs"]
        self.fake.gateway_ok = True
        self.fake.dead.add("1.1.1.1")
        self.e.tick()
        self.assertEqual(self.e.status()["server"], "US-NY-837")  # now it recovers

    def test_tick_fails_closed_when_nothing_answers(self):
        self.e.connect()
        self.fake.gateway_ok = False
        self.silence()
        self.assertEqual(self.e.status()["state"], "failed")
        self.assertNotIn(("down",), self.fake.calls)

    def test_failed_retries_after_a_minute(self):
        self.e.connect()
        self.fake.gateway_ok = False
        self.silence()
        self.fake.gateway_ok = True
        self.e.tick()
        self.assertEqual(self.e.status()["state"], "failed")  # too soon
        self.now[0] += 61
        self.e.tick()
        self.assertEqual(self.e.status()["state"], "up")

    def test_best_ranks_by_endpoint_ping(self):
        self.assertEqual([r["name"] for r in self.e.best()], ["US-NY-837", "US-MA-215", "US-FL-316"])

    def test_auto_best_needs_a_margin(self):
        self.e.set(auto_best_hours=2)
        self.e.connect()
        self.now[0] += 2 * 3600 + 1
        self.e.tick()
        self.assertEqual(self.e.status()["server"], "US-MA-215")  # 120 vs 130: not 20% better
        self.fake.ep["2.2.2.2"] = (60, 0)
        self.now[0] += 2 * 3600 + 1
        self.e.tick()
        self.assertEqual(self.e.status()["server"], "US-NY-837")

    def test_start_adopts_or_reconnects(self):
        self.e.set(wanted="up")
        self.fake.up_on = "1.1.1.1"
        self.e.start()
        self.assertEqual(self.e.status()["state"], "up")

    def test_import(self):
        src = os.path.join(tempfile.mkdtemp(), "wg-US-TX-9.conf")
        with open(src, "w") as f:
            f.write(test_wg.CONF)
        self.assertEqual(self.e.import_server(src), "US-TX-9")
        self.assertIn("US-TX-9", [s["name"] for s in self.e.servers()])
        with self.assertRaises(ValueError):
            self.e.import_server("relative.conf")


class HttpTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.fake = Fake()
        home = make_home({"US-MA-215": "1.1.1.1"})
        server.ENGINE = server.Engine(home=home, helper=cls.fake.helper, pinger=cls.fake.pinger,
                                      ep_ping=lambda h: (100.0, 0.0), probe=lambda h: 200.0,
                                      sleep=lambda s: None, app_conns=lambda m: [], link=lambda: None)
        cls.httpd = ThreadingHTTPServer(("127.0.0.1", 0), server.Handler)
        cls.base = "http://127.0.0.1:%d" % cls.httpd.server_address[1]
        threading.Thread(target=cls.httpd.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.httpd.shutdown()

    def call(self, method, path, body=None):
        data = json.dumps(body).encode() if body is not None else None
        req = urllib.request.Request(self.base + path, data=data, method=method)
        try:
            with urllib.request.urlopen(req) as r:
                return r.status, json.loads(r.read())
        except urllib.error.HTTPError as err:
            return err.code, err.read().decode()

    def wait_state(self, state):
        for _ in range(50):
            if self.call("GET", "/status")[1]["state"] == state:
                return True
            time.sleep(0.02)
        return False

    def test_flow(self):
        self.assertEqual(self.call("GET", "/health"), (200, {"ready": True}))
        self.assertEqual(self.call("GET", "/servers")[1]["servers"][0]["name"], "US-MA-215")
        self.assertEqual(self.call("POST", "/up", {})[0], 200)
        self.assertTrue(self.wait_state("up"))
        self.assertEqual(self.call("GET", "/best")[1]["ranked"][0]["name"], "US-MA-215")
        self.assertEqual(self.call("POST", "/down", {})[0], 200)
        self.assertTrue(self.wait_state("down"))

    def test_errors(self):
        self.assertEqual(self.call("POST", "/up", {"server": "nope"})[0], 404)
        self.assertEqual(self.call("PUT", "/settings", {"ping_ms": 5})[0], 400)
        self.assertEqual(self.call("POST", "/import", {"path": "/no/such.conf"})[0], 400)
        self.assertEqual(self.call("GET", "/nope")[0], 404)
        self.assertEqual(self.call("PUT", "/settings", {"ping_ms": 600})[1]["ping_ms"], 600)
        self.assertIs(self.call("PUT", "/settings", {"kill_switch": False})[1]["kill_switch"], False)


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
            code, body = self.status("POST", "/down", headers)
            self.assertEqual(code, 403, headers)
            self.assertIn("error", json.loads(body))

    def test_a_page_cannot_change_settings(self):
        code, _ = self.status("PUT", "/settings", {"Origin": "https://evil.example"})
        self.assertEqual(code, 403)

    def test_a_plain_or_same_origin_request_is_answered(self):
        self.assertEqual(self.status("GET", "/health", {})[0], 200)
        own = {"Origin": f"http://127.0.0.1:{self.port}", "Sec-Fetch-Site": "same-origin"}
        self.assertEqual(self.status("GET", "/health", own)[0], 200)


if __name__ == "__main__":
    unittest.main()
