import CoreGraphics
import Foundation

/// The options of one call, from the query string and a JSON body together.
/// JSON values are turned into the strings the query string would carry.
public struct Options {
    public var values: [String: String]

    public init(_ values: [String: String] = [:]) {
        self.values = values
    }

    public subscript(_ key: String) -> String? {
        values[key]
    }

    public func flag(_ key: String, default fallback: Bool = false) throws -> Bool {
        guard let v = values[key]?.lowercased() else { return fallback }
        switch v {
        case "", "1", "true", "yes", "on": return true
        case "0", "false", "no", "off": return false
        default: throw SidecarError.badRequest("\(key) must be 1 or 0, not \(v)")
        }
    }

    public func int(_ key: String, in range: ClosedRange<Int>) throws -> Int? {
        guard let v = values[key] else { return nil }
        guard let n = Int(v), range.contains(n) else {
            throw SidecarError.badRequest("\(key) must be a whole number from \(range.lowerBound) to \(range.upperBound)")
        }
        return n
    }

    public func double(_ key: String, in range: ClosedRange<Double>) throws -> Double? {
        guard let v = values[key] else { return nil }
        guard let n = Double(v), range.contains(n) else {
            throw SidecarError.badRequest("\(key) must be a number from \(range.lowerBound) to \(range.upperBound)")
        }
        return n
    }

    public func list(_ key: String) -> [String] {
        (values[key] ?? "").split(separator: ",").map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
    }

    /// Adds a JSON object's fields: strings as they are, booleans as 1 or 0,
    /// numbers as written, arrays of strings joined with commas.
    mutating func merge(json: [String: Any]) throws {
        for (key, value) in json {
            switch value {
            case let s as String: values[key] = s
            case let n as NSNumber:
                values[key] = CFGetTypeID(n) == CFBooleanGetTypeID() ? (n.boolValue ? "1" : "0") : n.stringValue
            case let a as [String]: values[key] = a.joined(separator: ",")
            case is NSNull: values.removeValue(forKey: key)
            default: throw SidecarError.badRequest("\(key) must be a string, number, boolean or list of strings")
            }
        }
    }
}

/// What the image endpoints take: a path in a JSON body or as plain text, or
/// the picture itself as the body.
public struct ImageJob {
    public enum Source: Equatable {
        case path(String)
        case upload(Data)
    }

    public var source: Source
    public var options: Options

    /// Answers the pictures as data URLs. Always on for an upload, which has
    /// no folder to write into.
    public var inline: Bool {
        if case .upload = source { return true }
        return (try? options.flag("inline")) ?? false
    }

    public static func parse(_ request: Request) throws -> ImageJob {
        var options = Options(request.query)
        if request.isUpload {
            guard !request.body.isEmpty else { throw SidecarError.badRequest("empty image") }
            options.values.removeValue(forKey: "out")
            options.values.removeValue(forKey: "path")
            return ImageJob(source: .upload(request.body), options: options)
        }
        let path: String
        if request.contentType == "application/json" {
            try options.merge(json: try jsonObject(request.body))
            guard let p = options["path"] else { throw SidecarError.badRequest("send {\"path\": \"/abs/image.png\"}") }
            path = p
        } else {
            path = String(decoding: request.body, as: UTF8.self).trimmingCharacters(in: .whitespacesAndNewlines)
        }
        guard !path.isEmpty else {
            throw SidecarError.badRequest("send an absolute image path, or the image itself as image/*")
        }
        guard path.hasPrefix("/") else { throw SidecarError.badRequest("the path must be absolute: \(path)") }
        if let out = options["out"], !out.hasPrefix("/") {
            throw SidecarError.badRequest("out must be an absolute folder: \(out)")
        }
        return ImageJob(source: .path(path), options: options)
    }

    func bytes() throws -> Data {
        switch source {
        case .upload(let data): return data
        case .path(let path):
            guard FileManager.default.isReadableFile(atPath: path) else {
                throw SidecarError.badRequest("no such file: \(path)")
            }
            return try Data(contentsOf: URL(fileURLWithPath: path))
        }
    }

    /// Where a file named `<stem>.<suffix>.png` goes: `out`, else next to the
    /// picture. Nil for an upload.
    func outputPath(_ suffix: String) throws -> String? {
        guard case .path(let path) = source else { return nil }
        let url = URL(fileURLWithPath: path)
        let folder = options["out"].map { URL(fileURLWithPath: $0, isDirectory: true) }
            ?? url.deletingLastPathComponent()
        try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        let stem = url.deletingPathExtension().lastPathComponent
        return folder.appendingPathComponent("\(stem).\(suffix).png").path
    }
}

func jsonObject(_ body: Data) throws -> [String: Any] {
    guard let obj = try? JSONSerialization.jsonObject(with: body), let dict = obj as? [String: Any] else {
        throw SidecarError.badRequest("the body is not a JSON object")
    }
    return dict
}

/// The text endpoints take JSON, or the text itself as the body with the
/// options in the query string.
func textCall(_ request: Request, field: String) throws -> (String, Options) {
    var options = Options(request.query)
    var text: String
    if request.contentType == "application/json" {
        try options.merge(json: try jsonObject(request.body))
        text = options[field] ?? ""
    } else {
        text = String(decoding: request.body, as: UTF8.self)
    }
    text = text.trimmingCharacters(in: .whitespacesAndNewlines)
    guard !text.isEmpty else { throw SidecarError.badRequest("send the \(field), as the body or as {\"\(field)\": ...}") }
    return (text, options)
}

public final class Router: @unchecked Sendable {
    public let engine: Engine
    public let port: Int
    let page: Data

    public init(engine: Engine, port: Int, page: Data = Data("<!doctype html><title>apple</title>".utf8)) {
        self.engine = engine
        self.port = port
        self.page = page
    }

    public func handle(_ request: Request) async -> Response {
        guard isLoopbackHost(request.headers["host"]) else { return .text(403, "loopback only") }
        switch (request.method, request.path) {
        case ("GET", "/"), ("GET", "/index.html"):
            return Response(status: 200, contentType: "text/html; charset=utf-8", body: page)
        case ("GET", "/health"):
            var health = engine.health()
            health["ready"] = true
            return .json(200, health)
        case ("POST", _):
            guard isSameOrigin(request.headers["origin"], port: port) else {
                return .text(403, "cross-site request refused: \(request.headers["origin"] ?? "")")
            }
            return await post(request)
        case ("GET", _), ("HEAD", _):
            return .text(404, "not found")
        default:
            return .text(405, "GET or POST")
        }
    }

    func post(_ request: Request) async -> Response {
        do {
            let started = Date()
            var result: [String: Any]
            switch request.path {
            case "/ocr", "/subject", "/classify", "/barcodes", "/faces":
                result = try image(request)
            case "/text":
                let (text, _) = try textCall(request, field: "text")
                result = try engine.analyze(text)
            case "/generate":
                result = try await generate(request)
            default:
                return .text(404, "not found")
            }
            result["seconds"] = rounded(Date().timeIntervalSince(started))
            return .json(200, result)
        } catch SidecarError.badRequest(let message) {
            return .text(400, message)
        } catch SidecarError.refused(let message) {
            return .text(422, message)
        } catch SidecarError.unavailable(let message) {
            return .text(503, message)
        } catch {
            return .text(500, "\(type(of: error)): \(error.localizedDescription)")
        }
    }

    func generate(_ request: Request) async throws -> [String: Any] {
        let (prompt, options) = try textCall(request, field: "prompt")
        let call = GenerateRequest(
            prompt: prompt,
            instructions: options["instructions"].flatMap { $0.isEmpty ? nil : $0 },
            temperature: try options.double("temperature", in: 0...2),
            maxTokens: try options.int("max_tokens", in: 1...4096)
        )
        return try await engine.generate(call)
    }

    func image(_ request: Request) throws -> [String: Any] {
        let job = try ImageJob.parse(request)
        guard let picture = decodeImage(try job.bytes()) else {
            throw SidecarError.badRequest("not an image this server can read")
        }
        var result: [String: Any]
        switch request.path {
        case "/ocr":
            let options = OCROptions(
                languages: job.options.list("languages"),
                fast: try job.options.flag("fast"),
                correct: try job.options.flag("correct", default: true)
            )
            result = try engine.ocr(picture, options)
        case "/subject":
            result = try subject(picture, job)
        case "/classify":
            result = try engine.classify(
                picture,
                top: try job.options.int("top", in: 1...100) ?? 5,
                minimum: try job.options.double("min", in: 0...1) ?? 0.1
            )
        case "/barcodes":
            result = try engine.barcodes(picture)
        default:
            result = try engine.faces(picture)
        }
        result["width"] = picture.width
        result["height"] = picture.height
        if case .path(let path) = job.source { result["image"] = path }
        return result
    }

    /// Lifts the subjects out and writes `<stem>.subject.png` (and with
    /// `mask`, `<stem>.mask.png`), or answers them inline.
    func subject(_ picture: CGImage, _ job: ImageJob) throws -> [String: Any] {
        let found = try engine.subject(picture, crop: try job.options.flag("crop"))
        let wantMask = try job.options.flag("mask")
        var result: [String: Any] = [
            "instances": found.instances,
            "box": found.box.map { $0 as Any } ?? NSNull(),
            "area": rounded(found.area, 4),
        ]
        guard found.instances > 0, let cutout = found.cutout else {
            result["subject"] = NSNull()
            return result
        }
        if let path = try job.outputPath("subject") {
            try write(cutout, to: path)
            result["subject"] = path
            if wantMask, let mask = found.mask, let maskPath = try job.outputPath("mask") {
                try write(mask, to: maskPath)
                result["mask"] = maskPath
            }
        }
        if job.inline {
            result["subject_image"] = dataURL(cutout) ?? NSNull()
            if wantMask, let mask = found.mask { result["mask_image"] = dataURL(mask) ?? NSNull() }
        }
        return result
    }

    func write(_ image: CGImage, to path: String) throws {
        guard let data = pngData(image) else { throw SidecarError.refused("could not encode the PNG") }
        try data.write(to: URL(fileURLWithPath: path), options: .atomic)
    }
}
