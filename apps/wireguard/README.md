# wireguard

A WireGuard tunnel that runs in the background, with a hub tile to switch it on and off.

```
plugin "wireguard"   tile: Tunnel switch, Server…, Best now, Import…   widget: the route Mac → server → Microsoft
   │ HTTP 127.0.0.1:8810
sidecar "wireguard"  the engine: up, down, status, ping, best server, recovery
   │ sudo -n (one command only)
/usr/local/sbin/bricolo-wg   validates the config, then wg-quick up / down
```

## Parts

| Folder | What |
|---|---|
| `helper/` | `bricolo-wg`, the only command allowed to run as root, and `install.sh` |
| `sidecar/` | Python, standard library only: `server.py` (HTTP + engine), `wg.py` (pure logic) |
| `plugin/` | Rust WASM: the tile and the widget |

## Data (`~/.config/bricolo/wireguard`, never released)

| Path | What |
|---|---|
| `settings.toml` | `server`, `routes`, `wanted`, `ping_ms`, `auto_best_hours`, … |
| `servers/<name>.conf` | WireGuard configs, imported unchanged (`POST /import`) |
| `routes/<name>.txt` | Ranges that go through the tunnel, one per line; `routes = "all"` for everything |
| `routes/<name>.domains` | Domains resolved by the tunnel's DNS (10.2.0.1) while it is up |
| `routes/learned.txt` | Ranges the app watcher pinned, kept across restarts |
| `routes/servicetags.json` | Microsoft's Azure service tags, to size a pinned range |

## Install

```bash
sudo helper/install.sh        # once; again after `brew upgrade wireguard-tools`
cd sidecar && python3 -m unittest
bricolo sidecar add wireguard --command /opt/homebrew/bin/python3 --port 8810 -- $PWD/server.py
cd ../plugin && cargo build --target wasm32-wasip2 --release && bricolo install . -y
```

Remove: `bricolo sidecar remove wireguard`, `bricolo uninstall wireguard`, `sudo helper/install.sh --uninstall`.

## Behaviour

- **Route.** The Home card draws this Mac, the server and Microsoft, with the ping to the tunnel's DNS over the first line and the time of a Microsoft request over the second. A solid green line works, a dashed amber one is connecting, a dashed red one is broken, and dotted grey ones are off. The dot next to the name follows it, and the Tunnel switch sits at the top of the card. The average speed, the kill switch and the pinned ranges are in the app's drawer. It needs a node with `set-route-widget`.

- **Fail closed.** When the tunnel stops answering for 20 s, the routes stay on it, so nothing leaks. A network change (the default route moving, say from the iPhone to Ethernet) restarts that count and gets 5 s to settle. Recovery retries the chosen server 3 times, then uses the next-fastest one, and tries the chosen one again every 5 minutes; `/status` shows both (`server` in use, `preferred` chosen). When nothing answers, the tile shows FAILED and the sidecar retries every 60 s. Switch it off to go direct on purpose.
- **Best server.** `/best` pings every server's endpoint from outside the tunnel. A switch that fails goes back to the previous server and marks the new one bad for 6 hours. `auto_best_hours > 0` switches automatically when a server is at least 20 % faster.
- **Remembers.** `wanted` survives restarts: the sidecar brings the tunnel back up when it starts.
- **Safe config.** `bricolo-wg` refuses PreUp/PostUp/PreDown/PostDown, DNS, Table and any unknown key, and checks every value's characters.
- **Average speed.** Every 10 s the sidecar reads WireGuard's byte counters (`wg show dump`) and averages them since the tunnel came up. The card shows it next to the time connected, and the drawer's Average row shows down and up. Reading the counters sends nothing, so it costs no data. It shows what you used, not the most the tunnel can do.
- **Kill switch.** While the tunnel is wanted, a pf anchor (`com.apple/bricolo-wg`) lets the routed ranges leave only through the tunnel interface, so a dead tunnel blocks Microsoft instead of leaking it. `kill_switch = false`, or the tile's toggle, turns it off. Switching the tunnel off removes it first.
- **App watcher.** Every `watch_secs` (2 s) the sidecar lists the connections of the apps in `apps` (matched in process paths: Teams, Windows App, Outlook, OneDrive). A public address outside the routes gets its range pinned to the tunnel: its most specific Microsoft range from `routes/servicetags.json` when that is /16 or narrower, else its /24 (IPv6: /64). The range is saved in `routes/learned.txt` and added to the running tunnel and the kill switch in place, with no rebuild. The first packets to a new address still go direct for up to `watch_secs`: macOS can't route by app without a Network Extension. The drawer's Pinned row counts catches, and each one toasts. `app_watch = false` turns it off.
