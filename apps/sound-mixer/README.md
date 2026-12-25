# sound-mixer

One volume slider and one mute button per app, on the hub's Home. macOS 14.2 or later.

| Part | Where | What it does |
|---|---|---|
| Sidecar `sound-mixer` | `sidecar/` (8808) | Finds the apps that play sound and changes their volume. Answers HTTP and draws nothing. See [sidecar/README.md](sidecar/README.md) |
| Script `sound_mixer` | `script/sound_mixer.lua` | The app's card in the hub: a slider and a mute button per app, a Mute all switch and a Reset button |

The sidecar is a separate program because a script can't reach Core Audio. The script is its only window; without it, use the HTTP calls.

An app that you leave at 100% is never touched: the mixer reads the sound of an app only while its volume is lower or it is muted. Volumes are kept by app, so an app you turned down is still down the next time it plays.

## Install

```bash
# the node's Info.plist has to carry the usage string for System Audio Recording
just install-macos
# then the sidecar: its README has the build and the `bricolo sidecar add` line
bricolo install apps/sound-mixer/script/sound_mixer.lua
bricolo status        # scripts[]: sound_mixer "running"; sidecars[]: sound-mixer "ready"
```

## Permission

macOS asks for System Audio Recording the first time you change a volume. The sidecar is a child of the node, so the entry to turn on under System Settings, Privacy & Security, Screen & System Audio Recording should be "bricolo node". macOS shows its recording indicator while the mixer reads an app, which for a muted app is as long as that app runs. Nothing is recorded or stored.

There is no public call that tells whether the permission is there, and without it macOS delivers silence instead of an error. So the mixer first listens to an app without muting it. Only when sound has arrived does it take over that app's output. Until then apps play at their normal volume, and after 3 seconds of silence the card says so, and its drawer has a button to the settings.

If you take the permission away while the sidecar runs, a turned-down app is silent for about 5 seconds of playing. Then the mixer lets go of it and says so under its slider. When a second app falls silent too, the card says the permission is missing. An app you muted stays silent until you turn it up.

If you start the sidecar from a terminal, macOS checks the terminal's permission instead of bricolo's, and most terminals can't ask for it.

## Test

```bash
(cd apps/sound-mixer/sidecar && swift test)
(cd apps/sound-mixer/script && lua tests/test_sound_mixer.lua)
```

By hand, after a change to the engine:

1. Play music in one app and a video in a browser. Open the hub's Home: the Sound mixer card lists both, the browser once.
2. Turn the music down, then mute it. The video doesn't change, and nothing clicks.
3. Plug in or connect headphones while the music is turned down. It moves there at the same volume. Do it again with the music muted, and listen for a burst in the headphones.
4. Run `bricolo sidecar stop sound-mixer`. The music is back at full volume at once. Start it again: the music is down again.
5. Turn System Audio Recording off for "bricolo node", restart the node, and mute an app. It stays audible and the card says what to allow.
6. With the permission on and an app turned down, turn the permission off. The app's normal sound is back within 10 seconds.
7. Mute a browser that plays a video, then open a second tab with sound. Nothing comes through, and unmuting plays both tabs once, without an echo.
8. Mute a chat app, wait a minute after its last sound, and let it play a notification. Nothing comes through. The Mac still goes to sleep by itself.
