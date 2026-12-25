import MixerCore
import Foundation
import Testing

@Suite struct HTTPTests {
    func parse(_ raw: String, limits: Limits = Limits()) -> ParseResult {
        parseRequest(Data(raw.utf8), limits: limits)
    }

    @Test func readsAWholeRequest() throws {
        guard case .complete(let r) = parse("POST /apps?format=lines&x=a%2Cb HTTP/1.1\r\nHost: 127.0.0.1:8808\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: 4\r\n\r\n/a/b") else {
            Issue.record("not complete"); return
        }
        #expect(r.method == "POST")
        #expect(r.path == "/apps")
        #expect(r.query == ["format": "lines", "x": "a,b"])
        #expect(r.headers["host"] == "127.0.0.1:8808")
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
        #expect(status(parse("POST / HTTP/1.1\r\nContent-Length: 20000\r\n\r\n")) == 413)
    }

    @Test func decodesQueryStrings() {
        let (path, query) = splitTarget("/apps?instructions=be+brief%21&empty&=x&a=1&a=2")
        #expect(path == "/apps")
        #expect(query == ["instructions": "be brief!", "empty": "", "a": "2"])
    }

    @Test func knowsLoopbackHosts() {
        for host in ["127.0.0.1:8808", "localhost", "LOCALHOST:1", "[::1]:8808", "[::1]"] {
            #expect(isLoopbackHost(host), "\(host)")
        }
        for host in [nil, "", "evil.com", "127.0.0.1.evil.com:8808", "[::2]:8808", "192.168.1.2:8808"] {
            #expect(!isLoopbackHost(host), "\(host ?? "nil")")
        }
    }

    @Test func serializesResponses() {
        let wire = String(decoding: Response.text(404, "not found").serialized(), as: UTF8.self)
        #expect(wire.hasPrefix("HTTP/1.1 404 Not Found\r\n"))
        #expect(wire.contains("Content-Length: 10\r\n"))
        #expect(wire.contains("Connection: close\r\n"))
        #expect(wire.hasSuffix("\r\n\r\nnot found\n"))
    }

}
