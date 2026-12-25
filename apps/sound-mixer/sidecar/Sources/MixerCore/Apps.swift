import Foundation

/// One row of the mixer: an app with every process it plays through.
public struct AppGroup: Equatable, Sendable {
    /// The bundle id, or `name:<program>` for a program without one.
    public var id: String
    public var name: String
    /// The app bundle, for the icon.
    public var path: String?
    /// The audio objects of all its processes, playing or not, sorted.
    public var objects: [UInt32]
    public var playing: Bool
}

/// The outermost app bundle that holds `path`: Google Chrome.app for
/// ".../Google Chrome.app/.../Google Chrome Helper.app/.../Google Chrome Helper".
public func outermostApp(_ path: String?) -> String? {
    guard let path else { return nil }
    let parts = path.split(separator: "/", omittingEmptySubsequences: false)
    guard let at = parts.firstIndex(where: { $0.hasSuffix(".app") && $0.count > 4 }) else { return nil }
    return parts[...at].joined(separator: "/")
}

func lastComponent(_ path: String) -> String {
    path.split(separator: "/").last.map(String.init) ?? path
}

/// Puts each process under its app: the bundle it lives in, else the bundle of
/// the program responsible for it, else itself.
public func groupApps(_ processes: [AudioProcess], excluding ownPid: Int32,
                      appInfo: (String) -> AppInfo?) -> [AppGroup] {
    var groups: [String: AppGroup] = [:]
    for process in processes where process.pid != ownPid {
        let id: String, name: String
        let app = outermostApp(process.path) ?? outermostApp(process.responsiblePath)
        if let app {
            let fallback = String(lastComponent(app).dropLast(4))
            let info = appInfo(app) ?? AppInfo(bundleID: nil, name: fallback)
            name = info.name.isEmpty ? fallback : info.name
            id = info.bundleID ?? "name:\(name)"
        } else if let bundle = process.bundleID, !bundle.isEmpty {
            id = bundle
            name = process.path.map(lastComponent) ?? bundle
        } else if let path = process.path {
            name = lastComponent(path)
            id = "name:\(name)"
        } else {
            continue // gone since the list was read
        }
        var group = groups[id] ?? AppGroup(id: id, name: name, path: app, objects: [], playing: false)
        group.objects.append(process.object)
        group.playing = group.playing || process.playing
        groups[id] = group
    }
    return groups.values
        .map { group in
            var group = group
            group.objects.sort()
            return group
        }
        .sorted { ($0.name.lowercased(), $0.id) < ($1.name.lowercased(), $1.id) }
}
