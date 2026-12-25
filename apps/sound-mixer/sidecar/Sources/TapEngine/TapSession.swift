import CoreAudio
import Foundation
import MixerCore
import MixerRender

/// One tapped app: a process tap, a private aggregate device that joins the
/// tap to the output device, and the IOProc that plays the tap at a gain.
///
/// macOS mutes the app only while the IOProc reads the tap
/// (`mutedWhenTapped`), and removes a private tap when its process ends, so
/// the app's normal sound returns even after a crash.
final class TapSession {
    /// How long a new aggregate device may take to show its streams.
    static let readyTimeout = 2.0
    static let rampSeconds = 0.03
    /// The audio thread of a slow device may need this long to start.
    static let stallTimeout = 3.0

    /// The device it plays on.
    let output: AudioObjectID
    private(set) var muting: Bool
    private let uuid = UUID()
    private var tap = AudioObjectID(kAudioObjectUnknown)
    private var device = AudioObjectID(kAudioObjectUnknown)
    private var proc: AudioDeviceIOProcID?
    private var render: OpaquePointer?
    private var lastCycles: UInt64 = 0
    private var lastProgress = ProcessInfo.processInfo.systemUptime

    /// The gain ramps from `initial`, which is full volume where the app's own
    /// sound was. A `silent` session mutes the app and plays nothing until
    /// `setAudible`, for the time that another session still plays the app.
    init(objects processes: [UInt32], gain: Float, muting: Bool, output: AudioObjectID,
         from initial: Float = 1, silent: Bool = false) throws {
        self.output = output
        self.muting = muting
        do {
            try open(processes, gain: gain, from: initial, audible: muting && !silent)
        } catch {
            close()
            throw error
        }
    }

    deinit { close() }

    /// Whether sound has arrived since the last call.
    func takeHeard() -> Bool { render.map { sm_render_take_heard($0) } ?? false }

    /// The audio thread called since the last look, or not long ago.
    func alive() -> Bool {
        guard let render else { return false }
        let now = ProcessInfo.processInfo.systemUptime
        let cycles = sm_render_cycles(render)
        if cycles != lastCycles {
            lastCycles = cycles
            lastProgress = now
        }
        return now - lastProgress < TapSession.stallTimeout
    }

    func setGain(_ gain: Float) {
        if let render { sm_render_set_gain(render, gain) }
    }

    func setAudible(_ audible: Bool) {
        if let render { sm_render_set_audible(render, audible) }
    }

    /// Waits until the audio thread calls, which is when macOS starts to mute.
    func waitUntilRunning() throws {
        let deadline = ProcessInfo.processInfo.systemUptime + TapSession.readyTimeout
        while render.map({ sm_render_cycles($0) }) ?? 0 == 0 {
            guard ProcessInfo.processInfo.systemUptime < deadline else {
                throw EngineError("the audio device did not start")
            }
            usleep(5_000)
        }
    }

    /// Changes the running tap in place. False if macOS refuses; the tap is
    /// then as it was.
    func retarget(_ processes: [UInt32], muting: Bool) -> Bool {
        if !muting { setAudible(false) }
        var description = describeTap(processes, muting: muting)
        var address = makeAddress(kAudioTapPropertyDescription)
        let status = withUnsafeMutablePointer(to: &description) {
            AudioObjectSetPropertyData(tap, &address, 0, nil, UInt32(MemoryLayout<CATapDescription>.size), $0)
        }
        if status == noErr { self.muting = muting }
        setAudible(self.muting)
        return status == noErr
    }

    private func describeTap(_ processes: [UInt32], muting: Bool) -> CATapDescription {
        let description = CATapDescription(stereoMixdownOfProcesses: processes)
        description.uuid = uuid
        description.name = "bricolo sound-mixer"
        description.isPrivate = true
        description.muteBehavior = muting ? .mutedWhenTapped : .unmuted
        return description
    }

    private func open(_ processes: [UInt32], gain: Float, from initial: Float, audible: Bool) throws {
        guard let outputUID = string(output, kAudioDevicePropertyDeviceUID) else {
            throw EngineError("no output device")
        }
        // An aggregate device cannot hold another one.
        if value(output, kAudioDevicePropertyTransportType, initial: UInt32(0)) == kAudioDeviceTransportTypeAggregate {
            throw EngineError("a Multi-Output or aggregate device is the output; pick a single device")
        }

        try check(AudioHardwareCreateProcessTap(describeTap(processes, muting: muting), &tap), "cannot tap the app")

        // The output device is the clock; drift compensation resamples the
        // tap to it, so the IOProc sees one sample rate.
        let composition: [String: Any] = [
            kAudioAggregateDeviceNameKey: "bricolo sound-mixer",
            kAudioAggregateDeviceUIDKey: "bricolo-sound-mixer-\(UUID().uuidString)",
            kAudioAggregateDeviceIsPrivateKey: true,
            kAudioAggregateDeviceIsStackedKey: false,
            kAudioAggregateDeviceMainSubDeviceKey: outputUID,
            kAudioAggregateDeviceSubDeviceListKey: [[kAudioSubDeviceUIDKey: outputUID]],
            kAudioAggregateDeviceTapListKey: [[
                kAudioSubTapUIDKey: uuid.uuidString,
                kAudioSubTapDriftCompensationKey: true,
            ] as [String: Any]],
        ]
        try check(AudioHardwareCreateAggregateDevice(composition as CFDictionary, &device), "cannot make the audio device")

        // The device's own inputs (a USB headset's microphone) come first, and
        // the tap's stream after them.
        let ownInputs = streams(output, kAudioObjectPropertyScopeInput).count
        let inputs = try waitForStreams(after: ownInputs)
        let outputs = streams(device, kAudioObjectPropertyScopeOutput)
        for stream in inputs[ownInputs...] + outputs[...] { try checkFormat(stream) }

        let rate = value(device, kAudioDevicePropertyNominalSampleRate, initial: Float64(0)) ?? 0
        guard rate > 0 else { throw EngineError("the audio device has no sample rate") }
        let stereo = value(output, kAudioDevicePropertyPreferredChannelsForStereo, kAudioObjectPropertyScopeOutput,
                           initial: (UInt32(1), UInt32(2))) ?? (1, 2)
        guard let render = sm_render_create(initial, UInt32(rate * TapSession.rampSeconds), UInt32(ownInputs),
                                            max(stereo.0, 1) - 1, max(stereo.1, 1) - 1, audible) else {
            throw EngineError("out of memory")
        }
        self.render = render
        sm_render_set_gain(render, gain)

        try check(sm_render_attach(render, device, &proc), "cannot attach to the audio device")
        guard let proc else { throw EngineError("cannot attach to the audio device") }
        if ownInputs > 0 {
            try check(sm_render_skip_inputs(device, proc, UInt32(ownInputs), UInt32(inputs.count)),
                      "cannot leave the microphone closed")
        }
        try check(AudioDeviceStart(device, proc), "cannot start the audio device")
        lastProgress = ProcessInfo.processInfo.systemUptime
    }

    /// A new aggregate device answers before it has its streams.
    private func waitForStreams(after ownInputs: Int) throws -> [AudioObjectID] {
        let deadline = ProcessInfo.processInfo.systemUptime + TapSession.readyTimeout
        while true {
            let inputs = streams(device, kAudioObjectPropertyScopeInput)
            if inputs.count > ownInputs,
               !streams(device, kAudioObjectPropertyScopeOutput).isEmpty,
               value(device, kAudioDevicePropertyDeviceIsAlive, initial: UInt32(0)) == 1 {
                return inputs
            }
            guard ProcessInfo.processInfo.systemUptime < deadline else {
                throw EngineError("the audio device did not get ready")
            }
            usleep(20_000)
        }
    }

    private func checkFormat(_ stream: AudioObjectID) throws {
        guard let format = value(stream, kAudioStreamPropertyVirtualFormat, initial: AudioStreamBasicDescription()),
              format.mFormatID == kAudioFormatLinearPCM,
              format.mFormatFlags & kAudioFormatFlagIsFloat != 0,
              format.mBitsPerChannel == 32
        else { throw EngineError("the audio device does not take 32-bit float samples") }
    }

    /// In this order: the IOProc has to be gone before its render is freed.
    func close() {
        if let proc {
            AudioDeviceStop(device, proc)
            AudioDeviceDestroyIOProcID(device, proc)
        }
        proc = nil
        if device != kAudioObjectUnknown { AudioHardwareDestroyAggregateDevice(device) }
        device = AudioObjectID(kAudioObjectUnknown)
        if tap != kAudioObjectUnknown { AudioHardwareDestroyProcessTap(tap) }
        tap = AudioObjectID(kAudioObjectUnknown)
        if let render { sm_render_destroy(render) }
        render = nil
    }
}
