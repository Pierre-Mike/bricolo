import Foundation

/// Whether macOS lets the mixer hear other apps. No public call answers that:
/// without the permission a tap works and delivers silence.
public enum CaptureState: String, Sendable {
    /// Nothing was tapped yet.
    case unknown
    /// A tapped app says it plays, and nothing but silence arrives.
    case waiting
    /// Sound has arrived since the mixer started.
    case granted
}

public struct AppState: Equatable, Sendable, Identifiable {
    public var id: String
    public var name: String
    public var path: String?
    public var volume: Int
    public var muted: Bool
    /// Why the volume is not in effect. The app plays at its normal volume.
    public var error: String?
}

public struct MixerSnapshot: Equatable, Sendable {
    public var apps: [AppState] = []
    public var capture: CaptureState = .unknown

    public init() {}
}

public enum MixerError: Error, Equatable {
    case unknownApp(String)
    case badVolume
}

/// Decides which apps are tapped and at what gain. An app at full volume is
/// never tapped.
///
/// A tap that takes an app's own sound away has to deliver that sound, and
/// without the permission it delivers silence. So until sound has arrived once
/// in this run, a tap only listens and leaves the app audible; the first
/// sample proves the permission, and then the taps mute.
///
/// Not thread safe: `MixerHost` calls it on one queue.
public final class Mixer {
    /// How long an app stays listed and tapped after it stops, so that a gap
    /// between two songs does not take the tap down.
    static let linger = 5.0
    /// A listening tap that heard nothing for this long means `waiting`.
    static let patience = 3.0
    static let retryAfter = 10.0
    /// Longer than the render's ramp back to full volume.
    static let release = 0.1

    struct Tap {
        var objects: [UInt32]
        var muting: Bool
        var since: Double
        /// When to remove it: its app is back at full volume.
        var releaseAt: Double?
    }

    let engine: MixerEngine
    let store: SettingsStore
    let ownPid: Int32
    let now: () -> Double

    var settings: [String: AppSetting]
    var groups: [AppGroup] = []
    var lastPlayed: [String: Double] = [:]
    var taps: [String: Tap] = [:]
    var failures: [String: (message: String, retryAt: Double)] = [:]
    var captureConfirmed = false

    /// Called when the snapshot changes.
    public var onChange: ((MixerSnapshot) -> Void)?
    public var log: (String) -> Void = { _ in }
    public private(set) var snapshot = MixerSnapshot()

    public init(engine: MixerEngine, store: SettingsStore,
                ownPid: Int32 = ProcessInfo.processInfo.processIdentifier,
                now: @escaping () -> Double = { ProcessInfo.processInfo.systemUptime }) {
        self.engine = engine
        self.store = store
        self.ownPid = ownPid
        self.now = now
        settings = store.load()
    }

    /// Seconds until `refresh` is due again.
    public var nextDelay: Double {
        let soon = taps.values.contains { !$0.muting || $0.releaseAt != nil }
        return soon ? Mixer.release : 2
    }

    /// Reads who is playing, then brings the taps in line.
    public func refresh() {
        let t = now()
        groups = groupApps(engine.processes(), excluding: ownPid, appInfo: engine.appInfo(at:))
        for group in groups where group.playing { lastPlayed[group.id] = t }
        lastPlayed = lastPlayed.filter { t - $0.value < Mixer.linger }

        for (id, tap) in taps {
            let status = engine.status(id)
            if status.heard, !captureConfirmed {
                captureConfirmed = true
                log("sound arrives: volumes are in effect")
            }
            if !status.alive {
                drop(id)
                fail(id, "the audio device stopped", at: t)
            } else if !tap.muting, captureConfirmed {
                drop(id) // started again below, muting
            }
        }
        reconcile()
        persist()
    }

    public func set(_ id: String, volume: Int? = nil, muted: Bool? = nil) throws {
        if let volume, !(0...100).contains(volume) { throw MixerError.badVolume }
        guard settings[id] != nil || visible.contains(where: { $0.id == id }) else {
            throw MixerError.unknownApp(id)
        }
        var setting = settings[id] ?? AppSetting()
        if let volume { setting.volume = volume }
        if let muted { setting.muted = muted }
        keep(setting, for: id)
        reconcile()
    }

    /// Mutes or unmutes every app in the list.
    public func muteAll(_ muted: Bool) {
        for app in visible {
            var setting = settings[app.id] ?? AppSetting()
            setting.muted = muted
            keep(setting, for: app.id)
        }
        reconcile()
    }

    func keep(_ setting: AppSetting, for id: String) {
        settings[id] = setting.isNeutral ? nil : setting
    }

    /// Every app back to full volume, the ones that are not playing too.
    public func reset() {
        settings = [:]
        reconcile()
        persist()
    }

    /// The default output changed: every tap plays on the old one.
    public func outputChanged() {
        for id in taps.keys { drop(id) }
        failures = [:]
        refresh()
    }

    public func shutdown() {
        for id in taps.keys { drop(id) }
        persist()
    }

    var visible: [AppGroup] {
        groups.filter { lastPlayed[$0.id] != nil }
    }

    func reconcile() {
        let t = now()
        let listed = visible
        for id in taps.keys where !listed.contains(where: { $0.id == id }) { drop(id) }
        for app in listed {
            let setting = settings[app.id] ?? AppSetting()
            if setting.isNeutral {
                release(app.id, at: t)
            } else if let tap = taps[app.id], tap.objects == app.objects {
                taps[app.id]?.releaseAt = nil
                engine.setGain(app.id, setting.gain)
            } else {
                drop(app.id)
                start(app, setting, at: t)
            }
        }
        publish(at: t)
    }

    func start(_ app: AppGroup, _ setting: AppSetting, at t: Double) {
        if let failure = failures[app.id], t < failure.retryAt { return }
        do {
            try engine.start(app.id, objects: app.objects, gain: setting.gain, muting: captureConfirmed)
            taps[app.id] = Tap(objects: app.objects, muting: captureConfirmed, since: t)
            failures[app.id] = nil
        } catch {
            fail(app.id, "\(error)", at: t)
        }
    }

    /// Fades an app back to full volume, then removes its tap.
    func release(_ id: String, at t: Double) {
        failures[id] = nil
        guard let tap = taps[id] else { return }
        if !tap.muting {
            drop(id)
        } else if let at = tap.releaseAt {
            if t >= at { drop(id) }
        } else {
            engine.setGain(id, 1)
            taps[id]?.releaseAt = t + Mixer.release
        }
    }

    func drop(_ id: String) {
        if taps.removeValue(forKey: id) != nil { engine.stop(id) }
    }

    func fail(_ id: String, _ message: String, at t: Double) {
        if failures[id]?.message != message { log("\(id): \(message)") }
        failures[id] = (message, t + Mixer.retryAfter)
    }

    func persist() {
        do {
            try store.save(settings)
        } catch {
            log("cannot save the volumes: \(error.localizedDescription)")
        }
    }

    func publish(at t: Double) {
        var next = MixerSnapshot()
        next.apps = visible.map { app in
            let setting = settings[app.id] ?? AppSetting()
            return AppState(id: app.id, name: app.name, path: app.path, volume: setting.volume,
                            muted: setting.muted, error: failures[app.id]?.message)
        }
        if captureConfirmed {
            next.capture = .granted
        } else if taps.values.contains(where: { t - $0.since >= Mixer.patience }) {
            next.capture = .waiting
        }
        guard next != snapshot else { return }
        snapshot = next
        onChange?(next)
    }
}
