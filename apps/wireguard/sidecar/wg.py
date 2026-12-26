"""Pure logic for the wireguard sidecar: settings, servers, routes, ranking.

Nothing here runs a command or opens a socket, so all of it is unit-tested.
"""

import ipaddress
import os
import re

DEFAULT_SETTINGS = {
    "server": "US-MA-215",
    "routes": "microsoft",
    "wanted": "down",
    "ping_ms": 500,
    "ping_target": "10.2.0.1",
    "fail_secs": 20,
    "ms_check_secs": 60,
    "ms_host": "login.microsoftonline.com",
    "auto_best_hours": 0,
    "bad_hours": 6,
    "best_margin": 0.2,
    "kill_switch": True,
    # The app watcher: these apps' connections that leave outside the tunnel
    # get their range pinned to it (routes/learned.txt). Matched in process paths.
    "app_watch": True,
    "apps": "Teams.app,Windows App.app,Microsoft Outlook.app,OneDrive.app",
    "watch_secs": 2,
}
ROUTES_ALL = "all"
# Given to a server whose config has no IPv6 address, so the tunnel always has
# one and macOS keeps the IPv6 routes on it: that traffic is then dropped by the
# server (fail closed) instead of going out direct.
PLACEHOLDER_V6 = "fd77:6267::2/128"
CHUNK = 20  # AllowedIPs per line: wg-quick's parser is slow on long lines
NAME_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$")


# ---- settings.toml (flat keys only: strings, ints, floats) ----

def parse_settings(text):
    out = dict(DEFAULT_SETTINGS)
    for line in text.splitlines():
        line = line.split("#", 1)[0].strip()
        if not line or "=" not in line:
            continue
        key, value = (p.strip() for p in line.split("=", 1))
        if key not in DEFAULT_SETTINGS:
            continue
        out[key] = _coerce(key, value)
    return out


def _coerce(key, value):
    default = DEFAULT_SETTINGS[key]
    if isinstance(value, str) and len(value) >= 2 and value[0] == value[-1] == '"':
        value = value[1:-1]
    if isinstance(default, bool):
        return str(value).lower() in ("true", "1", "yes")
    if isinstance(default, int):
        return int(float(value))
    if isinstance(default, float):
        return float(value)
    return str(value)


def render_settings(settings):
    lines = ["# wireguard sidecar settings (edit by hand or through the tile)"]
    for key in DEFAULT_SETTINGS:
        value = settings.get(key, DEFAULT_SETTINGS[key])
        if isinstance(value, str):
            lines.append(f'{key} = "{value}"')
        else:
            lines.append(f"{key} = {value}")
    return "\n".join(lines) + "\n"


def update_settings(settings, changes):
    """Applies a partial update; raises ValueError on an unknown key or bad value."""
    out = dict(settings)
    for key, value in changes.items():
        if key not in DEFAULT_SETTINGS:
            raise ValueError(f"unknown setting: {key}")
        try:
            out[key] = _coerce(key, value)
        except (TypeError, ValueError):
            raise ValueError(f"bad value for {key}: {value!r}")
    if out["ping_ms"] < 100:
        raise ValueError("ping_ms must be at least 100")
    if not NAME_RE.match(out["server"]) or not NAME_RE.match(out["routes"]):
        raise ValueError("server and routes must be plain names")
    return out


# ---- server .conf files ----

def server_name(filename):
    """wg-US-MA-215.conf -> US-MA-215"""
    name = os.path.basename(filename)
    if name.endswith(".conf"):
        name = name[:-5]
    if name.startswith("wg-"):
        name = name[3:]
    if not NAME_RE.match(name):
        raise ValueError(f"bad server name: {name}")
    return name


def endpoint_host(conf_text):
    m = re.search(r"^\s*Endpoint\s*=\s*(\S+)", conf_text, re.M)
    if not m:
        return None
    ep = m.group(1)
    if ep.startswith("["):
        return ep[1:ep.index("]")]
    return ep.rsplit(":", 1)[0]


def has_ipv6_address(conf_text):
    m = re.search(r"^\s*Address\s*=\s*(.+)$", conf_text, re.M)
    return bool(m and ":" in m.group(1))


def check_server_conf(conf_text):
    """Raises ValueError unless the text looks like a WireGuard client config."""
    for needed in ("[Interface]", "[Peer]"):
        if needed not in conf_text:
            raise ValueError(f"missing {needed}")
    for key in ("PrivateKey", "Endpoint", "PublicKey"):
        if not re.search(rf"^\s*{key}\s*=", conf_text, re.M):
            raise ValueError(f"missing {key}")


# ---- routes ----

def parse_routes(text):
    nets = []
    for n, line in enumerate(text.splitlines(), 1):
        line = line.split("#", 1)[0].strip()
        if not line:
            continue
        try:
            nets.append(ipaddress.ip_network(line, strict=False))
        except ValueError:
            raise ValueError(f"routes line {n}: not an address range: {line}")
    return nets


def combine(conf_text, routes):
    """Server config + routes -> the config to bring up.

    routes is a list of ip_network, or None for all traffic. Drops DNS and the
    server's own AllowedIPs. IPv6 routes stay even when the server has no IPv6
    address: that traffic is then dropped in the tunnel (fail closed), never sent
    direct, and every server gets the same routes, so switching never rebuilds them.
    """
    if routes is None:
        allowed = ["0.0.0.0/0", "::/0"]
    else:
        allowed = [str(n) for n in routes]
    add_v6 = any(":" in a for a in allowed) and not has_ipv6_address(conf_text)
    out, in_peer, wrote = [], False, False
    for line in conf_text.splitlines():
        stripped = line.strip()
        key = stripped.split("=", 1)[0].strip() if "=" in stripped else ""
        if key in ("DNS", "AllowedIPs"):
            continue
        if key == "Address" and add_v6:
            line = line.rstrip() + ", " + PLACEHOLDER_V6
        if stripped.startswith("[") and in_peer and not wrote:
            out += _allowed_lines(allowed)
            wrote = True
        if stripped == "[Peer]":
            in_peer = True
        out.append(line)
    if in_peer and not wrote:
        out += _allowed_lines(allowed)
    return "\n".join(out) + "\n"


def _allowed_lines(allowed):
    return ["AllowedIPs = " + ", ".join(allowed[i:i + CHUNK]) for i in range(0, len(allowed), CHUNK)]


# ---- the app watcher ----

def app_markers(setting):
    """'Teams.app, Windows App.app' -> ['Teams.app', 'Windows App.app']"""
    return [m.strip() for m in setting.split(",") if m.strip()]


def parse_ps(text, markers):
    """`ps -axo pid=,command=` -> {pid: app label} for processes inside a watched app."""
    out = {}
    for line in text.splitlines():
        parts = line.strip().split(None, 1)
        if len(parts) != 2 or not parts[0].isdigit():
            continue
        for m in markers:
            if m in parts[1]:
                out[int(parts[0])] = m[:-4] if m.endswith(".app") else m
                break
    return out


def parse_lsof(text):
    """`lsof -F pn` -> [(pid, remote ip)] for connected sockets."""
    out, pid = [], None
    for line in text.splitlines():
        if line.startswith("p") and line[1:].isdigit():
            pid = int(line[1:])
        elif line.startswith("n") and "->" in line and pid is not None:
            remote = line.split("->", 1)[1].rsplit(":", 1)[0].strip("[]")
            try:
                out.append((pid, ipaddress.ip_address(remote)))
            except ValueError:
                pass
    return out


def is_public(ip):
    return ip.is_global and not ip.is_multicast


def covered(ip, nets):
    return any(ip.version == n.version and ip in n for n in nets)


def load_tag_nets(data):
    """Azure ServiceTags JSON -> its ranges, most specific first."""
    nets = set()
    for v in data.get("values", []):
        for p in v.get("properties", {}).get("addressPrefixes", []):
            try:
                nets.add(ipaddress.ip_network(p))
            except ValueError:
                pass
    return sorted(nets, key=lambda n: -n.prefixlen)


def learn_prefix(ip, tag_nets=()):
    """The range to pin for an address: its most specific Microsoft range when
    that is not huge (/16 or longer, /32 for IPv6), else its /24 or /64."""
    floor = 16 if ip.version == 4 else 32
    for n in tag_nets:
        if n.version == ip.version and n.prefixlen >= floor and ip in n:
            return n
    return ipaddress.ip_network(f"{ip}/{24 if ip.version == 4 else 64}", strict=False)


# ---- traffic ----

def parse_transfer(dump):
    """`wg show <if> dump` -> (rx_bytes, tx_bytes) summed over the peers, or None.

    The kernel counts these anyway, so reading them sends nothing on the network.
    Peer lines have 8 tab-separated fields; transfer-rx and transfer-tx are 6th and 7th.
    """
    rx = tx = 0
    found = False
    for line in dump.splitlines():
        f = line.split("\t")
        if len(f) == 8 and f[5].isdigit() and f[6].isdigit():
            rx, tx, found = rx + int(f[5]), tx + int(f[6]), True
    return (rx, tx) if found else None


def average_bps(base, now):
    """base, now: (unix_secs, rx_bytes, tx_bytes) -> (down_bps, up_bps), or None.

    None when no time has passed or the counters went back (a new interface)."""
    secs = now[0] - base[0]
    rx, tx = now[1] - base[1], now[2] - base[2]
    if secs <= 0 or rx < 0 or tx < 0:
        return None
    return rx * 8 / secs, tx * 8 / secs


# ---- ping output and ranking ----

def parse_ping(output):
    """macOS ping summary -> (avg_ms or None, loss fraction)."""
    loss = 1.0
    m = re.search(r"([\d.]+)% packet loss", output)
    if m:
        loss = float(m.group(1)) / 100
    m = re.search(r"= [\d.]+/([\d.]+)/", output)
    return (float(m.group(1)) if m else None), loss


def rank(results, bad=()):
    """results: [{name, ping_ms, loss}] -> fastest first, lossy and bad ones dropped."""
    ok = [r for r in results if r["ping_ms"] is not None and r["loss"] == 0 and r["name"] not in bad]
    return sorted(ok, key=lambda r: r["ping_ms"])


def worth_switching(current_ms, best_ms, margin):
    if current_ms is None:
        return True
    return best_ms < current_ms * (1 - margin)
