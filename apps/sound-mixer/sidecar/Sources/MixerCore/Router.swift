import Foundation

/// The HTTP API. See the header of Sources/sound-mixer/main.swift.
///
/// Nothing here is for a browser, so every request with an `Origin` is
/// refused. A write also has to be JSON, which a web page can only send
/// cross-site after a preflight that this server does not answer.
public final class Router: Sendable {
    let host: MixerHost

    public init(_ host: MixerHost) {
        self.host = host
    }

    public func handle(_ request: Request) async -> Response {
        guard isLoopbackHost(request.headers["host"]) else { return .text(403, "loopback only") }
        guard request.headers["origin"] == nil else { return .text(403, "not for web pages") }
        switch (request.method, request.path) {
        case ("GET", "/health"):
            return .json(200, ["ready": true, "capture": host.snapshot.capture.rawValue])
        case ("GET", "/apps"):
            return request.query["format"] == "lines" ? lines(host.snapshot) : json(host.snapshot)
        case ("POST", _):
            guard request.contentType == "application/json" else {
                return .text(415, "send Content-Type: application/json")
            }
            return await write(request)
        case ("GET", _), ("HEAD", _):
            return .text(404, "not found")
        default:
            return .text(405, "GET or POST")
        }
    }

    struct AppCall: Decodable {
        var id: String
        var volume: Double?
        var muted: Bool?
    }

    struct MuteCall: Decodable {
        var muted: Bool
    }

    func write(_ request: Request) async -> Response {
        do {
            switch request.path {
            case "/apps":
                guard let call = decode(AppCall.self, request), call.volume != nil || call.muted != nil,
                      call.volume.map({ (0...100).contains($0) }) ?? true else {
                    return .text(400, #"send {"id": ..., "volume": 0 to 100, "muted": true or false}"#)
                }
                let volume = call.volume.map { Int($0.rounded()) }
                return json(try await host.perform { try $0.set(call.id, volume: volume, muted: call.muted) })
            case "/mute":
                guard let call = decode(MuteCall.self, request) else {
                    return .text(400, #"send {"muted": true or false}"#)
                }
                return json(try await host.perform { $0.muteAll(call.muted) })
            case "/reset":
                return json(try await host.perform { $0.reset() })
            default:
                return .text(404, "not found")
            }
        } catch MixerError.unknownApp(let id) {
            return .text(404, "not playing, and no volume saved: \(id)")
        } catch {
            return .text(500, "\(error)")
        }
    }

    func decode<T: Decodable>(_ type: T.Type, _ request: Request) -> T? {
        try? JSONDecoder().decode(type, from: request.body)
    }

    func json(_ snapshot: MixerSnapshot) -> Response {
        let apps = snapshot.apps.map { app -> [String: Any] in
            var out: [String: Any] = ["id": app.id, "name": app.name, "volume": app.volume, "muted": app.muted]
            if let error = app.error { out["error"] = error }
            return out
        }
        return .json(200, ["apps": apps, "capture": snapshot.capture.rawValue])
    }

    /// For scripts, which have no JSON parser: the capture state on the first
    /// line, then one app per line as id, volume, muted (1 or 0), name and
    /// error (empty when there is none), with tabs between.
    func lines(_ snapshot: MixerSnapshot) -> Response {
        func plain(_ s: String) -> String {
            String(s.map { $0.isNewline || $0 == "\t" ? " " : $0 })
        }
        let rows = snapshot.apps.map {
            "\(plain($0.id))\t\($0.volume)\t\($0.muted ? 1 : 0)\t\(plain($0.name))\t\(plain($0.error ?? ""))"
        }
        return .text(200, ([snapshot.capture.rawValue] + rows).joined(separator: "\n"))
    }
}
