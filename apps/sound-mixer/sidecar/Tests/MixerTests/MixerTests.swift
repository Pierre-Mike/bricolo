import Foundation
import Testing
@testable import MixerCore

@Suite struct MixerTests {
    let engine = FakeEngine()
    let clock = Clock()

    func mixer(_ store: SettingsStore = SettingsStore(url: nil)) -> Mixer {
        let clock = clock
        return Mixer(engine: engine, store: store, ownPid: 1, now: { clock.time })
    }

    /// A mixer that has the permission and plays `a` and `b`.
    func confirmed() throws -> Mixer {
        engine.running = [player(1, "a"), player(2, "b")]
        let m = mixer()
        m.refresh()
        try m.set("a", volume: 50)
        m.refresh()
        #expect(m.snapshot.capture == .granted)
        return m
    }

    /// Lets time pass as `MixerHost` does.
    func run(_ m: Mixer, seconds: Double) {
        let end = clock.time + seconds
        while clock.time < end {
            clock.time += min(m.nextDelay, max(end - clock.time, 0.001))
            m.tick()
        }
    }

    @Test func gainFollowsTheSlider() {
        #expect(AppSetting(volume: 100).gain == 1)
        #expect(AppSetting(volume: 50).gain == 0.25)
        #expect(AppSetting(volume: 0).gain == 0)
        #expect(AppSetting(volume: 80, muted: true).gain == 0)
        #expect(AppSetting(volume: 300).volume == 100)
        #expect(AppSetting().isNeutral && !AppSetting(volume: 99).isNeutral && !AppSetting(muted: true).isNeutral)
    }

    @Test func listsWhoPlaysAndTapsNobody() {
        engine.running = [player(1, "b"), player(2, "a"), player(3, "c", playing: false)]
        let m = mixer()
        m.refresh()
        #expect(m.snapshot.apps.map(\.id) == ["a", "b"])
        #expect(m.snapshot.apps.allSatisfy { $0.volume == 100 && !$0.muted })
        #expect(engine.starts.isEmpty)
        #expect(m.nextDelay == 2)
    }

    @Test func tapsOnlyTheAppThatChanged() throws {
        let m = try confirmed()
        #expect(engine.taps == ["a": .init(objects: [1], gain: 0.25, muting: true)])
        try m.set("a", muted: true)
        #expect(engine.taps["a"]?.gain == 0)
        try m.set("a", muted: false)
        #expect(engine.taps["a"]?.gain == 0.25)
        // The tap only listened first. No other was started.
        #expect(engine.starts == ["a"] && engine.stops.isEmpty)
    }

    @Test func leavesAnAppAudibleUntilSoundArrives() throws {
        engine.running = [player(1, "a")]
        engine.heard = false
        let m = mixer()
        m.refresh()
        try m.set("a", muted: true)
        #expect(engine.taps["a"]?.muting == false)
        #expect(m.snapshot.capture == .unknown)
        #expect(m.nextDelay < 1)

        clock.time += Mixer.patience
        m.refresh()
        #expect(m.snapshot.capture == .waiting)
        #expect(engine.taps["a"]?.muting == false)

        engine.heard = true
        m.refresh()
        #expect(m.snapshot.capture == .granted)
        #expect(engine.taps["a"] == .init(objects: [1], gain: 0, muting: true))
    }

    @Test func fadesBackToFullVolumeBeforeLettingGo() throws {
        let m = try confirmed()
        try m.set("a", volume: 100)
        #expect(engine.taps["a"]?.gain == 1)
        clock.time += Mixer.release
        m.refresh()
        #expect(engine.taps.isEmpty)
    }

    @Test func keepsTheTapOfATurnedDownAppForAWhile() throws {
        let m = try confirmed()
        engine.running = [player(1, "a", playing: false)]
        clock.time += Mixer.linger
        m.refresh()
        #expect(m.snapshot.apps.isEmpty && engine.taps["a"]?.gain == 0.25)
        clock.time += Mixer.hold - Mixer.linger
        m.refresh()
        #expect(engine.taps.isEmpty)
        // Its volume is still known when it plays again.
        engine.running = [player(1, "a")]
        m.refresh()
        #expect(engine.taps["a"]?.gain == 0.25)
    }

    @Test func keepsTheTapOfAMutedAppWhileItRuns() throws {
        let m = try confirmed()
        try m.set("a", muted: true)
        engine.running = [player(1, "a", playing: false)]
        clock.time += 3600
        m.refresh()
        #expect(engine.taps["a"] == .init(objects: [1], gain: 0, muting: true))
        #expect(m.snapshot.apps.isEmpty && engine.stops.isEmpty)
        engine.running = []
        m.refresh()
        #expect(engine.taps.isEmpty)
    }

    @Test func tapsAgainWhenAnAppGetsAnotherProcess() throws {
        let m = try confirmed()
        engine.running.append(player(7, "a"))
        m.refresh()
        #expect(engine.taps["a"] == .init(objects: [1, 7], gain: 0.25, muting: true))
        // Without a moment at full volume.
        #expect(engine.stops.isEmpty)
    }

    @Test func keepsTheOldTapWhenTheChangeFails() throws {
        let m = try confirmed()
        engine.updates = []
        engine.updateError = "no luck"
        engine.running.append(player(7, "a"))
        m.refresh()
        try m.set("a", volume: 0)
        #expect(engine.taps["a"] == .init(objects: [1], gain: 0, muting: true))
        #expect(engine.updates == ["a"] && m.snapshot.apps.first?.error == "no luck")
        engine.updateError = nil
        clock.time += Mixer.retryAfter
        m.refresh()
        #expect(engine.taps["a"]?.objects == [1, 7] && m.snapshot.apps.first?.error == nil)
    }

    @Test func aFailureLeavesTheAppAloneAndSaysWhy() throws {
        engine.running = [player(1, "a")]
        engine.startError = "no luck"
        let m = mixer()
        m.refresh()
        try m.set("a", volume: 20)
        #expect(engine.taps.isEmpty)
        #expect(m.snapshot.apps.first?.error == "no luck")
        // A drag does not try once per step.
        try m.set("a", volume: 21)
        #expect(engine.starts.count == 1)

        engine.startError = nil
        clock.time += Mixer.retryAfter
        m.refresh()
        #expect(engine.taps["a"] != nil && m.snapshot.apps.first?.error == nil)
    }

    @Test func removesATapWhoseDeviceStopped() throws {
        let m = try confirmed()
        engine.alive = false
        m.refresh()
        #expect(engine.taps.isEmpty)
        #expect(m.snapshot.apps.first?.error == "the audio device stopped")
    }

    @Test func rebuildsOnAnotherOutput() throws {
        let m = try confirmed()
        try m.set("b", muted: true)
        engine.updates = []
        m.outputChanged()
        // The engine swaps each tap itself, the muted one first.
        #expect(engine.updates == ["b", "a"] && engine.stops.isEmpty)
        #expect(engine.taps["a"]?.gain == 0.25 && engine.taps["b"]?.gain == 0)
    }

    @Test func leavesAnAppAloneOnAnOutputThatCannotBeUsed() throws {
        let m = try confirmed()
        engine.updateError = "a Multi-Output device"
        engine.startError = engine.updateError
        m.outputChanged()
        #expect(engine.taps.isEmpty && m.snapshot.apps.first?.error == "a Multi-Output device")
    }

    @Test func givesTheSoundBackWhenThePermissionGoes() throws {
        let m = try confirmed()
        engine.heard = false
        run(m, seconds: Mixer.quiet + Mixer.scanEvery)
        #expect(engine.taps["a"]?.muting == false)
        // One silent app proves nothing about the others, but says so itself.
        #expect(m.snapshot.capture == .granted && m.snapshot.apps.first?.error == Mixer.unheard)
        // Another app does not lose its sound to find out the same.
        try m.set("b", volume: 50)
        #expect(engine.taps["b"]?.muting == false)
        run(m, seconds: Mixer.patience + Mixer.scanEvery)
        #expect(engine.taps["b"]?.muting == false && m.snapshot.capture == .waiting)

        engine.heard = true
        run(m, seconds: Mixer.release)
        #expect(engine.taps["a"] == .init(objects: [1], gain: 0.25, muting: true))
        #expect(m.snapshot.capture == .granted)
    }

    /// Plays `a` for `length` seconds every `every`, and answers how often its
    /// tap still muted it at the end of a sound.
    func sounds(_ m: Mixer, _ count: Int, length: Double, every: Double) -> Int {
        var muted = 0
        for _ in 0..<count {
            engine.running = [player(1, "a"), player(2, "b", playing: false)]
            m.refresh()
            run(m, seconds: length)
            if engine.taps["a"]?.muting == true { muted += 1 }
            engine.running = [player(1, "a", playing: false), player(2, "b", playing: false)]
            m.refresh()
            run(m, seconds: every - length)
        }
        return muted
    }

    @Test(arguments: [10.0, Mixer.hold + 60]) func shortSoundsComeBackToo(every: Double) throws {
        let m = try confirmed()
        engine.heard = false
        #expect(sounds(m, 20, length: 4, every: every) <= 2)
    }

    @Test func shortSoundsWithThePermissionStayTurnedDown() throws {
        let m = try confirmed()
        #expect(sounds(m, 20, length: 4, every: 10) == 20)
        #expect(engine.stops.isEmpty)
    }

    @Test func aSecondSilentAppMeansThePermissionIsGone() throws {
        engine.running = ["a", "b", "c"].enumerated().map { player(UInt32($0.offset) + 1, $0.element) }
        let m = mixer()
        m.refresh()
        for id in ["a", "b", "c"] { try m.set(id, volume: 50) }
        m.refresh()
        #expect(engine.taps.values.allSatisfy { $0.muting })
        // `c` pauses, so its own silence is never counted.
        engine.running[2] = player(3, "c", playing: false)
        m.refresh()
        engine.heard = false
        run(m, seconds: Mixer.quiet + Mixer.scanEvery)
        #expect(engine.taps.values.allSatisfy { !$0.muting })
        engine.running[2] = player(3, "c")
        m.refresh()
        #expect(engine.taps["c"]?.muting == false)
    }

    @Test func oneSilentAppDoesNotKeepAnotherFromBeingMuted() throws {
        let m = try confirmed()
        engine.heard = false
        run(m, seconds: Mixer.quiet + Mixer.patience + Mixer.scanEvery)
        #expect(m.snapshot.capture == .granted)
        try m.set("b", muted: true)
        #expect(engine.taps["b"] == .init(objects: [2], gain: 0, muting: true))
        // It keeps its tap while it does not play.
        engine.running = [player(1, "a"), player(2, "b", playing: false)]
        run(m, seconds: 60)
        #expect(engine.taps["b"]?.muting == true)
    }

    @Test func aSilentAppThatQuitProvesNothing() throws {
        let m = try confirmed()
        engine.heard = false
        run(m, seconds: Mixer.quiet + Mixer.scanEvery)
        engine.running = [player(2, "b")]
        m.refresh()
        try m.set("b", volume: 50)
        run(m, seconds: 2 * Mixer.quiet)
        #expect(m.snapshot.capture == .granted)
    }

    @Test func forgetsAFailureThatNoLongerMatters() throws {
        let m = try confirmed()
        engine.updateError = "no luck"
        engine.running.append(player(7, "a"))
        m.refresh()
        #expect(m.snapshot.apps.first?.error == "no luck")
        engine.running.removeLast()
        m.refresh()
        #expect(m.snapshot.apps.first?.error == nil)
    }

    @Test func aPauseIsNoReasonToDoubt() throws {
        let m = try confirmed()
        engine.heard = false
        engine.running = [player(1, "a", playing: false)]
        m.refresh()
        run(m, seconds: 60)
        #expect(engine.taps["a"]?.muting == true && engine.stops.isEmpty)
        // Only the time it plays counts.
        engine.running = [player(1, "a")]
        m.refresh()
        run(m, seconds: Mixer.quiet - 1)
        #expect(engine.taps["a"]?.muting == true)
        run(m, seconds: 1 + Mixer.scanEvery)
        #expect(engine.taps["a"]?.muting == false)
    }

    @Test func aMutedAppStaysMutedWhileItIsQuiet() throws {
        let m = try confirmed()
        try m.set("a", muted: true)
        engine.heard = false
        run(m, seconds: 60)
        #expect(engine.taps["a"]?.muting == true && engine.stops.isEmpty)
        // Turned up, it is not left to a tap that delivered nothing.
        try m.set("a", muted: false)
        #expect(engine.taps["a"]?.muting == false)
    }

    @Test func longPausesDoNotGoBackAndForth() throws {
        let m = try confirmed()
        for _ in 0..<20 {
            engine.heard = false
            run(m, seconds: 9)
            engine.heard = true
            run(m, seconds: 3)
        }
        // Once or twice, then it waits longer than the pauses last.
        #expect((1...2).contains(engine.stops.count))
        #expect(engine.taps["a"]?.muting == true)
    }

    @Test func scansLessOftenWhileItWaitsForSound() throws {
        engine.running = [player(1, "a")]
        engine.heard = false
        let m = mixer()
        m.refresh()
        try m.set("a", muted: true)
        engine.scans = 0
        run(m, seconds: 60)
        #expect((25...31).contains(engine.scans))
        #expect(engine.taps["a"]?.muting == false)
        // Yet it mutes as soon as sound arrives.
        engine.heard = true
        run(m, seconds: Mixer.release)
        #expect(engine.taps["a"]?.muting == true)
    }

    @Test func mutesAllAndResets() throws {
        let m = try confirmed()
        m.muteAll(true)
        #expect(engine.taps.mapValues(\.gain) == ["a": 0, "b": 0])
        m.muteAll(false)
        #expect(engine.taps["a"]?.gain == 0.25 && engine.taps["b"]?.gain == 1)
        m.reset()
        clock.time += Mixer.release
        m.refresh()
        #expect(engine.taps.isEmpty && m.snapshot.apps.allSatisfy { $0.volume == 100 })
    }

    @Test func refusesWhatItDoesNotKnow() throws {
        let m = try confirmed()
        #expect(throws: MixerError.unknownApp("zzz")) { try m.set("zzz", volume: 1) }
        #expect(throws: MixerError.badVolume) { try m.set("a", volume: 101) }
    }

    @Test func shutdownRemovesEveryTapAndSaves() throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("new/volumes.json")
        engine.running = [player(1, "a"), player(2, "b")]
        let m = mixer(SettingsStore(url: file))
        m.refresh()
        try m.set("a", volume: 30)
        try m.set("b", volume: 100)
        m.shutdown()
        #expect(engine.taps.isEmpty)
        // Full volume is not worth a line.
        #expect(SettingsStore(url: file).load() == ["a": AppSetting(volume: 30)])

        let next = mixer(SettingsStore(url: file))
        next.refresh()
        #expect(next.snapshot.apps.map(\.volume) == [30, 100])
        next.reset()
        #expect(SettingsStore(url: file).load().isEmpty)
    }

    @Test func survivesABadFile() throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("volumes.json")
        try Data("{oops".utf8).write(to: file)
        #expect(SettingsStore(url: file).load().isEmpty)
        try Data(#"{"a": {"volume": -5, "muted": false}}"#.utf8).write(to: file)
        #expect(SettingsStore(url: file).load() == ["a": AppSetting(volume: 0)])
    }
}
