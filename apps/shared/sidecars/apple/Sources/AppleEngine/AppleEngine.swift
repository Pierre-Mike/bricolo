import AppleSidecarCore
import CoreImage
import Foundation
import NaturalLanguage
import Vision
#if canImport(FoundationModels)
import FoundationModels
#endif

/// Apple's on-device models. Vision and NaturalLanguage ship with macOS and
/// run on the Neural Engine; Foundation Models is the Apple Intelligence
/// language model (macOS 26, with Apple Intelligence turned on).
public final class AppleEngine: Engine, @unchecked Sendable {
    let context = CIContext(options: [.useSoftwareRenderer: false])

    public init() {}

    public func health() -> [String: Any] {
        var health: [String: Any] = ["llm": llmStatus()]
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = .accurate
        health["ocr_languages"] = (try? request.supportedRecognitionLanguages()) ?? []
        return health
    }

    /// "available", or why the language model cannot run.
    public func llmStatus() -> String {
        #if canImport(FoundationModels)
        if #available(macOS 26, *) {
            switch SystemLanguageModel.default.availability {
            case .available: return "available"
            case .unavailable(let reason): return "\(reason)"
            }
        }
        #endif
        return "needs macOS 26"
    }

    // MARK: Vision

    public func ocr(_ image: CGImage, _ options: OCROptions) throws -> [String: Any] {
        let request = VNRecognizeTextRequest()
        request.recognitionLevel = options.fast ? .fast : .accurate
        request.usesLanguageCorrection = options.correct
        if options.languages.isEmpty {
            request.automaticallyDetectsLanguage = true
        } else {
            let supported = try request.supportedRecognitionLanguages()
            if let bad = options.languages.first(where: { !supported.contains($0) }) {
                throw SidecarError.badRequest("Vision cannot read \(bad); it reads \(supported.joined(separator: ", "))")
            }
            request.recognitionLanguages = options.languages
        }
        try VNImageRequestHandler(cgImage: image).perform([request])
        var lines: [[String: Any]] = []
        for observation in request.results ?? [] {
            guard let best = observation.topCandidates(1).first else { continue }
            lines.append([
                "text": best.string,
                "confidence": round3(best.confidence),
                "box": pixelBox(observation.boundingBox, width: image.width, height: image.height),
            ])
        }
        return ["text": lines.map { $0["text"] as! String }.joined(separator: "\n"), "lines": lines]
    }

    public func subject(_ image: CGImage, crop: Bool) throws -> Subject {
        let request = VNGenerateForegroundInstanceMaskRequest()
        let handler = VNImageRequestHandler(cgImage: image)
        try handler.perform([request])
        guard let observation = request.results?.first, !observation.allInstances.isEmpty else {
            return Subject(instances: 0, box: nil, area: 0, cutout: nil, mask: nil)
        }
        let instances = observation.allInstances
        let masked = try observation.generateMaskedImage(
            ofInstances: instances, from: handler, croppedToInstancesExtent: crop)
        let scaled = try observation.generateScaledMaskForImage(forInstances: instances, from: handler)
        let (mask, box, area) = maskStats(scaled)
        return Subject(instances: instances.count, box: box, area: area, cutout: cgImage(masked), mask: mask)
    }

    public func classify(_ image: CGImage, top: Int, minimum: Double) throws -> [String: Any] {
        let request = VNClassifyImageRequest()
        try VNImageRequestHandler(cgImage: image).perform([request])
        let labels = (request.results ?? [])
            .filter { Double($0.confidence) >= minimum }
            .sorted { $0.confidence > $1.confidence }
            .prefix(top)
            .map { ["label": $0.identifier.replacingOccurrences(of: "_", with: " "), "confidence": round3($0.confidence)] as [String: Any] }
        return ["labels": Array(labels)]
    }

    public func barcodes(_ image: CGImage) throws -> [String: Any] {
        let request = VNDetectBarcodesRequest()
        try VNImageRequestHandler(cgImage: image).perform([request])
        let codes = (request.results ?? []).map { code -> [String: Any] in
            let kind = code.symbology.rawValue.replacingOccurrences(of: "VNBarcodeSymbology", with: "")
            return [
                "kind": kind.lowercased(),
                "payload": code.payloadStringValue.map { $0 as Any } ?? NSNull(),
                "box": pixelBox(code.boundingBox, width: image.width, height: image.height),
            ]
        }
        return ["codes": codes]
    }

    public func faces(_ image: CGImage) throws -> [String: Any] {
        let request = VNDetectFaceRectanglesRequest()
        try VNImageRequestHandler(cgImage: image).perform([request])
        let faces = (request.results ?? []).map { face -> [String: Any] in
            var out: [String: Any] = [
                "box": pixelBox(face.boundingBox, width: image.width, height: image.height),
                "confidence": round3(face.confidence),
            ]
            if let roll = face.roll { out["roll"] = degrees(roll) }
            if let yaw = face.yaw { out["yaw"] = degrees(yaw) }
            return out
        }
        return ["faces": faces]
    }

    // MARK: NaturalLanguage

    public func analyze(_ text: String) throws -> [String: Any] {
        let recognizer = NLLanguageRecognizer()
        recognizer.processString(text)
        let guesses = recognizer.languageHypotheses(withMaximum: 3)
            .sorted { $0.value > $1.value }
            .map { ["language": $0.key.rawValue, "confidence": round3($0.value)] as [String: Any] }

        let tagger = NLTagger(tagSchemes: [.nameType, .sentimentScore])
        tagger.string = text
        if let language = recognizer.dominantLanguage {
            tagger.setLanguage(language, range: text.startIndex..<text.endIndex)
        }
        var entities: [[String: Any]] = []
        let kinds: [NLTag: String] = [.personalName: "person", .placeName: "place", .organizationName: "organization"]
        tagger.enumerateTags(in: text.startIndex..<text.endIndex, unit: .word, scheme: .nameType,
                             options: [.omitPunctuation, .omitWhitespace, .joinNames]) { tag, range in
            if let tag, let kind = kinds[tag] {
                entities.append(["text": String(text[range]), "kind": kind])
            }
            return true
        }

        var scores: [Double] = []
        tagger.enumerateTags(in: text.startIndex..<text.endIndex, unit: .paragraph, scheme: .sentimentScore,
                             options: []) { tag, _ in
            if let raw = tag?.rawValue, let score = Double(raw) { scores.append(score) }
            return true
        }
        var sentences = 0
        let tokenizer = NLTokenizer(unit: .sentence)
        tokenizer.string = text
        tokenizer.enumerateTokens(in: text.startIndex..<text.endIndex) { _, _ in
            sentences += 1
            return true
        }
        return [
            "language": recognizer.dominantLanguage.map { $0.rawValue as Any } ?? NSNull(),
            "languages": guesses,
            "entities": entities,
            "sentiment": scores.isEmpty ? NSNull() : round3(scores.reduce(0, +) / Double(scores.count)) as Any,
            "sentences": sentences,
        ]
    }

    // MARK: Foundation Models

    public func generate(_ call: GenerateRequest) async throws -> [String: Any] {
        #if canImport(FoundationModels)
        if #available(macOS 26, *) {
            let status = llmStatus()
            guard status == "available" else {
                throw SidecarError.unavailable("the Apple Intelligence model cannot run: \(status)")
            }
            let session = call.instructions.map { LanguageModelSession(instructions: $0) } ?? LanguageModelSession()
            let options = GenerationOptions(temperature: call.temperature, maximumResponseTokens: call.maxTokens)
            do {
                let response = try await session.respond(to: call.prompt, options: options)
                return ["text": response.content]
            } catch let error as LanguageModelSession.GenerationError {
                switch error {
                case .exceededContextWindowSize:
                    throw SidecarError.refused("the prompt and answer do not fit the model's 4096-token context")
                case .guardrailViolation:
                    throw SidecarError.refused("Apple's safety guardrails refused this prompt")
                case .unsupportedLanguageOrLocale:
                    throw SidecarError.refused("the model does not support this language")
                case .rateLimited, .concurrentRequests:
                    throw SidecarError.unavailable("the model is busy; try again")
                case .assetsUnavailable:
                    throw SidecarError.unavailable("the model's files are not ready; macOS may still be downloading them")
                default:
                    throw SidecarError.refused(error.localizedDescription)
                }
            }
        }
        #endif
        throw SidecarError.unavailable("the Apple Intelligence model needs macOS 26")
    }

    // MARK: Helpers

    func cgImage(_ buffer: CVPixelBuffer) -> CGImage? {
        let image = CIImage(cvPixelBuffer: buffer)
        return context.createCGImage(image, from: image.extent, format: .RGBA8,
                                     colorSpace: CGColorSpace(name: CGColorSpace.sRGB))
    }

    /// The mask as an 8-bit picture, the subjects' box and the share of pixels
    /// they cover, from Vision's one-channel float mask.
    func maskStats(_ buffer: CVPixelBuffer) -> (CGImage?, [Int]?, Double) {
        CVPixelBufferLockBaseAddress(buffer, .readOnly)
        defer { CVPixelBufferUnlockBaseAddress(buffer, .readOnly) }
        let width = CVPixelBufferGetWidth(buffer), height = CVPixelBufferGetHeight(buffer)
        let stride = CVPixelBufferGetBytesPerRow(buffer)
        guard let base = CVPixelBufferGetBaseAddress(buffer),
              CVPixelBufferGetPixelFormatType(buffer) == kCVPixelFormatType_OneComponent32Float
        else { return (nil, nil, 0) }
        var bytes = [UInt8](repeating: 0, count: width * height)
        var minX = width, minY = height, maxX = -1, maxY = -1, count = 0
        for y in 0..<height {
            let row = base.advanced(by: y * stride).assumingMemoryBound(to: Float.self)
            for x in 0..<width {
                let v = row[x]
                bytes[y * width + x] = UInt8(max(0, min(1, v)) * 255)
                if v >= 0.5 {
                    count += 1
                    minX = min(minX, x); maxX = max(maxX, x)
                    minY = min(minY, y); maxY = max(maxY, y)
                }
            }
        }
        let box = maxX >= 0 ? [minX, minY, maxX + 1, maxY + 1] : nil
        let provider = CGDataProvider(data: Data(bytes) as CFData)
        let mask = provider.flatMap {
            CGImage(width: width, height: height, bitsPerComponent: 8, bitsPerPixel: 8, bytesPerRow: width,
                    space: CGColorSpaceCreateDeviceGray(), bitmapInfo: CGBitmapInfo(rawValue: CGImageAlphaInfo.none.rawValue),
                    provider: $0, decode: nil, shouldInterpolate: false, intent: .defaultIntent)
        }
        return (mask, box, Double(count) / Double(max(1, width * height)))
    }
}

func round3<T: BinaryFloatingPoint>(_ v: T) -> NSDecimalNumber {
    rounded(v)
}

func degrees(_ radians: NSNumber) -> Double {
    (radians.doubleValue * 180 / .pi).rounded()
}
