import Foundation

/// One HTTP/1.1 request, read whole. The server answers one request per
/// connection and closes it, which is all its callers (curl, the node's `http`
/// capability, the page) need.
public struct Request: Sendable {
    public var method: String
    public var path: String
    public var query: [String: String]
    /// Header names in lower case.
    public var headers: [String: String]
    public var body: Data

    public init(method: String, path: String, query: [String: String] = [:],
                headers: [String: String] = [:], body: Data = Data()) {
        self.method = method
        self.path = path
        self.query = query
        self.headers = headers
        self.body = body
    }

    /// The media type without parameters, in lower case: "image/png".
    public var contentType: String {
        (headers["content-type"] ?? "").split(separator: ";").first
            .map { $0.trimmingCharacters(in: .whitespaces).lowercased() } ?? ""
    }

    /// A body that is the picture itself rather than a path to one.
    public var isUpload: Bool {
        contentType.hasPrefix("image/") || contentType == "application/octet-stream"
    }
}

public struct Response: Sendable {
    public var status: Int
    public var contentType: String
    public var body: Data

    public init(status: Int, contentType: String, body: Data) {
        self.status = status
        self.contentType = contentType
        self.body = body
    }

    public static func text(_ status: Int, _ message: String) -> Response {
        Response(status: status, contentType: "text/plain; charset=utf-8", body: Data((message + "\n").utf8))
    }

    public static func json(_ status: Int, _ object: [String: Any]) -> Response {
        let data = (try? JSONSerialization.data(withJSONObject: object, options: [.sortedKeys, .withoutEscapingSlashes]))
            ?? Data("{}".utf8)
        return Response(status: status, contentType: "application/json", body: data)
    }

    /// The bytes on the wire, with `Connection: close`.
    public func serialized() -> Data {
        var head = "HTTP/1.1 \(status) \(Response.reason(status))\r\n"
        head += "Content-Type: \(contentType)\r\n"
        head += "Content-Length: \(body.count)\r\n"
        head += "Cache-Control: no-store\r\n"
        head += "Connection: close\r\n\r\n"
        var out = Data(head.utf8)
        out.append(body)
        return out
    }

    static func reason(_ status: Int) -> String {
        switch status {
        case 200: return "OK"
        case 400: return "Bad Request"
        case 403: return "Forbidden"
        case 404: return "Not Found"
        case 405: return "Method Not Allowed"
        case 408: return "Request Timeout"
        case 413: return "Payload Too Large"
        case 422: return "Unprocessable Content"
        case 431: return "Request Header Fields Too Large"
        case 500: return "Internal Server Error"
        case 503: return "Service Unavailable"
        default: return "Status"
        }
    }
}

public enum ParseResult {
    /// Keep reading.
    case incomplete
    case complete(Request)
    /// Answer this and close.
    case reject(Response)
}

public struct Limits {
    public var header: Int
    /// A JSON or plain-text body: a path, a prompt, some text.
    public var body: Int
    /// A picture sent as the body.
    public var upload: Int

    public init(header: Int = 16 * 1024, body: Int = 256 * 1024, upload: Int = 40 * 1024 * 1024) {
        self.header = header
        self.body = body
        self.upload = upload
    }
}

/// Parses what has arrived so far on a connection.
public func parseRequest(_ buffer: Data, limits: Limits = Limits()) -> ParseResult {
    let separator = Data("\r\n\r\n".utf8)
    guard let end = buffer.range(of: separator) else {
        return buffer.count > limits.header ? .reject(.text(431, "headers too large")) : .incomplete
    }
    if end.lowerBound > limits.header {
        return .reject(.text(431, "headers too large"))
    }
    guard let head = String(data: buffer[buffer.startIndex..<end.lowerBound], encoding: .utf8) else {
        return .reject(.text(400, "headers are not UTF-8"))
    }
    var lines = head.components(separatedBy: "\r\n")
    let requestLine = lines.removeFirst().split(separator: " ", omittingEmptySubsequences: true)
    guard requestLine.count == 3, requestLine[2].hasPrefix("HTTP/1.") else {
        return .reject(.text(400, "bad request line"))
    }
    var headers: [String: String] = [:]
    for line in lines where !line.isEmpty {
        guard let colon = line.firstIndex(of: ":") else {
            return .reject(.text(400, "bad header line"))
        }
        let name = line[..<colon].trimmingCharacters(in: .whitespaces).lowercased()
        headers[name] = line[line.index(after: colon)...].trimmingCharacters(in: .whitespaces)
    }
    if headers["transfer-encoding"] != nil {
        return .reject(.text(400, "chunked bodies are not supported: send Content-Length"))
    }
    let length: Int
    if let value = headers["content-length"] {
        guard let n = Int(value), n >= 0 else { return .reject(.text(400, "bad Content-Length")) }
        length = n
    } else {
        length = 0
    }
    let (path, query) = splitTarget(String(requestLine[1]))
    var request = Request(method: String(requestLine[0]).uppercased(), path: path, query: query, headers: headers)
    let limit = request.isUpload ? limits.upload : limits.body
    if length > limit {
        return .reject(.text(413, request.isUpload
            ? "image too large"
            : "body too large: send a path, or the image itself as image/*"))
    }
    let bodyStart = end.upperBound
    guard buffer.count - (bodyStart - buffer.startIndex) >= length else { return .incomplete }
    request.body = Data(buffer[bodyStart..<(bodyStart + length)])
    return .complete(request)
}

/// "/ocr?languages=fr-FR&fast=1" -> ("/ocr", ["languages": "fr-FR", "fast": "1"]).
/// A key given twice keeps the last value.
public func splitTarget(_ target: String) -> (String, [String: String]) {
    guard let mark = target.firstIndex(of: "?") else { return (target, [:]) }
    var query: [String: String] = [:]
    for pair in target[target.index(after: mark)...].split(separator: "&") {
        let parts = pair.split(separator: "=", maxSplits: 1, omittingEmptySubsequences: false)
        let key = decodeComponent(String(parts[0]))
        guard !key.isEmpty else { continue }
        query[key] = parts.count > 1 ? decodeComponent(String(parts[1])) : ""
    }
    return (String(target[..<mark]), query)
}

func decodeComponent(_ s: String) -> String {
    let spaced = s.replacingOccurrences(of: "+", with: " ")
    return spaced.removingPercentEncoding ?? spaced
}

/// Only loopback names may reach the server, so a web page cannot get at it
/// through DNS rebinding.
public func isLoopbackHost(_ host: String?) -> Bool {
    guard var host = host?.lowercased(), !host.isEmpty else { return false }
    if host.hasPrefix("[") {
        guard let close = host.firstIndex(of: "]") else { return false }
        host = String(host[host.index(after: host.startIndex)..<close])
    } else if let colon = host.lastIndex(of: ":") {
        host = String(host[..<colon])
    }
    return host == "127.0.0.1" || host == "localhost" || host == "::1"
}

/// A browser adds Origin to every cross-site POST. Scripts, curl and plugins
/// send none.
public func isSameOrigin(_ origin: String?, port: Int) -> Bool {
    guard let origin else { return true }
    return ["http://127.0.0.1:\(port)", "http://localhost:\(port)", "http://[::1]:\(port)"].contains(origin)
}
