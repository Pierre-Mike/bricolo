import AppleSidecarCore
import Foundation
import Testing

@Suite struct HTTPTests {
    func parse(_ raw: String, limits: Limits = Limits()) -> ParseResult {
        parseRequest(Data(raw.utf8), limits: limits)
    }

    @Test func readsAWholeRequest() throws {
        guard case .complete(let r) = parse("POST /ocr?fast=1&languages=fr-FR%2Cen-US HTTP/1.1\r\nHost: 127.0.0.1:8807\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 4\r\n\r\n/a/b") else {
            Issue.record("not complete"); return
        }
        #expect(r.method == "POST")
        #expect(r.path == "/ocr")
        #expect(r.query == ["fast": "1", "languages": "fr-FR,en-US"])
        #expect(r.headers["host"] == "127.0.0.1:8807")
        #expect(r.contentType == "text/plain")
        #expect(String(decoding: r.body, as: UTF8.self) == "/a/b")
    }

    @Test func waitsForTheRest() {
        guard case .incomplete = parse("GET / HTTP/1.1\r\nHost: x") else { Issue.record("headers"); return }
        guard case .incomplete = parse("POST / HTTP/1.1\r\nContent-Length: 10\r\n\r\nabc") else { Issue.record("body"); return }
    }

    @Test func refusesWhatItCannotRead() {
        func status(_ r: ParseResult) -> Int? {
            if case .reject(let response) = r { return response.status }
            return nil
        }
        #expect(status(parse("nonsense\r\n\r\n")) == 400)
        #expect(status(parse("POST / HTTP/1.1\r\nTransfer-Encoding: chunked\r\n\r\n")) == 400)
        #expect(status(parse("POST / HTTP/1.1\r\nContent-Length: -1\r\n\r\n")) == 400)
        #expect(status(parse("GET / HTTP/1.1\r\nX: " + String(repeating: "a", count: 20000))) == 431)
    }

    @Test func limitsBodiesByKind() {
        let limits = Limits(header: 1024, body: 10, upload: 100)
        func status(_ type: String, _ length: Int) -> Int? {
            if case .reject(let r) = parse("POST / HTTP/1.1\r\nContent-Type: \(type)\r\nContent-Length: \(length)\r\n\r\n", limits: limits) {
                return r.status
            }
            return nil
        }
        #expect(status("application/json", 11) == 413)
        #expect(status("application/json", 10) == nil)
        #expect(status("image/jpeg", 50) == nil)
        #expect(status("image/jpeg", 101) == 413)
    }

    @Test func decodesQueryStrings() {
        let (path, query) = splitTarget("/generate?instructions=be+brief%21&empty&=x&a=1&a=2")
        #expect(path == "/generate")
        #expect(query == ["instructions": "be brief!", "empty": "", "a": "2"])
    }

    @Test func knowsLoopbackHosts() {
        for host in ["127.0.0.1:8807", "localhost", "LOCALHOST:1", "[::1]:8807", "[::1]"] {
            #expect(isLoopbackHost(host), "\(host)")
        }
        for host in [nil, "", "evil.com", "127.0.0.1.evil.com:8807", "[::2]:8807", "192.168.1.2:8807"] {
            #expect(!isLoopbackHost(host), "\(host ?? "nil")")
        }
    }

    @Test func knowsItsOwnOrigin() {
        #expect(isSameOrigin(nil, port: 8807))
        #expect(isSameOrigin("http://127.0.0.1:8807", port: 8807))
        #expect(isSameOrigin("http://localhost:8807", port: 8807))
        #expect(!isSameOrigin("http://127.0.0.1:9999", port: 8807))
        #expect(!isSameOrigin("https://evil.com", port: 8807))
        #expect(!isSameOrigin("null", port: 8807))
    }

    @Test func serializesResponses() {
        let wire = String(decoding: Response.text(404, "not found").serialized(), as: UTF8.self)
        #expect(wire.hasPrefix("HTTP/1.1 404 Not Found\r\n"))
        #expect(wire.contains("Content-Length: 10\r\n"))
        #expect(wire.contains("Connection: close\r\n"))
        #expect(wire.hasSuffix("\r\n\r\nnot found\n"))
    }

    @Test func writesShortNumbers() {
        let body = String(decoding: Response.json(200, ["a": rounded(0.81299999999999994), "b": rounded(0.25, 4), "c": rounded(Double.nan)]).body, as: UTF8.self)
        #expect(body == #"{"a":0.813,"b":0.25,"c":0}"#)
    }

    @Test func turnsVisionBoxesIntoPixels() {
        // Vision: normalized, origin bottom-left. Ours: pixels, origin top-left.
        #expect(pixelBox(CGRect(x: 0.1, y: 0.5, width: 0.2, height: 0.25), width: 1000, height: 400) == [100, 100, 300, 200])
        #expect(pixelBox(CGRect(x: -0.1, y: -0.1, width: 2, height: 2), width: 10, height: 10) == [0, 0, 10, 10])
    }
}
