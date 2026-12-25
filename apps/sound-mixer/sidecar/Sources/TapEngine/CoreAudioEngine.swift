import CoreAudio
import Darwin
import Foundation
import MixerCore

/// Core Audio's process objects and taps. Everything but the change
/// notifications runs on the mixer's queue.
public final class CoreAudioEngine: MixerEngine, @unchecked Sendable {
    public enum Event: Sendable {
        /// A process came, went, started or stopped playing.
        case processes
        /// Another device became the default output.
        case output
    }

    private var sessions: [String: TapSession] = [:]
    private var watched: Set<AudioObjectID> = []
    private var apps: [String: AppInfo] = [:]
    private var onEvent: (@Sendable (Event) -> Void)?

    public init() {}

    /// Starts the notifications. `onEvent` is called on a thread of Core
    /// Audio's.
    public func watch(_ onEvent: @escaping @Sendable (Event) -> Void) {
        self.onEvent = onEvent
        listen(systemObject, kAudioHardwarePropertyProcessObjectList)
        listen(systemObject, kAudioHardwarePropertyDefaultOutputDevice)
    }

    // MARK: MixerEngine

    public func processes() -> [AudioProcess] {
        let list = objects(systemObject, kAudioHardwarePropertyProcessObjectList)
        // The listener of a process that is gone went with it.
        watched.formIntersection(list)
        for object in list where watched.insert(object).inserted {
            listen(object, kAudioProcessPropertyIsRunningOutput)
        }
        return list.compactMap { object in
            guard let pid = value(object, kAudioProcessPropertyPID, initial: pid_t(-1)), pid > 0 else { return nil }
            let path = executablePath(pid)
            // Only a program outside an app bundle needs to be traced.
            let responsible = outermostApp(path) == nil ? responsiblePid(pid).flatMap(executablePath) : nil
            let playing = value(object, kAudioProcessPropertyIsRunningOutput, initial: UInt32(0)) ?? 0
            return AudioProcess(object: object, pid: pid, bundleID: string(object, kAudioProcessPropertyBundleID),
                                path: path, responsiblePath: responsible, playing: playing != 0)
        }
    }

    public func appInfo(at path: String) -> AppInfo? {
        if let known = apps[path] { return known }
        guard let bundle = Bundle(path: path) else { return nil }
        let shown = FileManager.default.displayName(atPath: path)
        let name = shown.hasSuffix(".app") ? String(shown.dropLast(4)) : shown
        let info = AppInfo(bundleID: bundle.bundleIdentifier, name: name)
        apps[path] = info
        return info
    }

    public func start(_ id: String, objects: [UInt32], gain: Float, muting: Bool) throws {
        guard let output = value(systemObject, kAudioHardwarePropertyDefaultOutputDevice,
                                 initial: AudioObjectID(kAudioObjectUnknown)), output != kAudioObjectUnknown else {
            throw EngineError("no output device")
        }
        sessions[id] = try TapSession(objects: objects, gain: gain, muting: muting, output: output)
    }

    public func setGain(_ id: String, _ gain: Float) {
        sessions[id]?.setGain(gain)
    }

    public func status(_ id: String) -> TapStatus {
        guard let session = sessions[id] else { return TapStatus(heard: false, alive: false) }
        return TapStatus(heard: session.heard, alive: session.alive())
    }

    public func stop(_ id: String) {
        sessions.removeValue(forKey: id)?.close()
    }

    // MARK: Notifications

    /// Registered as a C function, because a Swift closure passed as a block
    /// is a new block each time. The engine lives as long as the process.
    private func listen(_ object: AudioObjectID, _ selector: AudioObjectPropertySelector) {
        var address = makeAddress(selector)
        AudioObjectAddPropertyListener(object, &address, { _, count, addresses, client in
            guard let client else { return noErr }
            let engine = Unmanaged<CoreAudioEngine>.fromOpaque(client).takeUnretainedValue()
            let output = (0..<Int(count)).contains(where: {
                addresses[$0].mSelector == kAudioHardwarePropertyDefaultOutputDevice
            })
            engine.onEvent?(output ? .output : .processes)
            return noErr
        }, Unmanaged.passUnretained(self).toOpaque())
    }
}

func executablePath(_ pid: pid_t) -> String? {
    var buffer = [CChar](repeating: 0, count: 4 * Int(PATH_MAX))
    guard proc_pidpath(pid, &buffer, UInt32(buffer.count)) > 0 else { return nil }
    return String(cString: buffer)
}

/// The program macOS holds responsible for a process, as Activity Monitor and
/// the privacy settings do. The call is not in a public header, so it is
/// looked up, and without it Safari shows under its audio service's name.
private let responsibility: (@convention(c) (pid_t) -> pid_t)? = {
    let everywhere = UnsafeMutableRawPointer(bitPattern: -2) // RTLD_DEFAULT
    guard let symbol = dlsym(everywhere, "responsibility_get_pid_responsible_for_pid") else { return nil }
    return unsafeBitCast(symbol, to: (@convention(c) (pid_t) -> pid_t).self)
}()

func responsiblePid(_ pid: pid_t) -> pid_t? {
    guard let owner = responsibility?(pid), owner > 0, owner != pid else { return nil }
    return owner
}
