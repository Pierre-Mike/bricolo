# sound-mixer sidecar

The mixer itself: one volume and mute per app that plays sound, over HTTP on `127.0.0.1:8808`. The sliders are in the hub, drawn by [the script](../script/sound_mixer.lua). Swift, no dependencies, macOS 14.2 or later.

## Build and run

```bash
swift build -c release
bricolo sidecar add sound-mixer --command /path/to/bricolo/apps/sound-mixer/sidecar/.build/release/sound-mixer --port 8808
bricolo sidecar list          # "ready"
bricolo sidecar logs sound-mixer
```

After a rebuild, run `bricolo sidecar restart sound-mixer`. `SIDECAR_PORT` (or `SOUND_MIXER_PORT`) sets the port, and `SOUND_MIXER_HOME` the folder of `volumes.json` (`~/.config/bricolo/sound-mixer`). [The app's README](../README.md#permission) describes the permission it needs.

## Calls

| Endpoint | What it does |
|---|---|
| `GET /health` | `{"ready": true, "capture": ...}` |
| `GET /apps` | The apps that play now, each with `id`, `name`, `volume` (0 to 100), `muted`, and `error` when its volume is not in effect. `?format=lines` for scripts: `capture` on the first line, then `id`, `volume`, `muted` (1 or 0), `name` and `error` (may be empty) per line, with tabs between |
| `POST /apps` | `{"id": "com.apple.Music", "volume": 40, "muted": false}` sets one app; `volume` or `muted` may be left out |
| `POST /mute` | `{"muted": true}` mutes, or unmutes, every app in the list |
| `POST /reset` | `{}` puts every app back to 100% and unmutes it |

`capture` is `granted` once sound from another app has arrived, `waiting` while an app plays and only silence arrives, and `unknown` before. It leaves `granted` when a second app delivers only silence. Until then only the silent app has an `error`.

```bash
curl -s 127.0.0.1:8808/apps
curl -s -H 'Content-Type: application/json' --data '{"id": "com.apple.Music", "volume": 40}' 127.0.0.1:8808/apps
```

It listens on 127.0.0.1 only. It refuses a `Host` that is not loopback, any request with an `Origin`, and a `POST` that is not `application/json`, so a web page can't use it.

## How it works

| Target | What |
|---|---|
| `MixerCore` | Every decision: which app a process belongs to, who gets a tap, when it goes, the saved volumes, the HTTP routes. No Core Audio |
| `MixerRender` | The code on the audio thread, in C, so that it can't allocate, lock or call the Swift runtime. Applies the gain, with a 30 ms ramp |
| `TapEngine` | Core Audio: the process list, and one tap with a private aggregate device per changed app |
| `sound-mixer` | The HTTP listener, the signals |

- **Helper processes.** A process belongs to the outermost app bundle in its path, so a browser's helpers count as the browser. A process outside any bundle, such as Safari's audio service, belongs to the program macOS holds responsible for it. The call that names that program (`responsibility_get_pid_responsible_for_pid`) is not in a public header. It is looked up when the sidecar runs, and without it such a process shows under its own name.
- **Normal sound comes back.** macOS mutes an app only while the mixer reads its tap, and removes the tap when the sidecar ends, even after a crash. A tap that fails to start, or whose device stops for 3 seconds, is removed, and the app's `error` says why. It is tried again after 10 seconds.
- **Silence is suspect.** Without the permission a tap delivers zeros, and so does an app that plays silence. When a turned-down app plays and its tap delivers only zeros for 5 seconds, added up over short sounds, the mixer gives the app its own sound back and only listens. It takes over again when sound arrives, so an app with long pauses can be at full volume for about 0.1 seconds after one. Each time that happens the mixer waits twice as long the next time, up to 30 seconds, and a permission you take away then is noticed that much later. One silent app says so on its own row. A second one, with no sound from any app in between, means the permission is gone, and every turned-down app gets its own sound back. A muted app is left muted, because silence is what you asked for. If its tap delivered nothing, turning it up brings its own sound back at once.
- **Taps stay.** A muted app keeps its tap as long as it runs, and a turned-down app for 5 minutes after its last sound, so a later notification doesn't start at full volume. The output device stays busy for that long. The mixer tells macOS that this need not keep the Mac awake.
- **Changes without a gap.** When an app starts or ends a helper process, its tap is changed in place. If macOS refuses, or the output device changed, a second tap is started first. The old one keeps the app muted and plays it until the new one runs.
- **The slider.** The gain is the square of the slider, so the middle is -12 dB, about half as loud.

## Limits

- An app you changed plays in stereo on the default output. Surround sound is mixed down, and an app that plays on another device moves to the default one until it is back at 100%.
- A Multi-Output or aggregate device as the default output is not supported. Apps keep their normal sound there.
- An app with a saved volume plays at full volume for a moment when it first plays, until its tap is up. So does a new helper process, until the tap includes it.
- When the output device disappears, as with headphones you unplug, its taps stop with it. Apps play at full volume on the next device until the new taps are up. Muted apps go first.

## Tests

`swift test` runs `MixerCore` with a fake engine and `MixerRender` with plain arrays, so it needs no permission, sound or window. Both also build and test on Linux, where the package leaves out the two targets that need macOS.
