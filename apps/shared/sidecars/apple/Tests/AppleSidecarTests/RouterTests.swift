import AppleSidecarCore
import Foundation
import Testing

@Suite struct RouterTests {
    let engine = FakeEngine()
    var router: Router { Router(engine: engine, port: 8807, page: Data("PAGE".utf8)) }

    @Test func servesThePageAndHealth() async {
        let page = await router.handle(Request(method: "GET", path: "/", headers: local))
        #expect(page.status == 200 && text(page) == "PAGE")
        let health = await router.handle(Request(method: "GET", path: "/health", headers: local))
        #expect(json(health)["ready"] as? Bool == true)
        #expect(json(health)["llm"] as? String == "available")
        let missing = await router.handle(Request(method: "GET", path: "/nope", headers: local))
        #expect(missing.status == 404)
        let delete = await router.handle(Request(method: "DELETE", path: "/", headers: local))
        #expect(delete.status == 405)
    }

    @Test func refusesOtherHostsAndOrigins() async {
        let rebound = await router.handle(Request(method: "GET", path: "/health", headers: ["host": "evil.com"]))
        #expect(rebound.status == 403)
        let noHost = await router.handle(Request(method: "GET", path: "/health"))
        #expect(noHost.status == 403)
        let crossSite = await router.handle(post("/text", "hi", headers: ["origin": "https://evil.com"]))
        #expect(crossSite.status == 403)
        #expect(engine.calls.isEmpty)
        let sameSite = await router.handle(post("/text", "hi", headers: ["origin": "http://127.0.0.1:8807"]))
        #expect(sameSite.status == 200)
    }

    @Test func readsAPathAndQueryOptions() async throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("page.png")
        writePNG(solidImage(width: 64, height: 48), file)

        let r = await router.handle(post("/ocr?languages=fr-FR,en-US&fast=1&correct=0", file.path + "\n"))
        #expect(r.status == 200, "\(text(r))")
        #expect(engine.ocrOptions == OCROptions(languages: ["fr-FR", "en-US"], fast: true, correct: false))
        let body = json(r)
        #expect(body["text"] as? String == "hello")
        #expect(body["width"] as? Int == 64 && body["height"] as? Int == 48)
        #expect(body["image"] as? String == file.path)
        #expect(body["seconds"] is Double)
    }

    @Test func readsJSON() async throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("p.png")
        writePNG(solidImage(), file)
        let body = #"{"path": "\#(file.path)", "top": 3, "min": 0.25}"#
        let r = await router.handle(post("/classify", body, type: "application/json"))
        #expect(r.status == 200, "\(text(r))")
        #expect(engine.classifyArgs?.0 == 3 && engine.classifyArgs?.1 == 0.25)
        let ocr = await router.handle(post("/ocr", #"{"path": "\#(file.path)", "languages": ["de-DE"], "fast": true}"#, type: "application/json"))
        #expect(ocr.status == 200)
        #expect(engine.ocrOptions == OCROptions(languages: ["de-DE"], fast: true, correct: true))
    }

    @Test func explainsBadCalls() async throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let notImage = dir.appendingPathComponent("notes.txt")
        try "hello".write(to: notImage, atomically: true, encoding: .utf8)
        let image = dir.appendingPathComponent("p.png")
        writePNG(solidImage(), image)

        let cases: [(Request, String)] = [
            (post("/ocr", ""), "absolute image path"),
            (post("/ocr", "relative.png"), "must be absolute"),
            (post("/ocr", dir.appendingPathComponent("gone.png").path), "no such file"),
            (post("/ocr", notImage.path), "not an image"),
            (post("/ocr", "{", type: "application/json"), "not a JSON object"),
            (post("/ocr", #"{"text": "x"}"#, type: "application/json"), "path"),
            (post("/ocr?fast=maybe", image.path), "fast must be 1 or 0"),
            (post("/classify?top=0", image.path), "top must be"),
            (post("/subject?out=rel", image.path), "out must be an absolute folder"),
            (upload("/ocr", Data()), "empty image"),
            (post("/text", "   "), "send the text"),
            (post("/generate?temperature=5", "hi"), "temperature must be"),
            (post("/generate", #"{"prompt": "hi", "max_tokens": 0}"#, type: "application/json"), "max_tokens must be"),
        ]
        for (request, needle) in cases {
            let r = await router.handle(request)
            #expect(r.status == 400, "\(request.path) \(needle): \(r.status)")
            #expect(text(r).contains(needle), "\(text(r)) lacks \(needle)")
        }
        let r = await router.handle(post("/nope", "x"))
        #expect(r.status == 404)
    }

    @Test func writesTheSubjectNextToThePicture() async throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("cat.jpg.png")
        writePNG(solidImage(), file)
        let r = await router.handle(post("/subject?mask=1&crop=1", file.path))
        #expect(r.status == 200, "\(text(r))")
        let body = json(r)
        #expect(engine.crop == true)
        #expect(body["instances"] as? Int == 1)
        #expect(body["box"] as? [Int] == [1, 2, 30, 40])
        #expect(body["area"] as? Double == 0.25)
        let subject = dir.appendingPathComponent("cat.jpg.subject.png").path
        let mask = dir.appendingPathComponent("cat.jpg.mask.png").path
        #expect(body["subject"] as? String == subject)
        #expect(body["mask"] as? String == mask)
        #expect(decodeImage(try Data(contentsOf: URL(fileURLWithPath: subject))) != nil)
        #expect(FileManager.default.fileExists(atPath: mask))
        #expect(body["subject_image"] == nil)
    }

    @Test func writesIntoOutAndInline() async throws {
        let dir = tempFolder()
        defer { try? FileManager.default.removeItem(at: dir) }
        let file = dir.appendingPathComponent("p.png")
        writePNG(solidImage(), file)
        let out = dir.appendingPathComponent("new/folder")
        let r = await router.handle(post("/subject?inline=1&out=\(out.path)", file.path))
        let body = json(r)
        #expect(body["subject"] as? String == out.appendingPathComponent("p.subject.png").path)
        #expect((body["subject_image"] as? String)?.hasPrefix("data:image/png;base64,") == true)
        #expect(body["mask"] == nil)
    }

    @Test func answersAnUploadInline() async throws {
        let r = await router.handle(upload("/subject?out=/tmp/should-not-be-used&mask=1", pngData(solidImage())!))
        #expect(r.status == 200, "\(text(r))")
        let body = json(r)
        #expect(body["subject"] == nil)
        #expect(body["image"] == nil)
        #expect((body["subject_image"] as? String)?.hasPrefix("data:image/png;base64,") == true)
        #expect((body["mask_image"] as? String)?.hasPrefix("data:image/png;base64,") == true)
        #expect(!FileManager.default.fileExists(atPath: "/tmp/should-not-be-used"))
        let notImage = await router.handle(upload("/faces", Data("nope".utf8)))
        #expect(notImage.status == 400)
    }

    @Test func saysWhenThereIsNoSubject() async throws {
        engine.subjectResult = Subject(instances: 0, box: nil, area: 0, cutout: nil, mask: nil)
        let r = await router.handle(upload("/subject", pngData(solidImage())!))
        let body = json(r)
        #expect(body["instances"] as? Int == 0)
        #expect(body["subject"] is NSNull)
        #expect(body["box"] is NSNull)
        #expect(body["subject_image"] == nil)
    }

    @Test func routesEachImageEndpoint() async {
        let png = pngData(solidImage())!
        for path in ["/ocr", "/subject", "/classify", "/barcodes", "/faces"] {
            let r = await router.handle(upload(path, png))
            #expect(r.status == 200, "\(path)")
        }
        #expect(engine.calls == ["ocr", "subject", "classify", "barcodes", "faces"])
        #expect(engine.classifyArgs?.0 == 5 && engine.classifyArgs?.1 == 0.1)
    }

    @Test func analyzesText() async {
        let plain = await router.handle(post("/text", "  Paris is nice  "))
        #expect(json(plain)["language"] as? String == "en")
        let viaJSON = await router.handle(post("/text", #"{"text": "Bonjour"}"#, type: "application/json"))
        #expect(viaJSON.status == 200)
        #expect(engine.calls == ["analyze:Paris is nice", "analyze:Bonjour"])
    }

    @Test func generates() async {
        let plain = await router.handle(post("/generate?instructions=Be+brief&temperature=0.2&max_tokens=50", "Why is the sky blue?"))
        #expect(json(plain)["text"] as? String == "answer")
        #expect(engine.generated == GenerateRequest(prompt: "Why is the sky blue?", instructions: "Be brief", temperature: 0.2, maxTokens: 50))
        let viaJSON = await router.handle(post("/generate", #"{"prompt": "Hi", "instructions": ""}"#, type: "application/json"))
        #expect(viaJSON.status == 200)
        #expect(engine.generated == GenerateRequest(prompt: "Hi"))
    }

    @Test func mapsModelErrorsToStatuses() async {
        engine.generateError = .unavailable("appleIntelligenceNotEnabled")
        let off = await router.handle(post("/generate", "hi"))
        #expect(off.status == 503 && text(off).contains("appleIntelligenceNotEnabled"))
        engine.generateError = .refused("guardrails")
        let refused = await router.handle(post("/generate", "hi"))
        #expect(refused.status == 422)
    }
}
