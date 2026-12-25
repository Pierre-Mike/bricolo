import Foundation

/// A process that is a client of the audio system.
public struct AudioProcess: Equatable, Sendable {
    /// Core Audio's id for it, which is what a tap takes.
    public var object: UInt32
    public var pid: Int32
    public var bundleID: String?
    public var path: String?
    /// The program macOS holds responsible for it. Safari plays through a
    /// system service that lives outside Safari.app, and only this names
    /// Safari.
    public var responsiblePath: String?
    /// It has output running, whether or not that is silence.
    public var playing: Bool

    public init(object: UInt32, pid: Int32, bundleID: String? = nil, path: String? = nil,
                responsiblePath: String? = nil, playing: Bool = true) {
        self.object = object
        self.pid = pid
        self.bundleID = bundleID
        self.path = path
        self.responsiblePath = responsiblePath
        self.playing = playing
    }
}

/// What an app bundle says about itself.
public struct AppInfo: Equatable, Sendable {
    public var bundleID: String?
    public var name: String

    public init(bundleID: String?, name: String) {
        self.bundleID = bundleID
        self.name = name
    }
}

public struct TapStatus: Equatable, Sendable {
    /// A sample other than zero has arrived since the last look.
    public var heard: Bool
    /// The audio thread still calls.
    public var alive: Bool

    public init(heard: Bool, alive: Bool) {
        self.heard = heard
        self.alive = alive
    }
}

/// What the mixer asks of the audio system. `CoreAudioEngine` is the real one;
/// the tests pass a fake.
public protocol MixerEngine: AnyObject {
    func processes() -> [AudioProcess]
    func appInfo(at path: String) -> AppInfo?
    /// Taps the processes and plays them on the default output at `gain`,
    /// starting from full volume. With `muting` false the tap only listens and
    /// the app keeps its normal sound. A throw leaves nothing behind.
    func start(_ id: String, objects: [UInt32], gain: Float, muting: Bool) throws
    /// Changes a running tap, and moves it to the default output if that is
    /// another device now. The old tap works until the new state is in effect,
    /// so the app's own sound does not come through in between, and the gain
    /// goes on from where it is. A throw leaves the tap as it was.
    func update(_ id: String, objects: [UInt32], gain: Float, muting: Bool) throws
    func setGain(_ id: String, _ gain: Float)
    /// Looks at a tap, and starts the next look.
    func status(_ id: String) -> TapStatus
    /// Removes the tap, so the app's normal sound returns.
    func stop(_ id: String)
}

public struct EngineError: Error, Equatable, CustomStringConvertible {
    public var description: String

    public init(_ description: String) {
        self.description = description
    }
}
