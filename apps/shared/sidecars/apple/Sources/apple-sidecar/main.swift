// apple sidecar: Apple's on-device models on 127.0.0.1:8807. Nothing to
// download: Vision and NaturalLanguage ship with macOS, and the language model
// is Apple Intelligence's.
//
//   GET  /          -> page: drop a picture or type a prompt
//   GET  /health    -> JSON {ready, llm, ocr_languages}
//   POST /ocr       -> the text in a picture, line by line with boxes
//                      languages=fr-FR,en-US  fast=1  correct=0
//   POST /subject   -> lifts the foreground subjects out, as Photos does:
//                      writes <stem>.subject.png (transparent elsewhere)
//                      crop=1 (crop to the subjects)  mask=1 (<stem>.mask.png)
//   POST /classify  -> labels for the picture; top=5  min=0.1
//   POST /barcodes  -> QR codes and barcodes, with their payloads
//   POST /faces     -> face boxes, with roll and yaw
//   POST /text      -> language, names of people, places and organizations,
//                      sentiment (-1 to 1). Body: the text, or {"text": ...}
//   POST /generate  -> the Apple Intelligence model's answer. Body: the
//                      prompt, or {"prompt", "instructions", "temperature",
//                      "max_tokens"}
//
// The image endpoints take {"path": "/abs/image.png", ...options} as JSON, the
// path as plain text with the options in the query string, or the picture
// itself (Content-Type image/*), which answers the pictures inline as data
// URLs instead of writing files. Files go next to the picture, or into `out`.
// Every box is [x1, y1, x2, y2] in pixels from the top-left corner.
//
// Binds 127.0.0.1 only and refuses a Host header that is not loopback, so a web
// page cannot reach it through DNS rebinding. A POST with an Origin other than
// this server's is refused too: a browser adds Origin to every cross-site POST.
import AppleEngine
import AppleSidecarCore
import Foundation
import Network

func log(_ message: String) {
    FileHandle.standardError.write(Data("apple: \(message)\n".utf8))
}

let env = ProcessInfo.processInfo.environment
let port = Int(env["SIDECAR_PORT"] ?? env["APPLE_PORT"] ?? "") ?? 8807
let page = Bundle.module.url(forResource: "page", withExtension: "html").flatMap { try? Data(contentsOf: $0) }
    ?? Data("<!doctype html><title>apple</title><p>page.html is missing".utf8)
let engine = AppleEngine()
let router = Router(engine: engine, port: port, page: page)

/// One connection: read one request, answer it, close.
final class Session: @unchecked Sendable {
    let connection: NWConnection
    let queue = DispatchQueue(label: "apple.session")
    var buffer = Data()
    var done = false

    init(_ connection: NWConnection) {
        self.connection = connection
    }

    func start() {
        connection.start(queue: queue)
        // A client that never finishes its request is dropped.
        queue.asyncAfter(deadline: .now() + 60) { [self] in
            if !done { finish(.text(408, "request timed out")) }
        }
        receive()
    }

    func receive() {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 20) { [self] data, _, complete, error in
            if let data { buffer.append(data) }
            switch parseRequest(buffer) {
            case .incomplete:
                if complete || error != nil { close() } else { receive() }
            case .reject(let response):
                finish(response)
            case .complete(let request):
                Task {
                    let started = Date()
                    let response = await router.handle(request)
                    let ms = Int(Date().timeIntervalSince(started) * 1000)
                    if request.path != "/health" {
                        log("\(request.method) \(request.path) \(response.status) \(ms)ms")
                    }
                    self.queue.async { self.finish(response) }
                }
            }
        }
    }

    func finish(_ response: Response) {
        guard !done else { return }
        done = true
        connection.send(content: response.serialized(), completion: .contentProcessed { [self] _ in close() })
    }

    func close() {
        done = true
        connection.cancel()
    }
}

do {
    let parameters = NWParameters.tcp
    parameters.allowLocalEndpointReuse = true
    parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: UInt16(port))!)
    let listener = try NWListener(using: parameters)
    listener.newConnectionHandler = { Session($0).start() }
    listener.stateUpdateHandler = { state in
        switch state {
        case .ready:
            log("listening on 127.0.0.1:\(port); language model: \(engine.llmStatus())")
        case .failed(let error):
            log("cannot listen on 127.0.0.1:\(port): \(error)")
            exit(1)
        default:
            break
        }
    }
    listener.start(queue: DispatchQueue(label: "apple.listener"))
} catch {
    log("cannot listen on 127.0.0.1:\(port): \(error)")
    exit(1)
}
dispatchMain()
