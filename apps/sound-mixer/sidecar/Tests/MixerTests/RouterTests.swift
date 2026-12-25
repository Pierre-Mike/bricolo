import Foundation
import Testing
@testable import MixerCore

@Suite struct RouterTests {
    let engine = FakeEngine()
    let host: MixerHost
    var router: Router { Router(host) }

    init() async throws {
        engine.running = [player(1, "a"), player(2, "b\tc")]
        host = MixerHost(Mixer(engine: engine, store: SettingsStore(url: nil), ownPid: 1))
        _ = try await host.perform { $0.refresh() }
    }

    func get(_ target: String, _ headers: [String: String] = [:]) async -> Response {
        let (path, query) = splitTarget(target)
        return await router.handle(Request(method: "GET", path: path, query: query,
                                           headers: ["host": "127.0.0.1:8808"].merging(headers) { $1 }))
    }

    func post(_ path: String, _ body: String, _ headers: [String: String] = [:]) async -> Response {
        let all = ["host": "127.0.0.1:8808", "content-type": "application/json"].merging(headers) { $1 }
        return await router.handle(Request(method: "POST", path: path, headers: all, body: Data(body.utf8)))
    }

    func text(_ response: Response) -> String { String(decoding: response.body, as: UTF8.self) }

    func apps(_ response: Response) -> [[String: Any]] {
        let object = (try? JSONSerialization.jsonObject(with: response.body)) as? [String: Any]
        return object?["apps"] as? [[String: Any]] ?? []
    }

    @Test func answersHealthAndApps() async {
        #expect(text(await get("/health")) == #"{"capture":"unknown","ready":true}"#)
        #expect(apps(await get("/apps")).map { $0["volume"] as? Int } == [100, 100])
        #expect(text(await get("/apps?format=lines")) == "unknown\na\t100\t0\ta\t\nb c\t100\t0\tb c\t\n")
        #expect(await get("/nope").status == 404)
    }

    @Test func setsMutesAndResets() async {
        let set = await post("/apps", #"{"id": "a", "volume": 39.6}"#)
        #expect(set.status == 200 && apps(set)[0]["volume"] as? Int == 40)
        #expect(engine.taps["a"] != nil)
        #expect(apps(await post("/apps", #"{"id": "a", "muted": true}"#))[0]["muted"] as? Bool == true)
        #expect(apps(await post("/mute", #"{"muted": true}"#)).allSatisfy { $0["muted"] as? Bool == true })
        #expect(apps(await post("/reset", "{}")).allSatisfy { $0["muted"] as? Bool == false && $0["volume"] as? Int == 100 })
    }

    @Test func refusesBadCalls() async {
        for body in ["", "[]", "{}", #"{"id": "a"}"#, #"{"id": "a", "volume": 101}"#, #"{"id": "a", "volume": true}"#,
                     #"{"id": "a", "muted": 1}"#, #"{"volume": 3}"#] {
            #expect(await post("/apps", body).status == 400, "\(body)")
        }
        #expect(await post("/mute", "{}").status == 400)
        #expect(await post("/apps", #"{"id": "zzz", "volume": 3}"#).status == 404)
        #expect(await post("/nope", "{}").status == 404)
        #expect(engine.starts.isEmpty)
    }

    @Test func refusesWebPages() async {
        let mute = #"{"muted": true}"#
        #expect(await get("/apps", ["host": "evil.example"]).status == 403)
        #expect(await get("/apps", ["origin": "https://evil.example"]).status == 403)
        #expect(await post("/mute", mute, ["origin": "http://127.0.0.1:8808"]).status == 403)
        #expect(await post("/mute", mute, ["origin": "null"]).status == 403)
        // What a page can send without a preflight.
        for type in ["text/plain", "application/x-www-form-urlencoded", "multipart/form-data", ""] {
            #expect(await post("/mute", mute, ["content-type": type]).status == 415)
        }
        let preflight = await router.handle(Request(method: "OPTIONS", path: "/mute", headers: ["host": "127.0.0.1:8808"]))
        #expect(preflight.status == 405)
        #expect(engine.starts.isEmpty)
    }

    @Test func stopsForGood() async {
        _ = await post("/mute", #"{"muted": true}"#)
        host.shutdown(timeout: 5)
        #expect(engine.taps.isEmpty)
        #expect(await post("/mute", #"{"muted": true}"#).status == 500)
        #expect(engine.taps.isEmpty)
    }
}
