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
        // The first tap only listened, the second mutes. No other was started.
        #expect(engine.starts == ["a", "a"])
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

    @Test func keepsTheTapThroughAShortGap() throws {
        let m = try confirmed()
        engine.running = [player(1, "a", playing: false)]
        clock.time += Mixer.linger - 1
        m.refresh()
        #expect(engine.taps["a"] != nil)
        clock.time += 1
        m.refresh()
        #expect(engine.taps.isEmpty && m.snapshot.apps.isEmpty)
        // Its volume is still known when it plays again.
        engine.running = [player(1, "a")]
        m.refresh()
        #expect(engine.taps["a"]?.gain == 0.25)
    }

    @Test func tapsAgainWhenAnAppGetsAnotherProcess() throws {
        let m = try confirmed()
        engine.running.append(player(7, "a"))
        m.refresh()
        #expect(engine.taps["a"]?.objects == [1, 7])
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
        engine.starts = []
        m.outputChanged()
        #expect(engine.starts == ["a"] && engine.taps["a"]?.gain == 0.25)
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
