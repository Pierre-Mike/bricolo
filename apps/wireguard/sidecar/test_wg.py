"""Tests for wg.py: `python3 -m unittest` in this folder."""

import ipaddress
import unittest

import wg

KEY = "A" * 43 + "="
CONF = f"""[Interface]
# Bouncing = 6
PrivateKey = {KEY}
Address = 10.2.0.2/32, 2a07:b944::2:2/128
DNS = 10.2.0.1, 2a07:b944::2:1

[Peer]
# US-MA#215
PublicKey = {KEY}
AllowedIPs = 0.0.0.0/0, ::/0
Endpoint = 62.93.176.131:51820
PersistentKeepalive = 25
"""


def nets(*items):
    return [ipaddress.ip_network(i) for i in items]


class SettingsTest(unittest.TestCase):
    def test_defaults_when_empty(self):
        self.assertEqual(wg.parse_settings(""), wg.DEFAULT_SETTINGS)

    def test_round_trip(self):
        s = dict(wg.DEFAULT_SETTINGS, server="US-NY-837", ping_ms=750, best_margin=0.3)
        self.assertEqual(wg.parse_settings(wg.render_settings(s)), s)

    def test_unknown_keys_ignored_and_comments(self):
        s = wg.parse_settings('server = "X-1"  # mine\nnope = 3\nping_ms = 250\n')
        self.assertEqual((s["server"], s["ping_ms"]), ("X-1", 250))
        self.assertNotIn("nope", s)

    def test_update_validates(self):
        s = wg.update_settings(wg.DEFAULT_SETTINGS, {"ping_ms": "900"})
        self.assertEqual(s["ping_ms"], 900)
        for bad in ({"nope": 1}, {"ping_ms": 10}, {"ping_ms": "x"}, {"server": "../etc/x"}):
            with self.assertRaises(ValueError):
                wg.update_settings(wg.DEFAULT_SETTINGS, bad)


class ServerTest(unittest.TestCase):
    def test_server_name(self):
        self.assertEqual(wg.server_name("/x/wg-US-MA-215.conf"), "US-MA-215")
        self.assertEqual(wg.server_name("glinet-US-FREE-43.conf"), "glinet-US-FREE-43")
        with self.assertRaises(ValueError):
            wg.server_name("bad name.conf")

    def test_endpoint_and_ipv6(self):
        self.assertEqual(wg.endpoint_host(CONF), "62.93.176.131")
        self.assertEqual(wg.endpoint_host("Endpoint = [2a02::10]:51820"), "2a02::10")
        self.assertTrue(wg.has_ipv6_address(CONF))
        self.assertFalse(wg.has_ipv6_address("Address = 10.2.0.2/32"))

    def test_check_server_conf(self):
        wg.check_server_conf(CONF)
        with self.assertRaises(ValueError):
            wg.check_server_conf("[Interface]\nPrivateKey = x\n")


class RoutesTest(unittest.TestCase):
    def test_parse_routes(self):
        self.assertEqual(wg.parse_routes("# c\n10.0.0.0/8\n\n2603:1000::/24 # x\n"),
                         nets("10.0.0.0/8", "2603:1000::/24"))
        with self.assertRaises(ValueError):
            wg.parse_routes("10.0.0.0/8\nnot-a-range\n")

    def test_combine_replaces_allowed_and_drops_dns(self):
        out = wg.combine(CONF, nets("10.2.0.1/32", "52.96.0.0/12", "2603:1000::/24"))
        self.assertNotIn("DNS", out)
        self.assertNotIn("0.0.0.0/0", out)
        self.assertIn("AllowedIPs = 10.2.0.1/32, 52.96.0.0/12, 2603:1000::/24", out)
        self.assertIn("PrivateKey", out)
        self.assertIn("Endpoint = 62.93.176.131:51820", out)

    def test_combine_keeps_ipv6_routes_without_v6_address(self):
        conf = CONF.replace(", 2a07:b944::2:2/128", "")
        out = wg.combine(conf, nets("52.96.0.0/12", "2603:1000::/24"))
        self.assertIn("2603:1000::/24", out)  # dropped in the tunnel, never sent direct
        self.assertIn("Address = 10.2.0.2/32, " + wg.PLACEHOLDER_V6, out)
        self.assertNotIn(wg.PLACEHOLDER_V6, wg.combine(CONF, nets("2603:1000::/24")))
        self.assertNotIn(wg.PLACEHOLDER_V6, wg.combine(conf, nets("52.96.0.0/12")))

    def test_combine_chunks_long_lists(self):
        many = [ipaddress.ip_network(f"10.{i}.0.0/16") for i in range(45)]
        lines = [l for l in wg.combine(CONF, many).splitlines() if l.startswith("AllowedIPs")]
        self.assertEqual(len(lines), 3)
        self.assertTrue(all(len(l) < 600 for l in lines))

    def test_combine_all(self):
        self.assertIn("AllowedIPs = 0.0.0.0/0, ::/0", wg.combine(CONF, None))


class PingTest(unittest.TestCase):
    def test_parse_ping(self):
        out = ("5 packets transmitted, 5 packets received, 0.0% packet loss\n"
               "round-trip min/avg/max/stddev = 118.1/120.5/125.0/2.1 ms\n")
        self.assertEqual(wg.parse_ping(out), (120.5, 0.0))
        self.assertEqual(wg.parse_ping("5 packets transmitted, 0 packets received, 100.0% packet loss"), (None, 1.0))
        self.assertEqual(wg.parse_ping(""), (None, 1.0))

    def test_rank(self):
        rows = [{"name": "a", "ping_ms": 150, "loss": 0}, {"name": "b", "ping_ms": 120, "loss": 0},
                {"name": "c", "ping_ms": 90, "loss": 0.2}, {"name": "d", "ping_ms": None, "loss": 1},
                {"name": "e", "ping_ms": 100, "loss": 0}]
        self.assertEqual([r["name"] for r in wg.rank(rows, bad={"e"})], ["b", "a"])

    def test_worth_switching(self):
        self.assertTrue(wg.worth_switching(200, 150, 0.2))
        self.assertFalse(wg.worth_switching(200, 170, 0.2))
        self.assertTrue(wg.worth_switching(None, 170, 0.2))



class TrafficTest(unittest.TestCase):
    DUMP = ("privkey\tpubkey\t51820\toff\n"
            "peerkey\t(none)\t1.1.1.1:51820\t0.0.0.0/0\t1765370000\t5000000\t1000000\t25\n")

    def test_parse_transfer(self):
        self.assertEqual(wg.parse_transfer(self.DUMP), (5_000_000, 1_000_000))
        two = self.DUMP + "p2\t(none)\t2.2.2.2:51820\t10.0.0.0/8\t0\t10\t20\toff\n"
        self.assertEqual(wg.parse_transfer(two), (5_000_010, 1_000_020))
        self.assertIsNone(wg.parse_transfer("down"))
        self.assertIsNone(wg.parse_transfer(""))

    def test_average_bps(self):
        self.assertEqual(wg.average_bps((100, 0, 0), (110, 1_250_000, 125_000)), (1_000_000, 100_000))
        self.assertIsNone(wg.average_bps((100, 0, 0), (100, 10, 10)))
        self.assertIsNone(wg.average_bps((100, 500, 0), (110, 10, 0)))


class WatcherTest(unittest.TestCase):
    def test_parse_ps(self):
        ps = (" 101 /Applications/Microsoft Teams.app/Contents/MacOS/MSTeams\n"
              "102 /Applications/Microsoft Teams.app/Contents/Frameworks/x/WebView Helper --type=net\n"
              " 103 /Applications/Windows App.app/Contents/MacOS/Windows App\n"
              "104 /usr/bin/ssh host\n")
        got = wg.parse_ps(ps, wg.app_markers("Teams.app, Windows App.app"))
        self.assertEqual(got, {101: "Teams", 102: "Teams", 103: "Windows App"})

    def test_parse_lsof(self):
        out = "p101\nf12\nn192.168.1.5:5000->4.150.223.98:443\nf13\n*:5353\np103\nn[2603:1::5]:1->[2603:1026::2]:443\n"
        got = wg.parse_lsof(out)
        self.assertEqual([(p, str(i)) for p, i in got], [(101, "4.150.223.98"), (103, "2603:1026::2")])

    def test_public_and_covered(self):
        ip = ipaddress.ip_address
        self.assertFalse(wg.is_public(ip("10.2.0.1")))
        self.assertFalse(wg.is_public(ip("192.168.8.1")))
        self.assertFalse(wg.is_public(ip("fe80::1")))
        self.assertTrue(wg.is_public(ip("4.150.223.98")))
        nets = wg.parse_routes("52.96.0.0/12\n2603:1000::/24\n")
        self.assertTrue(wg.covered(ip("52.98.159.242"), nets))
        self.assertFalse(wg.covered(ip("4.150.223.98"), nets))

    def test_learn_prefix(self):
        tags = wg.load_tag_nets({"values": [
            {"name": "AzureCloud", "properties": {"addressPrefixes": ["4.144.0.0/12"]}},
            {"name": "OneDsCollector", "properties": {"addressPrefixes": ["4.150.223.96/27"]}},
            {"name": "Huge", "properties": {"addressPrefixes": ["20.0.0.0/8"]}}]})
        ip = ipaddress.ip_address
        self.assertEqual(str(wg.learn_prefix(ip("4.150.223.98"), tags)), "4.150.223.96/27")
        self.assertEqual(str(wg.learn_prefix(ip("20.1.2.3"), tags)), "20.1.2.0/24")  # /8 too broad
        self.assertEqual(str(wg.learn_prefix(ip("2603:1026:c0a:855::2"))), "2603:1026:c0a:855::/64")

if __name__ == "__main__":
    unittest.main()
