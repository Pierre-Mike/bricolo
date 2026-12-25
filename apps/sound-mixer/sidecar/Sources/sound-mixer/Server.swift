import Foundation
import MixerCore
import Network

/// One connection: read one request, answer it, close.
final class Session: @unchecked Sendable {
    let connection: NWConnection
    let router: Router
    let queue = DispatchQueue(label: "sound-mixer.session")
    var buffer = Data()
    var done = false

    init(_ connection: NWConnection, _ router: Router) {
        self.connection = connection
        self.router = router
    }

    func start() {
        connection.start(queue: queue)
        // A client that never finishes its request is dropped.
        queue.asyncAfter(deadline: .now() + 30) { [self] in
            if !done { finish(.text(408, "request timed out")) }
        }
        receive()
    }

    func receive() {
        connection.receive(minimumIncompleteLength: 1, maximumLength: 1 << 16) { [self] data, _, complete, error in
            guard !done else { return }
            if let data { buffer.append(data) }
            switch parseRequest(buffer) {
            case .incomplete:
                if complete || error != nil { close() } else { receive() }
            case .reject(let response):
                finish(response)
            case .complete(let request):
                Task {
                    let response = await router.handle(request)
                    if request.method != "GET" { log("\(request.method) \(request.path) \(response.status)") }
                    queue.async { self.finish(response) }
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

/// Listens until the process ends, which it does when it cannot listen.
func serve(_ router: Router, port: UInt16) {
    do {
        let parameters = NWParameters.tcp
        parameters.allowLocalEndpointReuse = true
        parameters.requiredLocalEndpoint = .hostPort(host: "127.0.0.1", port: NWEndpoint.Port(rawValue: port)!)
        let listener = try NWListener(using: parameters)
        listener.newConnectionHandler = { Session($0, router).start() }
        // The handler keeps the listener alive.
        listener.stateUpdateHandler = { state in
            switch state {
            case .ready:
                log("listening on 127.0.0.1:\(port)")
            case .failed(let error):
                log("cannot listen on 127.0.0.1:\(port): \(error)")
                listener.cancel()
                exit(1)
            default:
                break
            }
        }
        listener.start(queue: DispatchQueue(label: "sound-mixer.listener"))
    } catch {
        log("cannot listen on 127.0.0.1:\(port): \(error)")
        exit(1)
    }
}
