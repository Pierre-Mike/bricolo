import MixerRender
import Testing

/// Calls the audio thread's code with plain arrays.
@Suite struct RenderTests {
    /// Runs one cycle. A buffer is its channel count and its samples; the
    /// output starts out dirty.
    func run(_ render: OpaquePointer, _ input: [(Int, [Float])], _ outputs: [(Int, Int)]) -> [[Float]] {
        var made: [UnsafeMutableBufferPointer<Float>] = []
        func buffer(_ channels: Int, _ samples: [Float]) -> sm_buffer {
            let memory = UnsafeMutableBufferPointer<Float>.allocate(capacity: samples.count)
            _ = memory.initialize(from: samples)
            made.append(memory)
            return sm_buffer(channels: UInt32(channels), bytes: UInt32(samples.count * 4), data: memory.baseAddress)
        }
        defer { made.forEach { $0.deallocate() } }
        let ins = input.map { buffer($0.0, $0.1) }
        let first = made.count
        let outs = outputs.map { buffer($0.0, Array(repeating: 9, count: $0.0 * $0.1)) }
        sm_render_process(render, ins, UInt32(ins.count), outs, UInt32(outs.count))
        return made[first...].map(Array.init)
    }

    func make(gain: Float = 1, ramp: UInt32 = 4, skip: UInt32 = 0, left: UInt32 = 0, right: UInt32 = 1,
              audible: Bool = true) -> OpaquePointer {
        sm_render_create(gain, ramp, skip, left, right, audible)!
    }

    @Test func rampsWithoutAJump() {
        let r = make()
        defer { sm_render_destroy(r) }
        sm_render_set_gain(r, 0)
        let ones = [Float](repeating: 1, count: 12)
        #expect(run(r, [(2, ones)], [(2, 6)]) == [[0.75, 0.75, 0.5, 0.5, 0.25, 0.25, 0, 0, 0, 0, 0, 0]])
        // Turned back halfway, it goes on from where it is.
        sm_render_set_gain(r, 1)
        #expect(run(r, [(2, [1, 1, 1, 1])], [(2, 2)]) == [[0.25, 0.25, 0.5, 0.5]])
        sm_render_set_gain(r, 0.5)
        #expect(run(r, [(2, ones)], [(2, 6)])[0].allSatisfy { $0 == 0.5 })
        #expect(sm_render_cycles(r) == 3)
    }

    @Test func readsSeparateChannelsAndPlaysMono() {
        let r = make()
        defer { sm_render_destroy(r) }
        #expect(run(r, [(1, [1, 0.5]), (1, [0, 0.5])], [(1, 2)]) == [[0.5, 0.5]])
        #expect(run(r, [(1, [0.25, 0.5])], [(2, 2)]) == [[0.25, 0.25, 0.5, 0.5]])
    }

    @Test func playsOnTheDevicesStereoPair() {
        let r = make(left: 2, right: 3)
        defer { sm_render_destroy(r) }
        #expect(run(r, [(2, [0.1, 0.2])], [(4, 1)]) == [[0, 0, 0.1, 0.2]])
        #expect(run(r, [(2, [0.1, 0.2])], [(2, 1), (2, 1)]) == [[0, 0], [0.1, 0.2]])
        // A pair the device does not have falls back to the first two.
        #expect(run(r, [(2, [0.1, 0.2])], [(2, 1)]) == [[0.1, 0.2]])
    }

    @Test func neverPlaysTheMicrophone() {
        let r = make(skip: 1)
        defer { sm_render_destroy(r) }
        #expect(run(r, [(1, [0.9]), (2, [0.1, 0.2])], [(2, 1)]) == [[0.1, 0.2]])
        #expect(run(r, [(1, [0.9])], [(2, 1)]) == [[0, 0]])
    }

    @Test func listensInSilence() {
        let r = make(audible: false)
        defer { sm_render_destroy(r) }
        #expect(run(r, [(2, [0, 0, 0, 0])], [(2, 2)]) == [[0, 0, 0, 0]])
        #expect(!sm_render_take_heard(r))
        #expect(run(r, [(2, [0, 0, 0, 0.001])], [(2, 2)]) == [[0, 0, 0, 0]])
        #expect(sm_render_take_heard(r))
        // Each look starts anew.
        #expect(!sm_render_take_heard(r))
    }

    @Test func takesOverAtTheGainItWasGiven() {
        let r = make(gain: 0.5, audible: false)
        defer { sm_render_destroy(r) }
        #expect(run(r, [(2, [1, 1])], [(2, 1)]) == [[0, 0]])
        sm_render_set_audible(r, true)
        #expect(run(r, [(2, [1, 1])], [(2, 1)]) == [[0.5, 0.5]])
        sm_render_set_audible(r, false)
        #expect(run(r, [(2, [1, 1])], [(2, 1)]) == [[0, 0]])
    }

    @Test func fillsWithSilenceWhatTheTapDoesNotSend() {
        let r = make()
        defer { sm_render_destroy(r) }
        #expect(run(r, [(2, [1, 1])], [(2, 3)]) == [[1, 1, 0, 0, 0, 0]])
        #expect(run(r, [], [(2, 1)]) == [[0, 0]])
        #expect(run(r, [(2, [1, 1, 1, 1])], [(2, 1)]) == [[1, 1]])
    }
}
