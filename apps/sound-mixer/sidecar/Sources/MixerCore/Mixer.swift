import Foundation

/// Whether macOS lets the mixer hear other apps. No public call answers that:
/// without the permission a tap works and delivers silence.
public enum CaptureState: String, Sendable {
    /// Nothing was tapped yet.
    case unknown
    /// A tapped app says it plays, and nothing but silence arrives.
    case waiting
    /// Sound arrives, or did when a tap last had something to deliver.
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
/// without the permission it delivers silence. So until sound has arrived, a
/// tap only listens and leaves the app audible; the first sample proves the
/// permission, and then the taps mute.
///
/// The permission can go away while the mixer runs, and an app that plays
/// silence looks just the same. So when a turned-down app plays and its tap
/// delivers nothing but zeros for a while, the tap goes back to listening
/// until sound arrives. The zeros add up over short sounds, and one app's
/// silence says nothing certain about the others: until sound arrives again,
/// apps turned down next are listened to first, and only a second silent app
/// means that the permission is gone. A quiet app pays for that with a moment at full volume
/// when its sound returns (`release` at most, and the time to change the tap).
/// An app the user muted keeps its muting tap: silence is what they asked for,
/// and the doubt counts from the moment they turn it up.
///
/// Not thread safe: `MixerHost` calls it on one queue.
public final class Mixer {
    /// How long an app stays listed after it stops.
    static let linger = 5.0
    /// How long a turned-down app stays tapped after it stops, so that its
    /// next sound does not start at full volume. A muted app stays tapped as
    /// long as it runs.
    static let hold = 300.0
    /// Zeros for this long from an app that plays put the permission in doubt.
    /// It doubles for an app each time its sound returns, up to `longestQuiet`,
    /// so that an app with long pauses does not go back and forth.
    static let quiet = 5.0
    static let longestQuiet = 30.0
    /// A listening tap that heard nothing for this long means `waiting`.
    static let patience = 3.0
    /// The error of a turned-down app that plays and delivers only silence.
    static let unheard = "only silence arrives, so it plays at its normal volume"
    static let retryAfter = 10.0
    /// Longer than the render's ramp back to full volume.
    static let release = 0.1
    /// Reading the process list is the costly part of a refresh.
    static let scanEvery = 2.0

    struct Tap {
        var objects: [UInt32]
        var muting: Bool
        var since: Double
        /// Sound has arrived from it.
        var heard = false
        /// It only listens because it delivered silence for too long.
        var doubted = false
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
    /// When sound last arrived from any tap.
    var heardAt = -Double.infinity
    /// When `look` last ran.
    var lookedAt = 0.0
    /// Seconds an app played into a muting tap that delivered only zeros,
    /// since its last sound. It outlives the tap and the pauses.
    var silence: [String: Double] = [:]
    /// The apps that delivered only silence, and since when.
    var doubted: [String: Double] = [:]
    /// How long an app may deliver zeros, if not `quiet`.
    var allowance: [String: Double] = [:]
    var nextScan = 0.0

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

    /// Seconds until `tick` is due again.
    public var nextDelay: Double {
        let soon = taps.values.contains { !$0.muting || $0.releaseAt != nil }
        return soon ? Mixer.release : max(Mixer.release, nextScan - now())
    }

    /// The regular call. Between two scans it only looks at the taps, which
    /// costs next to nothing.
    public func tick() {
        if now() >= nextScan { refresh() } else { reconcile() }
    }

    /// Reads who is playing, then brings the taps in line.
    public func refresh() {
        let t = now()
        // Before the scan: what passed since the last look belongs to the
        // apps that played then.
        look(at: t)
        scan(at: t)
        reconcile()
        persist()
    }

    func scan(at t: Double) {
        nextScan = t + Mixer.scanEvery
        groups = groupApps(engine.processes(), excluding: ownPid, appInfo: engine.appInfo(at:))
        for group in groups where group.playing { lastPlayed[group.id] = t }
        let running = Set(groups.map(\.id))
        lastPlayed = lastPlayed.filter { running.contains($0.key) }
        allowance = allowance.filter { running.contains($0.key) }
    }

    /// What the taps have delivered, and whether they still run.
    func look(at t: Double) {
        let playing = Set(groups.filter(\.playing).map(\.id))
        let passed = t - lookedAt
        lookedAt = t
        for (id, tap) in taps {
            let status = engine.status(id)
            guard status.alive else {
                drop(id)
                fail(id, "the audio device stopped", at: t)
                continue
            }
            if status.heard {
                if !captureConfirmed { log("sound arrives: volumes are in effect") }
                captureConfirmed = true
                heardAt = t
                taps[id]?.heard = true
                silence[id] = nil
                doubted[id] = nil
            } else if playing.contains(id) {
                if tap.muting {
                    silence[id, default: 0] += min(passed, t - tap.since)
                } else if !tap.heard, t - tap.since >= Mixer.patience, doubted[id] == nil {
                    doubted[id] = t
                }
            }
        }
        // One silent app may just be quiet. Two, and no sound from anyone
        // since: the permission is gone.
        if captureConfirmed, suspects > 1 {
            log("only silence arrives: volumes are not in effect")
            captureConfirmed = false
        }
    }

    /// How many running apps fell silent since sound last arrived from any.
    var suspects: Int {
        groups.filter { app in doubted[app.id].map { $0 >= heardAt } ?? false }.count
    }

    /// Whether a tap may mute an app before sound has arrived from it. To mute
    /// is what the user asked for at a gain of 0, sound or not.
    func trusts(_ id: String, _ setting: AppSetting) -> Bool {
        captureConfirmed && (setting.gain == 0 || (doubted[id] == nil && suspects == 0))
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

    /// The default output changed: every tap plays on the old one. Each stays
    /// until its replacement runs. If the old device is gone, its taps stopped
    /// with it, so the muted apps go first.
    public func outputChanged() {
        failures = [:]
        let t = now()
        scan(at: t)
        func gain(_ id: String) -> Float { settings[id]?.gain ?? 1 }
        for id in taps.keys.sorted(by: { (gain($0), $0) < (gain($1), $1) }) {
            guard let tap = taps[id], tap.releaseAt == nil, let app = groups.first(where: { $0.id == id }) else {
                drop(id)
                continue
            }
            do {
                try engine.update(id, objects: app.objects, gain: gain(id), muting: tap.muting)
                taps[id]?.objects = app.objects
            } catch {
                // The old tap would mute the app here and play it there.
                drop(id)
                fail(id, "\(error)", at: t)
            }
        }
        reconcile()
        persist()
    }

    public func shutdown() {
        for id in taps.keys { drop(id) }
        persist()
    }

    var visible: [AppGroup] {
        let t = now()
        return groups.filter { app in lastPlayed[app.id].map { t - $0 < Mixer.linger } ?? false }
    }

    /// Whether a changed app should have a tap now.
    func wantsTap(_ app: AppGroup, _ setting: AppSetting, at t: Double) -> Bool {
        guard let last = lastPlayed[app.id] else { return false }
        if t - last < Mixer.linger { return true }
        // Listening to an app that does not play is of no use.
        guard taps[app.id]?.muting == true || trusts(app.id, setting) else { return false }
        return setting.gain == 0 || t - last < Mixer.hold
    }

    func reconcile() {
        let t = now()
        look(at: t)
        for id in taps.keys where !groups.contains(where: { $0.id == id }) { drop(id) }
        for app in groups {
            let setting = settings[app.id] ?? AppSetting()
            if setting.isNeutral {
                release(app.id, at: t)
            } else if !wantsTap(app, setting, at: t) {
                drop(app.id)
            } else if let tap = taps[app.id] {
                taps[app.id]?.releaseAt = nil
                let silent = silence[app.id] ?? 0 >= allowance[app.id] ?? Mixer.quiet
                if tap.muting, setting.gain > 0, silent || !captureConfirmed {
                    doubt(app, setting, at: t)
                } else {
                    adjust(app, setting, tap, at: t)
                }
            } else {
                start(app, setting, muting: trusts(app.id, setting), at: t)
            }
        }
        publish(at: t)
    }

    func start(_ app: AppGroup, _ setting: AppSetting, muting: Bool, at t: Double) {
        if let failure = failures[app.id], t < failure.retryAt { return }
        do {
            try engine.start(app.id, objects: app.objects, gain: setting.gain, muting: muting)
            taps[app.id] = Tap(objects: app.objects, muting: muting, since: t)
            failures[app.id] = nil
        } catch {
            fail(app.id, "\(error)", at: t)
        }
    }

    /// Brings a tap in line with the app's processes and volume, and lets a
    /// listening one mute once that is safe.
    func adjust(_ app: AppGroup, _ setting: AppSetting, _ tap: Tap, at t: Double) {
        let muting = tap.muting || tap.heard || trusts(app.id, setting)
        let changed = tap.objects != app.objects || tap.muting != muting
        // A failed change that is no longer needed is no failure.
        if !changed { failures[app.id] = nil }
        let waiting = failures[app.id].map { t < $0.retryAt } ?? false
        guard changed, !waiting else {
            engine.setGain(app.id, setting.gain)
            return
        }
        do {
            try engine.update(app.id, objects: app.objects, gain: setting.gain, muting: muting)
            failures[app.id] = nil
            taps[app.id]?.objects = app.objects
            guard muting, !tap.muting else { return }
            taps[app.id]?.muting = true
            taps[app.id]?.doubted = false
            if tap.doubted, tap.heard {
                allowance[app.id] = min(2 * (allowance[app.id] ?? Mixer.quiet), Mixer.longestQuiet)
            }
        } catch {
            // The tap is as it was, which beats none.
            engine.setGain(app.id, setting.gain)
            fail(app.id, "\(error)", at: t)
        }
    }

    /// Gives an app its own sound back, because its tap delivers only silence,
    /// and listens for the sound to return. A new tap, not a changed one: it
    /// has to be certain that the muting ends.
    func doubt(_ app: AppGroup, _ setting: AppSetting, at t: Double) {
        log("\(app.id): it plays and only silence arrives, so its own sound is back")
        drop(app.id)
        doubted[app.id] = t
        start(app, setting, muting: false, at: t)
        taps[app.id]?.doubted = true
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
            let unheard = captureConfirmed && doubted[app.id] != nil && setting.gain > 0 && taps[app.id]?.muting == false
            return AppState(id: app.id, name: app.name, path: app.path, volume: setting.volume,
                            muted: setting.muted, error: failures[app.id]?.message ?? (unheard ? Mixer.unheard : nil))
        }
        if captureConfirmed {
            next.capture = .granted
        } else if taps.values.contains(where: { !$0.muting && t - $0.since >= Mixer.patience }) {
            next.capture = .waiting
        }
        guard next != snapshot else { return }
        snapshot = next
        onChange?(next)
    }
}
