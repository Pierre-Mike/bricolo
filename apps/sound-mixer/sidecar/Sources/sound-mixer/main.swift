// sound-mixer sidecar: a menu bar item with one volume per app, and an HTTP
// API over the same mixer on 127.0.0.1:8808.
//
//   GET  /health  -> JSON {ready, capture}
//   GET  /apps    -> JSON {apps: [{id, name, volume, muted, error?}], capture}
//                    for the apps that play now. ?format=lines: the capture
//                    state, then id, volume, muted (1 or 0) and name per
//                    line, separated by tabs
//   POST /apps    -> {"id": ..., "volume": 0 to 100, "muted": true}: sets one
//                    app; volume or muted may be left out
//   POST /mute    -> {"muted": true}: mutes or unmutes every app in the list
//   POST /reset   -> {}: every app back to full volume
//
// `capture` is "granted" once sound from another app has arrived, "waiting"
// while a tapped app plays and only silence arrives (the permission is
// missing, or the app plays silence), and "unknown" before.
//
// Binds 127.0.0.1 only, and refuses a Host header that is not loopback, any
// Origin header, and a POST that is not application/json, so a web page cannot
// use it.
import AppKit
import Foundation
import MixerCore
import TapEngine

func log(_ message: String) {
    FileHandle.standardError.write(Data("sound-mixer: \(message)\n".utf8))
}

let env = ProcessInfo.processInfo.environment
let port = UInt16(env["SIDECAR_PORT"] ?? env["SOUND_MIXER_PORT"] ?? "") ?? 8808
let folder = NSString(string: env["SOUND_MIXER_HOME"] ?? "~/.config/bricolo/sound-mixer").expandingTildeInPath

let engine = CoreAudioEngine()
let mixer = Mixer(engine: engine,
                  store: SettingsStore(url: URL(fileURLWithPath: folder).appendingPathComponent("volumes.json")))
mixer.log = log

let model = MixerModel()
let host = MixerHost(mixer) { snapshot in
    DispatchQueue.main.async { model.update(snapshot) }
}
model.host = host

// The node stops a sidecar with SIGTERM. The taps go first, though macOS also
// removes them with the process.
let signals = [SIGTERM, SIGINT].map { number in
    signal(number, SIG_IGN)
    let source = DispatchSource.makeSignalSource(signal: number, queue: .global())
    source.setEventHandler {
        host.shutdown(timeout: 2)
        exit(0)
    }
    source.resume()
    return source
}

serve(Router(host), port: port)
engine.watch { event in
    host.post { event == .output ? $0.outputChanged() : $0.refresh() }
}
host.post { $0.refresh() }

MainActor.assumeIsolated {
    let app = NSApplication.shared
    app.setActivationPolicy(.accessory)
    let menuBar = MenuBar(model)
    app.delegate = menuBar
    // The app holds its delegate weakly.
    withExtendedLifetime(menuBar) { app.run() }
}
