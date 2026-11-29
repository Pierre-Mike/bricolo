import AppleEngine
import AppleSidecarCore
import Foundation
import Testing

/// The real models. Vision and NaturalLanguage need no permission or window,
/// so these run anywhere macOS does. The language model runs only with
/// APPLE_LLM_TESTS=1, since it needs Apple Intelligence turned on.
@Suite struct EngineTests {
    let engine = AppleEngine()

    @Test func readsText() throws {
        let result = try engine.ocr(textImage("Hello bricolo 2026"), OCROptions())
        let text = result["text"] as? String ?? ""
        #expect(text.contains("Hello bricolo 2026"), "\(text)")
        let line = try #require((result["lines"] as? [[String: Any]])?.first)
        let box = try #require(line["box"] as? [Int])
        // The text starts 40 px in, on a 900x220 picture, in the middle row.
        #expect(box[0] >= 30 && box[0] <= 60, "\(box)")
        #expect(box[1] > 40 && box[3] < 180, "\(box)")
        #expect((line["confidence"] as? Double ?? 0) > 0.5)
    }

    @Test func refusesALanguageVisionCannotRead() {
        #expect(throws: SidecarError.self) {
            try engine.ocr(textImage("x"), OCROptions(languages: ["xx-XX"]))
        }
    }

    @Test func readsAQRCode() throws {
        let result = try engine.barcodes(qrImage("https://example.com/bricolo"))
        let code = try #require((result["codes"] as? [[String: Any]])?.first)
        #expect(code["kind"] as? String == "qr")
        #expect(code["payload"] as? String == "https://example.com/bricolo")
    }

    @Test func findsNoFaceOnAPlainPicture() throws {
        let result = try engine.faces(solidImage(width: 400, height: 300))
        #expect((result["faces"] as? [Any])?.isEmpty == true)
    }

    @Test func labelsAPicture() throws {
        let result = try engine.classify(textImage("Invoice total 42"), top: 3, minimum: 0)
        let labels = try #require(result["labels"] as? [[String: Any]])
        #expect(labels.count == 3)
        let scores = labels.compactMap { $0["confidence"] as? Double }
        #expect(scores == scores.sorted(by: >))
    }

    @Test func findsNoSubjectOnAPlainPicture() throws {
        let subject = try engine.subject(solidImage(width: 400, height: 300), crop: false)
        #expect(subject.instances == 0)
        #expect(subject.cutout == nil)
    }

    @Test func analyzesText() throws {
        let result = try engine.analyze("Tim Cook a présenté le nouvel iPhone à Cupertino. Les clients d'Apple étaient ravis.")
        #expect(result["language"] as? String == "fr")
        let entities = try #require(result["entities"] as? [[String: Any]])
        let names = Dictionary(entities.map { ($0["text"] as! String, $0["kind"] as! String) }) { a, _ in a }
        #expect(names["Tim Cook"] == "person", "\(entities)")
        #expect(names["Cupertino"] == "place", "\(entities)")
        #expect(result["sentences"] as? Int == 2)
    }

    @Test func scoresSentiment() throws {
        let happy = try engine.analyze("I love this. It is wonderful and makes me very happy.")
        let sad = try engine.analyze("This is terrible. I hate it and it ruined my day.")
        let h = try #require(happy["sentiment"] as? Double)
        let s = try #require(sad["sentiment"] as? Double)
        #expect(h > 0 && s < 0, "\(h) \(s)")
    }

    @Test(.enabled(if: ProcessInfo.processInfo.environment["APPLE_LLM_TESTS"] == "1"))
    func generates() async throws {
        let result = try await engine.generate(GenerateRequest(
            prompt: "What is the capital of France? Answer with the city name only.", temperature: 0))
        #expect((result["text"] as? String ?? "").contains("Paris"))
    }
}
