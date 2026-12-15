# rex sidecar

The only part of the Bricolo app that talks to Rex. Scripts and plugins call it over HTTP instead of running `rex` themselves.

Standard library Python, port 8800. Needs the Rex app installed and running.

## Endpoints

Every request except `/health` needs the header `X-Bricolo: 1` and no `Origin` header. `/send` types into your shells, and any web page can POST to localhost, so this keeps browsers out.

| Endpoint | What it does |
|---|---|
| `GET /health` | `{"ready": true}` once `rex` runs and its server answers |
| `GET /status` | Terminal panes whose program reported a state to Rex (Claude Code does): `blocked`, `error`, `working`, `done`, `idle`. JSON, or `?format=lines` for one tab-separated line per pane: state, kind, block, session label, title |
| `GET /capture?block=ID&lines=N` | The pane's last N lines (default 60) |
| `POST /send?block=ID&enter=1` | Types the body into the pane, then Enter |
| `POST /focus?block=ID` | Focuses the pane and makes its tab active |
| `POST /layout?name=NAME&agent=CMD` | Body: a project folder. Opens a session with CMD (default `claude`) on top and a shell below. Reuses a session with the same name |

## Run, test, register

```bash
python3 -m unittest
bricolo sidecar add rex --command /opt/homebrew/bin/python3 --port 8800 \
  --env "REX_BIN=$(which rex)" -- "$PWD/server.py"
bricolo sidecar list          # "ready"
curl -s -H 'X-Bricolo: 1' 127.0.0.1:8800/status
bricolo sidecar logs rex
```

`REX_BIN` matters: the node runs with a short `PATH` that doesn't include Rex.
