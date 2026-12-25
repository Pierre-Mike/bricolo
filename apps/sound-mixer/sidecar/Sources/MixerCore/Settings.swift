import Foundation

/// What the user chose for one app.
public struct AppSetting: Codable, Equatable, Sendable {
    /// 0 to 100.
    public var volume: Int
    public var muted: Bool

    public init(volume: Int = 100, muted: Bool = false) {
        self.volume = min(max(volume, 0), 100)
        self.muted = muted
    }

    /// Full volume and not muted: the app needs no tap.
    public var isNeutral: Bool { volume >= 100 && !muted }

    /// The factor for the samples. The square makes the slider even to the
    /// ear: the middle is -12 dB, which sounds about half as loud.
    public var gain: Float {
        guard !muted else { return 0 }
        let v = Float(min(max(volume, 0), 100)) / 100
        return v * v
    }
}

/// The settings by app id, in a JSON file. Only apps that differ from full
/// volume are in it.
public final class SettingsStore {
    let url: URL?
    var saved: [String: AppSetting]

    /// A nil `url` keeps nothing. A file that cannot be read counts as empty.
    public init(url: URL?) {
        self.url = url
        let data = url.flatMap { try? Data(contentsOf: $0) }
        let loaded = data.flatMap { try? JSONDecoder().decode([String: AppSetting].self, from: $0) } ?? [:]
        // Through the initializer, which puts a hand-edited volume in range.
        saved = loaded.mapValues { AppSetting(volume: $0.volume, muted: $0.muted) }.filter { !$0.value.isNeutral }
    }

    public func load() -> [String: AppSetting] { saved }

    /// Writes the file if something changed.
    public func save(_ settings: [String: AppSetting]) throws {
        let kept = settings.filter { !$0.value.isNeutral }
        guard kept != saved else { return }
        if let url {
            try FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
            let encoder = JSONEncoder()
            encoder.outputFormatting = [.sortedKeys, .prettyPrinted]
            try encoder.encode(kept).write(to: url, options: .atomic)
        }
        saved = kept
    }
}
