import AppleSidecarCore
import CoreGraphics
import CoreImage
import CoreText
import Foundation

/// A white picture with black text on it.
func textImage(_ text: String, width: Int = 900, height: Int = 220, size: CGFloat = 64) -> CGImage {
    let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setFillColor(CGColor(red: 1, green: 1, blue: 1, alpha: 1))
    ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
    let font = CTFontCreateWithName("Helvetica" as CFString, size, nil)
    let attrs: [NSAttributedString.Key: Any] = [
        NSAttributedString.Key(kCTFontAttributeName as String): font,
        NSAttributedString.Key(kCTForegroundColorAttributeName as String): CGColor(red: 0, green: 0, blue: 0, alpha: 1),
    ]
    let line = CTLineCreateWithAttributedString(NSAttributedString(string: text, attributes: attrs))
    ctx.textPosition = CGPoint(x: 40, y: CGFloat(height) / 2 - size / 3)
    CTLineDraw(line, ctx)
    return ctx.makeImage()!
}

/// A QR code holding `payload`, with a white margin.
func qrImage(_ payload: String) -> CGImage {
    let filter = CIFilter(name: "CIQRCodeGenerator")!
    filter.setValue(Data(payload.utf8), forKey: "inputMessage")
    let code = filter.outputImage!.transformed(by: CGAffineTransform(scaleX: 12, y: 12))
    let framed = code.transformed(by: CGAffineTransform(translationX: 60, y: 60))
        .composited(over: CIImage(color: .white).cropped(to: code.extent.insetBy(dx: -60, dy: -60).offsetBy(dx: 60, dy: 60)))
    return CIContext().createCGImage(framed, from: framed.extent)!
}

func solidImage(width: Int = 64, height: Int = 48) -> CGImage {
    let ctx = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                        space: CGColorSpace(name: CGColorSpace.sRGB)!,
                        bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
    ctx.setFillColor(CGColor(red: 0.2, green: 0.4, blue: 0.8, alpha: 1))
    ctx.fill(CGRect(x: 0, y: 0, width: width, height: height))
    return ctx.makeImage()!
}

/// A fresh folder under the system temp folder, removed by the caller.
func tempFolder() -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("apple-sidecar-\(UUID().uuidString)")
    try! FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

func writePNG(_ image: CGImage, _ url: URL) {
    try! pngData(image)!.write(to: url)
}

func json(_ response: Response) -> [String: Any] {
    (try? JSONSerialization.jsonObject(with: response.body)) as? [String: Any] ?? [:]
}

func text(_ response: Response) -> String {
    String(decoding: response.body, as: UTF8.self)
}

let local = ["host": "127.0.0.1:8807"]

func post(_ path: String, _ body: String, type: String = "text/plain", headers: [String: String] = [:]) -> Request {
    let (p, q) = splitTarget(path)
    return Request(method: "POST", path: p, query: q,
                   headers: local.merging(["content-type": type]) { $1 }.merging(headers) { $1 },
                   body: Data(body.utf8))
}

func upload(_ path: String, _ data: Data) -> Request {
    let (p, q) = splitTarget(path)
    return Request(method: "POST", path: p, query: q, headers: local.merging(["content-type": "image/png"]) { $1 },
                   body: data)
}

/// Records what the router asked and answers canned results.
final class FakeEngine: Engine, @unchecked Sendable {
    var calls: [String] = []
    var ocrOptions: OCROptions?
    var classifyArgs: (Int, Double)?
    var generated: GenerateRequest?
    var crop: Bool?
    var subjectResult = Subject(instances: 1, box: [1, 2, 30, 40], area: 0.25, cutout: solidImage(), mask: solidImage())
    var generateError: SidecarError?

    func health() -> [String: Any] { ["llm": "available"] }

    func ocr(_ image: CGImage, _ options: OCROptions) throws -> [String: Any] {
        calls.append("ocr"); ocrOptions = options
        return ["text": "hello", "lines": []]
    }

    func subject(_ image: CGImage, crop: Bool) throws -> Subject {
        calls.append("subject"); self.crop = crop
        return subjectResult
    }

    func classify(_ image: CGImage, top: Int, minimum: Double) throws -> [String: Any] {
        calls.append("classify"); classifyArgs = (top, minimum)
        return ["labels": []]
    }

    func barcodes(_ image: CGImage) throws -> [String: Any] { calls.append("barcodes"); return ["codes": []] }
    func faces(_ image: CGImage) throws -> [String: Any] { calls.append("faces"); return ["faces": []] }

    func analyze(_ text: String) throws -> [String: Any] {
        calls.append("analyze:\(text)")
        return ["language": "en"]
    }

    func generate(_ request: GenerateRequest) async throws -> [String: Any] {
        generated = request
        if let generateError { throw generateError }
        return ["text": "answer"]
    }
}
