# rex

Tells you when an agent in Rex needs you, and jumps to it.

| Part | Where | What it does |
|---|---|---|
| Script `rex` | `script/rex.lua` | Polls the sidecar's `/status` every 3 s. Notifies and speaks when an agent is blocked; notifies when one finishes or fails. `ctrl+alt+cmd+j` focuses the waiting agent and brings Rex forward |
| Sidecar `rex` | `sidecar/` (8800) | The only part that talks to Rex. See [sidecar/README.md](sidecar/README.md) |

Agent states come from Rex's program status escape sequence (OSC 7501), which Claude Code sends.

## Install

Needs the Rex app installed and running.

```bash
# the sidecar first: its README has the `bricolo sidecar add` line
bricolo install apps/rex/script/rex.lua
bricolo status        # scripts[]: rex "running"; sidecars[]: rex "ready"
```

Set `SPEAK = false` at the top of the script to keep it quiet.

## Test

```bash
(cd apps/rex/sidecar && python3 -m unittest)
(cd apps/rex/script && lua tests/test_rex.lua)
```
