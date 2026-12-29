#!/usr/bin/env python3
"""wireguard: a bricolo sidecar that runs a WireGuard tunnel in the background.

    GET  /health    {"ready": true}
    GET  /status    wanted, state (up|down|connecting|failed), server, routes,
                    since, ping_ms, ms_ok, ms_ms, error,
                    avg_down_bps, avg_up_bps (average since the tunnel came up)
    POST /up        {} or {"server": "US-NY-837"}: connect (async, answers at once)
    POST /down      disconnect (async)
    GET  /servers   {"servers": [{"name", "endpoint"}]}
    GET  /best      {"ranked": [{"name", "ping_ms", "loss"}]}, fastest first
    POST /import    {"path": "/abs/file.conf"} -> {"name"}
    GET  /settings  the settings; PUT /settings with a partial JSON object

The app watcher looks at the connections of the apps in the "apps" setting every
watch_secs. One that leaves outside the tunnel gets its range added to
routes/learned.txt and to the running tunnel, in place, so the app's next
connection there goes through the tunnel (and the kill switch covers it).
Ranges in routes/direct.txt are fine to reach directly: the watcher never pins them.

Data lives in $WG_HOME (default ~/.config/bricolo/wireguard): settings.toml,
servers/*.conf, routes/<name>.txt and routes/<name>.domains. The tunnel itself
is brought up and down by the root-owned helper /usr/local/sbin/bricolo-wg,
through a passwordless sudo rule (see ../helper/install.sh).
"""

import json
import os
import re
import shutil
import socket
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

import wg

HOST = "127.0.0.1"
PORT = int(os.environ.get("SIDECAR_PORT", "8810"))
HOME = os.path.expanduser(os.environ.get("WG_HOME", "~/.config/bricolo/wireguard"))
HELPER = os.environ.get("WG_HELPER", "/usr/local/sbin/bricolo-wg")
PING = "/sbin/ping"
MAX_BODY = 64 * 1024
VERIFY_SECS = 10
RETRY_FAILED_SECS = 60
LINK_SETTLE_SECS = 5      # after a network change, wait this long before judging the tunnel
SAME_SERVER_TRIES = 3     # recovery retries the chosen server this often before trying others
HOME_RETRY_SECS = 300     # while on a fallback server, try the chosen one again this often
TRAFFIC_SECS = 10         # read the tunnel's byte counters this often (local, no traffic)


def log(msg):
    print(time.strftime("%H:%M:%S"), msg, file=sys.stderr, flush=True)


# ---- the outside world (replaced in tests) ----

def run_helper(*args):
    try:
        p = subprocess.run(["sudo", "-n", HELPER, *args], capture_output=True, text=True, timeout=180)
    except subprocess.TimeoutExpired:
        return False, "helper timed out"
    except OSError as e:
        return False, str(e)
    out = (p.stdout + p.stderr).strip()
    if p.returncode != 0:
        if "password is required" in out:
            out = "helper not installed: run sudo helper/install.sh"
        return False, out
    return True, out


def icmp_ping(target):
    try:
        p = subprocess.run([PING, "-n", "-c", "1", "-W", "1000", target], capture_output=True, text=True, timeout=3)
    except (subprocess.TimeoutExpired, OSError):
        return None
    m = re.search(r"time=([\d.]+) ms", p.stdout)
    return float(m.group(1)) if m else None


def endpoint_ping(host):
    try:
        p = subprocess.run([PING, "-n", "-q", "-c", "5", "-i", "0.2", "-W", "1000", host],
                           capture_output=True, text=True, timeout=10)
    except (subprocess.TimeoutExpired, OSError):
        return None, 1.0
    return wg.parse_ping(p.stdout)


def list_app_conns(markers):
    """[(app label, remote ip)] for the connected sockets of the watched apps."""
    try:
        ps = subprocess.run(["/bin/ps", "-axo", "pid=,command="], capture_output=True, text=True, timeout=5)
        pids = wg.parse_ps(ps.stdout, markers)
        if not pids:
            return []
        lsof = subprocess.run(["/usr/sbin/lsof", "-nP", "-a", "-i", "-p", ",".join(map(str, pids)), "-F", "pn"],
                              capture_output=True, text=True, timeout=10)
    except (subprocess.TimeoutExpired, OSError):
        return []
    return [(pids[pid], ip) for pid, ip in wg.parse_lsof(lsof.stdout) if pid in pids]


def default_link():
    """'en0 172.20.10.1': the interface and gateway of the default route, or None."""
    try:
        p = subprocess.run(["/sbin/route", "-n", "get", "default"], capture_output=True, text=True, timeout=3)
    except (subprocess.TimeoutExpired, OSError):
        return None
    iface = re.search(r"interface:\s*(\S+)", p.stdout)
    gw = re.search(r"gateway:\s*(\S+)", p.stdout)
    return f"{iface.group(1)} {gw.group(1) if gw else '-'}" if iface else None


def tcp_probe(host, port=443, timeout=5):
    start = time.monotonic()
    try:
        with socket.create_connection((host, port), timeout=timeout):
            return (time.monotonic() - start) * 1000
    except OSError:
        return None


# ---- the engine ----

class Engine:
    def __init__(self, home=HOME, helper=run_helper, pinger=icmp_ping, ep_ping=endpoint_ping,
                 probe=tcp_probe, clock=time.time, sleep=time.sleep, app_conns=list_app_conns,
                 link=default_link):
        self.home, self.helper, self.pinger, self.ep_ping = home, helper, pinger, ep_ping
        self.app_conns, self.link = app_conns, link
        self.link_seen, self.link_changed_at, self.last_home = None, 0, 0
        self.probe, self.clock, self.sleep = probe, clock, sleep
        self.lock = threading.Lock()          # guards the fields below
        self.action = threading.Lock()        # one connect/disconnect/recover at a time
        self.settings = self.load_settings()
        self.state, self.since, self.error = "down", None, None
        self.live = None                      # the server the tunnel is verified up on
        self.ping_ms, self.ms_ok, self.ms_ms, self.ms_checked = None, None, None, 0
        self.last_ok, self.last_retry, self.last_best = self.clock(), 0, self.clock()
        self.bad = {}                         # server -> unix time it stops being bad
        self.blocking = False                 # the firewall kill switch is loaded
        self.nets = None                      # the tunnel's routes, learned ones included
        self.tags = None                      # Microsoft's ranges, to size a pinned range
        self.caught, self.last_catch, self.last_watch = 0, None, 0
        self.traffic_base, self.avg, self.last_traffic = None, None, 0
        self.stop = threading.Event()

    # ---- settings and files ----
    def path(self, *parts):
        return os.path.join(self.home, *parts)

    def load_settings(self):
        try:
            with open(self.path("settings.toml")) as f:
                return wg.parse_settings(f.read())
        except FileNotFoundError:
            return dict(wg.DEFAULT_SETTINGS)

    def save_settings(self):
        os.makedirs(self.home, exist_ok=True)
        tmp = self.path("settings.toml.tmp")
        with open(tmp, "w") as f:
            f.write(wg.render_settings(self.settings))
        os.replace(tmp, self.path("settings.toml"))

    def set(self, **changes):
        with self.lock:
            self.settings = wg.update_settings(self.settings, changes)
            self.save_settings()
            return dict(self.settings)

    def servers(self):
        out = []
        folder = self.path("servers")
        for f in sorted(os.listdir(folder)) if os.path.isdir(folder) else []:
            if f.endswith(".conf"):
                with open(os.path.join(folder, f)) as fh:
                    out.append({"name": f[:-5], "endpoint": wg.endpoint_host(fh.read())})
        return out

    def import_server(self, src):
        src = os.path.expanduser(src)
        if not os.path.isabs(src) or not os.path.isfile(src):
            raise ValueError(f"no such file: {src}")
        name = wg.server_name(src)
        with open(src) as f:
            wg.check_server_conf(f.read())
        os.makedirs(self.path("servers"), mode=0o700, exist_ok=True)
        dst = self.path("servers", name + ".conf")
        shutil.copyfile(src, dst)
        os.chmod(dst, 0o600)
        log(f"imported {name} from {src}")
        return name

    def load_nets(self):
        """The routes list plus what the app watcher learned; None for all traffic."""
        routes = self.settings["routes"]
        if routes == wg.ROUTES_ALL:
            return None
        with open(self.path("routes", routes + ".txt")) as f:
            nets = wg.parse_routes(f.read())
        try:
            with open(self.path("routes", "learned.txt")) as f:
                nets += [n for n in wg.parse_routes(f.read()) if n not in nets]
        except FileNotFoundError:
            pass
        return nets

    def direct_nets(self):
        """Ranges the watcher leaves alone (routes/direct.txt), read each time so edits apply."""
        try:
            with open(self.path("routes", "direct.txt")) as f:
                return wg.parse_routes(f.read())
        except (OSError, ValueError):
            return []

    def tag_nets(self):
        if self.tags is None:
            try:
                with open(self.path("routes", "servicetags.json")) as f:
                    self.tags = wg.load_tag_nets(json.load(f))
            except (OSError, ValueError):
                self.tags = []
        return self.tags

    def build_config(self, server):
        with open(self.path("servers", server + ".conf")) as f:
            conf = f.read()
        nets, domains = self.load_nets(), None
        self.nets = nets
        if nets is not None:
            d = self.path("routes", self.settings["routes"] + ".domains")
            domains = d if os.path.isfile(d) else None
        os.makedirs(self.path("run"), mode=0o700, exist_ok=True)
        out = self.path("run", "bricolo.conf")
        fd = os.open(out, os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
        with os.fdopen(fd, "w") as f:
            f.write(wg.combine(conf, nets))
        return out, domains

    # ---- status ----
    def status(self):
        with self.lock:
            return {
                "wanted": self.settings["wanted"], "state": self.state,
                # the server in use; "preferred" is the one chosen, which recovery
                # may have left for a while
                "server": self.live or self.settings["server"], "preferred": self.settings["server"],
                "routes": self.settings["routes"],
                "since": int(self.since) if self.since else None,
                "ping_ms": round(self.ping_ms, 1) if self.ping_ms is not None else None,
                "ms_ok": self.ms_ok,
                "ms_ms": round(self.ms_ms, 1) if self.ms_ms is not None else None,
                "error": self.error,
                "kill_switch": self.settings["kill_switch"], "blocking": self.blocking,
                "app_watch": self.settings["app_watch"],
                "caught": self.caught, "last_catch": self.last_catch,
                "avg_down_bps": round(self.avg[0]) if self.avg else None,
                "avg_up_bps": round(self.avg[1]) if self.avg else None,
            }

    def _state(self, state, error=None, live=None):
        with self.lock:
            if state != self.state:
                log(f"state {self.state} -> {state}" + (f" ({error})" if error else ""))
            if state == "up" and (self.state != "up" or live != self.live):
                self.since = self.clock()
                self.traffic_base, self.avg, self.last_traffic = None, None, 0
            if state != "up":
                self.traffic_base = self.avg = None
            if state != "up":
                self.ping_ms = None
            if state == "down":
                self.ms_ok = self.ms_ms = None
            self.state, self.error, self.last_ok = state, error, self.clock()
            self.live = live if state == "up" else None

    # ---- connecting ----
    def _verify(self):
        target = self.settings["ping_target"]
        for _ in range(VERIFY_SECS):
            ms = self.pinger(target)
            if ms is not None:
                with self.lock:
                    self.ping_ms = ms
                self._ms_check()
                return True
            self.sleep(1)
        return False

    def _ms_check(self):
        ms = self.probe(self.settings["ms_host"])
        with self.lock:
            self.ms_ok, self.ms_ms, self.ms_checked = ms is not None, ms, self.clock()

    def _bring_up(self, server):
        """Helper up on one server, then verify. Returns (ok, error)."""
        try:
            conf, domains = self.build_config(server)
        except (OSError, ValueError) as e:
            return False, f"{server}: {e}"
        ok, out = self.helper("up", conf, *([domains] if domains else []))
        if not ok:
            return False, out
        if not self._verify():
            return False, f"{server}: no answer from {self.settings['ping_target']} through the tunnel"
        return True, None

    def connect(self, server=None):
        """The user wants the tunnel, maybe on another server. A failed switch
        goes back to the server that was working, and marks the new one bad."""
        with self.action:
            previous = self.live
            server = server or self.settings["server"]
            self.set(wanted="up", server=server)
            self._state("connecting")
            try:
                ok, err = self._bring_up(server)
                if ok:
                    return self._state("up", live=server)
                self.bad[server] = self.clock() + self.settings["bad_hours"] * 3600
                if previous and previous != server:
                    log(f"{server} failed ({err}); going back to {previous}")
                    self.set(server=previous)
                    if self._bring_up(previous)[0]:
                        return self._state("up", f"{server} failed, kept {previous}", live=previous)
                self._state("failed", err)
            finally:
                self.apply_kill_switch()

    def apply_kill_switch(self):
        """Firewall on while the tunnel is wanted and the setting is on, off otherwise."""
        want = self.settings["kill_switch"] and self.settings["wanted"] == "up"
        if want == self.blocking:
            return True
        ok, out = self.helper("killswitch", "on" if want else "off")
        if ok:
            self.blocking = want
            log(f"kill switch {'on' if want else 'off'}")
        else:
            log(f"kill switch {'on' if want else 'off'} failed: {out}")
            with self.lock:
                self.error = f"kill switch: {out}"
        return ok

    def disconnect(self):
        with self.action:
            self.set(wanted="down")
            self.apply_kill_switch()
            ok, out = self.helper("down")
            self._state("down", None if ok else out)

    def recover(self):
        """The tunnel stopped answering. Let a network change settle, retry the
        chosen server a few times, and only then use the next-fastest one, for
        a while: the chosen server stays the preference and is tried again
        every HOME_RETRY_SECS. The routes stay on the tunnel throughout, so
        Microsoft traffic never leaks."""
        with self.action:
            if self.settings["wanted"] != "up":
                return
            self.last_retry = self.clock()
            preferred = self.settings["server"]
            self._state("connecting")
            settle = self.link_changed_at + LINK_SETTLE_SECS - self.clock()
            if settle > 0:
                self.sleep(settle)
            err = None
            for attempt in range(SAME_SERVER_TRIES):
                ok, err = self._bring_up(preferred)
                if ok:
                    return self._state("up", live=preferred)
                log(f"{preferred} attempt {attempt + 1} failed: {err}")
                self.sleep(2)
            for cand in self.best():
                if cand["name"] == preferred:
                    continue
                if self._bring_up(cand["name"])[0]:
                    log(f"recovered on {cand['name']}; will try {preferred} again in {HOME_RETRY_SECS // 60} min")
                    self.last_home = self.clock()
                    return self._state("up", f"on {cand['name']} while {preferred} does not answer", live=cand["name"])
            self._state("failed", err or "no server answers")

    def go_home(self):
        """On a fallback server: back to the chosen one if it answers now."""
        with self.action:
            preferred, fallback = self.settings["server"], self.live
            self.last_home = self.clock()
            host = next((s["endpoint"] for s in self.servers() if s["name"] == preferred), None)
            ms, loss = self.ep_ping(host) if host else (None, 1.0)
            if ms is None or loss > 0:
                return
            if self._bring_up(preferred)[0]:
                log(f"back on {preferred}")
                return self._state("up", live=preferred)
            log(f"{preferred} still failing; staying on {fallback}")
            if not self._bring_up(fallback)[0]:
                self._state("failed", f"{preferred} and {fallback} do not answer")

    def best(self):
        now = self.clock()
        bad = {n for n, until in self.bad.items() if until > now}
        servers = [s for s in self.servers() if s["endpoint"]]
        if not servers:
            return []
        with ThreadPoolExecutor(max_workers=len(servers)) as pool:
            results = list(pool.map(lambda s: (s, self.ep_ping(s["endpoint"])), servers))
        rows = [{"name": s["name"], "ping_ms": ms, "loss": loss} for s, (ms, loss) in results]
        return wg.rank(rows, bad)

    def auto_best(self):
        ranked = self.best()
        if not ranked or ranked[0]["name"] == self.settings["server"]:
            return
        current = next((r["ping_ms"] for r in ranked if r["name"] == self.settings["server"]), None)
        if wg.worth_switching(current, ranked[0]["ping_ms"], self.settings["best_margin"]):
            log(f"auto-best: {ranked[0]['name']} ({ranked[0]['ping_ms']} ms) beats {current} ms")
            self.connect(ranked[0]["name"])

    # ---- the app watcher ----
    def watch(self):
        """Pin to the tunnel any range a watched app reached outside it."""
        s = self.settings
        if not s["app_watch"] or s["routes"] == wg.ROUTES_ALL or self.state != "up":
            return
        if self.nets is None:
            self.nets = self.load_nets()
        new, direct = {}, None
        for app, ip in self.app_conns(wg.app_markers(s["apps"])):
            if not wg.is_public(ip) or wg.covered(ip, self.nets) or any(ip in n for n in new):
                continue
            direct = self.direct_nets() if direct is None else direct
            if wg.covered(ip, direct):
                continue
            new[wg.learn_prefix(ip, self.tag_nets())] = (app, ip)
        if not new:
            return
        day = time.strftime("%Y-%m-%d", time.localtime(self.clock()))
        os.makedirs(self.path("routes"), exist_ok=True)
        with open(self.path("routes", "learned.txt"), "a") as f:
            for net, (app, ip) in new.items():
                f.write(f"{net}  # {app} reached {ip} on {day}\n")
                log(f"pinned {net} to the tunnel: {app} reached {ip} outside it")
        net, (app, _) = list(new.items())[-1]
        with self.lock:
            self.caught += len(new)
            self.last_catch = f"{app} → {net}"
        if not self.action.acquire(timeout=5):
            return  # the connect that holds it builds learned.txt in anyway
        try:
            server = self.live or s["server"]
            try:
                conf, domains = self.build_config(server)
            except (OSError, ValueError) as e:
                return log(f"pinning failed: {e}")
            ok, out = self.helper("up", conf, *([domains] if domains else []))
            if not ok:
                log(f"pinning failed: {out}")
                with self.lock:
                    self.error = f"pinning: {out}"
        finally:
            self.action.release()

    # ---- background monitor ----
    def traffic(self):
        """Average speed since the tunnel came up, from WireGuard's own byte counters.

        `wg show` reads counters the kernel keeps anyway: no packet is sent."""
        ok, out = self.helper("show")
        counts = wg.parse_transfer(out) if ok else None
        if counts is None:
            return
        now = (self.clock(), *counts)
        with self.lock:
            base = self.traffic_base
            avg = wg.average_bps(base, now) if base else None
            if base is None or (avg is None and now[0] > base[0]):
                self.traffic_base = now  # first reading, or the counters restarted
            else:
                self.avg = avg or self.avg

    def note_link(self):
        """Watch the default route. A change restarts the silence count, so the
        moments the network takes to switch don't count as a dead tunnel."""
        link = self.link()
        if link == self.link_seen:
            return
        if self.link_seen is not None:
            log(f"network changed: {self.link_seen} -> {link}")
            self.link_changed_at = self.clock()
            with self.lock:
                self.last_ok = self.link_changed_at
        self.link_seen = link

    def tick(self):
        s = self.settings
        if s["wanted"] != "up":
            return
        self.note_link()
        now = self.clock()
        if self.state == "up":
            ms = self.pinger(s["ping_target"])
            now = self.clock()
            with self.lock:
                self.ping_ms = ms
                if ms is not None:
                    self.last_ok = now
                silent = now - self.last_ok
            if silent >= s["fail_secs"]:
                log(f"tunnel silent for {silent:.0f} s, recovering")
                return self.recover()
            if self.live and self.live != s["server"] and now - self.last_home >= HOME_RETRY_SECS:
                return self.go_home()
            if now - self.ms_checked >= s["ms_check_secs"]:
                self._ms_check()
            if now - self.last_traffic >= TRAFFIC_SECS:
                self.last_traffic = now
                self.traffic()
            if now - self.last_watch >= s["watch_secs"]:
                self.last_watch = now
                self.watch()
            if s["auto_best_hours"] > 0 and now - self.last_best >= s["auto_best_hours"] * 3600:
                self.last_best = now
                self.auto_best()
        elif self.state == "failed" and now - self.last_retry >= RETRY_FAILED_SECS:
            self.recover()

    def start(self):
        """Adopt a tunnel that is already up, or bring it up if it was wanted."""
        ok, ks = self.helper("killswitch", "status")
        self.blocking = ok and ks.startswith("on")
        if self.settings["wanted"] == "up":
            self.apply_kill_switch()  # block first, before anything else happens
        ok, out = self.helper("show")
        if ok and out.strip() and out.strip() != "down":
            self._state("up", live=self.settings["server"])
            log("adopted the running tunnel")
        elif self.settings["wanted"] == "up":
            threading.Thread(target=self.connect, daemon=True).start()

    def run(self):
        while not self.stop.is_set():
            try:
                if not self.action.locked():
                    self.tick()
            except Exception as e:
                log(f"monitor error: {type(e).__name__}: {e}")
            self.stop.wait(self.settings["ping_ms"] / 1000)


ENGINE = None


def refused(headers, port):
    """Why a request is not answered, or None. Any web page the user visits
    can send requests to 127.0.0.1, so the Host header must be this server's
    loopback address (a page that got here through DNS rebinding sends its
    own name), and a request the browser marks as coming from another site,
    with Origin or Sec-Fetch-Site, is refused. The node, curl and scripts
    send neither header."""
    names = ("127.0.0.1", "localhost", "[::1]")
    if (headers.get("Host") or "").lower() not in [f"{n}:{port}" for n in names]:
        return "loopback only: the Host header is not this sidecar's address"
    origin = headers.get("Origin")
    if origin is not None and origin.lower() not in [f"http://{n}:{port}" for n in names]:
        return "cross-site request refused"
    if (headers.get("Sec-Fetch-Site") or "none").lower() not in ("same-origin", "none"):
        return "cross-site request refused"
    return None


class Handler(BaseHTTPRequestHandler):
    def do_GET(self):
        if not self.allowed():
            return
        e = ENGINE
        if self.path == "/health":
            return self.json(200, {"ready": e is not None})
        if self.path == "/status":
            return self.json(200, e.status())
        if self.path == "/servers":
            return self.json(200, {"servers": e.servers()})
        if self.path == "/best":
            return self.json(200, {"ranked": e.best()})
        if self.path == "/settings":
            return self.json(200, e.settings)
        self.text(404, "no such endpoint")

    def do_POST(self):
        if not self.allowed():
            return
        e = ENGINE
        body = self.body()
        if body is None:
            return
        try:
            if self.path == "/up":
                server = body.get("server")
                if server is not None and server not in {s["name"] for s in e.servers()}:
                    return self.text(404, f"no such server: {server}")
                return self.start_action(e.connect, server)
            if self.path == "/down":
                return self.start_action(e.disconnect)
            if self.path == "/import":
                return self.json(200, {"name": e.import_server(str(body.get("path", "")))})
        except ValueError as err:
            return self.text(400, str(err))
        self.text(404, "no such endpoint")

    def start_action(self, fn, *args):
        e = ENGINE
        if e.action.locked():
            return self.text(409, "busy: a connect or disconnect is running")
        done = threading.Event()

        def work():
            done.set()
            fn(*args)
        threading.Thread(target=work, daemon=True).start()
        done.wait(1)
        time.sleep(0.05)  # let the action record its first state
        self.json(200, e.status())

    def do_PUT(self):
        if not self.allowed():
            return
        if self.path != "/settings":
            return self.text(404, "no such endpoint")
        body = self.body()
        if body is None:
            return
        try:
            settings = ENGINE.set(**body)
            if "kill_switch" in body:
                ENGINE.apply_kill_switch()
            self.json(200, settings)
        except ValueError as err:
            self.text(400, str(err))

    def allowed(self):
        why = refused(self.headers, self.server.server_address[1])
        if why:
            self.close_connection = True  # the body stays unread
            self.json(403, {"error": why})
        return not why

    def body(self):
        length = int(self.headers.get("Content-Length") or 0)
        if length > MAX_BODY:
            self.text(413, "body too large")
            return None
        raw = self.rfile.read(length) if length else b""
        try:
            data = json.loads(raw or b"{}")
        except json.JSONDecodeError:
            self.text(400, "body must be JSON")
            return None
        if not isinstance(data, dict):
            self.text(400, "body must be a JSON object")
            return None
        return data

    def json(self, status, obj):
        self.reply(status, json.dumps(obj), "application/json")

    def text(self, status, msg):
        self.reply(status, msg + "\n", "text/plain; charset=utf-8")

    def reply(self, status, body, content_type):
        data = body.encode("utf-8")
        self.send_response(status)
        self.send_header("Content-Type", content_type)
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def log_message(self, format, *args):
        if self.path not in ("/status", "/health"):  # polled constantly
            sys.stderr.write("%s %s\n" % (self.command, format % args))


def main():
    global ENGINE
    ENGINE = Engine()
    ENGINE.start()
    threading.Thread(target=ENGINE.run, daemon=True).start()
    server = ThreadingHTTPServer((HOST, PORT), Handler)
    log(f"wireguard listening on http://{HOST}:{PORT}, data in {HOME}")
    try:
        server.serve_forever()
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
