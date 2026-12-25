import Foundation
@testable import MixerCore

/// Records what the mixer asks and answers what the test sets.
final class FakeEngine: MixerEngine {
    struct Started: Equatable {
        var objects: [UInt32]
        var gain: Float
        var muting: Bool
    }

    var running: [AudioProcess] = []
    var infos: [String: AppInfo] = [:]
    var taps: [String: Started] = [:]
    var starts: [String] = []
    var updates: [String] = []
    var stops: [String] = []
    var scans = 0
    /// Whether taps deliver sound: the permission, and an app that is not silent.
    var heard = true
    var alive = true
    var startError: String?
    var updateError: String?

    func processes() -> [AudioProcess] {
        scans += 1
        return running
    }
    func appInfo(at path: String) -> AppInfo? { infos[path] }

    func start(_ id: String, objects: [UInt32], gain: Float, muting: Bool) throws {
        starts.append(id)
        if let startError { throw EngineError(startError) }
        precondition(taps[id] == nil, "\(id) is tapped twice")
        taps[id] = Started(objects: objects, gain: gain, muting: muting)
    }

    func update(_ id: String, objects: [UInt32], gain: Float, muting: Bool) throws {
        updates.append(id)
        precondition(taps[id] != nil, "\(id) is not tapped")
        if let updateError { throw EngineError(updateError) }
        taps[id] = Started(objects: objects, gain: gain, muting: muting)
    }

    func setGain(_ id: String, _ gain: Float) { taps[id]!.gain = gain }
    func status(_ id: String) -> TapStatus { TapStatus(heard: heard, alive: alive) }
    func stop(_ id: String) {
        stops.append(id)
        precondition(taps.removeValue(forKey: id) != nil, "\(id) is not tapped")
    }
}

final class Clock {
    var time = 100.0
}

/// A fresh folder under the system temp folder, removed by the caller.
func tempFolder() -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("sound-mixer-\(UUID().uuidString)")
    try! FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

func player(_ object: UInt32, _ bundle: String, playing: Bool = true) -> AudioProcess {
    AudioProcess(object: object, pid: Int32(object) + 1000, bundleID: bundle, path: "/usr/local/bin/\(bundle)",
                 playing: playing)
}
