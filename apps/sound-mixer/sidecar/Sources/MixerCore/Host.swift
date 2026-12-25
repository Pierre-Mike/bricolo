import Dispatch
import Foundation

/// Runs a `Mixer` on a queue of its own, because starting a tap can take a
/// second, and refreshes it when due.
public final class MixerHost: @unchecked Sendable {
    let mixer: Mixer
    let queue = DispatchQueue(label: "sound-mixer")
    let lock = NSLock()
    var latest = MixerSnapshot()
    var generation = 0
    var stopped = false

    public init(_ mixer: Mixer, onChange: @escaping @Sendable (MixerSnapshot) -> Void = { _ in }) {
        self.mixer = mixer
        mixer.onChange = { [weak self] snapshot in
            self?.lock.withLock { self?.latest = snapshot }
            onChange(snapshot)
        }
    }

    /// The last published state. Answers at once, whatever the mixer is doing.
    public var snapshot: MixerSnapshot { lock.withLock { latest } }

    /// Does `body` with the mixer, in the order of the calls.
    public func post(_ body: @escaping @Sendable (Mixer) -> Void) {
        queue.async { [self] in
            guard !stopped else { return }
            body(mixer)
            schedule()
        }
    }

    /// The same, and waits for the answer.
    public func perform(_ body: @escaping @Sendable (Mixer) throws -> Void) async throws -> MixerSnapshot {
        try await withCheckedThrowingContinuation { continuation in
            queue.async { [self] in
                do {
                    guard !stopped else { throw EngineError("the mixer is stopping") }
                    try body(mixer)
                    schedule()
                    continuation.resume(returning: mixer.snapshot)
                } catch {
                    continuation.resume(throwing: error)
                }
            }
        }
    }

    /// Removes every tap. Gives up after `timeout` seconds; macOS removes the
    /// taps of a process that ends.
    public func shutdown(timeout: Double) {
        let done = DispatchSemaphore(value: 0)
        queue.async { [self] in
            stopped = true
            mixer.shutdown()
            done.signal()
        }
        _ = done.wait(timeout: .now() + timeout)
    }

    func schedule() {
        generation += 1
        let due = generation
        queue.asyncAfter(deadline: .now() + mixer.nextDelay) { [self] in
            guard due == generation, !stopped else { return }
            mixer.refresh()
            schedule()
        }
    }
}
