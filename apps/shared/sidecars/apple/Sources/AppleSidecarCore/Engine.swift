import CoreGraphics
import Foundation

/// What the router asks of Apple's models. `AppleEngine` is the real one; the
/// tests pass a fake.
public protocol Engine: Sendable {
    /// Static facts for /health: whether the language model can run, and why not.
    func health() -> [String: Any]
    func ocr(_ image: CGImage, _ options: OCROptions) throws -> [String: Any]
    func subject(_ image: CGImage, crop: Bool) throws -> Subject
    func classify(_ image: CGImage, top: Int, minimum: Double) throws -> [String: Any]
    func barcodes(_ image: CGImage) throws -> [String: Any]
    func faces(_ image: CGImage) throws -> [String: Any]
    func analyze(_ text: String) throws -> [String: Any]
    func generate(_ request: GenerateRequest) async throws -> [String: Any]
}

public struct OCROptions: Equatable {
    /// BCP 47 codes in order of preference, as in "fr-FR". Empty lets Vision pick.
    public var languages: [String]
    /// Vision's fast recognizer instead of the accurate one.
    public var fast: Bool
    /// Vision's language correction.
    public var correct: Bool

    public init(languages: [String] = [], fast: Bool = false, correct: Bool = true) {
        self.languages = languages
        self.fast = fast
        self.correct = correct
    }
}

/// The foreground subjects Vision lifted out of a picture.
public struct Subject {
    public var instances: Int
    /// x1, y1, x2, y2 in pixels, top-left origin; nil when there is no subject.
    public var box: [Int]?
    /// The share of the picture the subjects cover, 0 to 1.
    public var area: Double
    /// The picture with everything but the subjects transparent.
    public var cutout: CGImage?
    /// White where the subjects are, black elsewhere.
    public var mask: CGImage?

    public init(instances: Int, box: [Int]?, area: Double, cutout: CGImage?, mask: CGImage?) {
        self.instances = instances
        self.box = box
        self.area = area
        self.cutout = cutout
        self.mask = mask
    }
}

public struct GenerateRequest: Equatable {
    public var prompt: String
    public var instructions: String?
    public var temperature: Double?
    public var maxTokens: Int?

    public init(prompt: String, instructions: String? = nil, temperature: Double? = nil, maxTokens: Int? = nil) {
        self.prompt = prompt
        self.instructions = instructions
        self.temperature = temperature
        self.maxTokens = maxTokens
    }
}

public enum SidecarError: Error, Equatable {
    /// 400: the call is wrong.
    case badRequest(String)
    /// 422: the model refused or could not answer this input.
    case refused(String)
    /// 503: the model cannot run on this Mac right now.
    case unavailable(String)
}
