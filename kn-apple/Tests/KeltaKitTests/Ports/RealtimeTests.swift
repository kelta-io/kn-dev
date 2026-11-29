// The realtime socket (kn-dev spec p8/02 R48): the token only in the header, the backoff, the
// frames each way unchanged, and the reconnect, re-authentication and background rules.
import Foundation
@testable import KeltaKit
import KeltaKitTesting
import Synchronization
import Testing

/// A scripted socket: the test pushes frames in and ends it with a close code.
final class FakeConnection: RealtimeConnection {
    let sent = Mutex<[String]>([])
    let closed = Mutex(false)
    private struct Queue {
        var frames: [Result<String, RealtimeClosed>] = []
        var waiter: CheckedContinuation<Result<String, RealtimeClosed>, Never>?
    }
    private let queue = Mutex(Queue())

    private func put(_ item: Result<String, RealtimeClosed>) {
        let waiter = queue.withLock { queue -> CheckedContinuation<Result<String, RealtimeClosed>, Never>? in
            if let waiter = queue.waiter {
                queue.waiter = nil
                return waiter
            }
            queue.frames.append(item)
            return nil
        }
        waiter?.resume(returning: item)
    }

    func push(_ frame: JSONValue) { put(.success(frame.text)) }
    func end(_ code: Int?) { put(.failure(RealtimeClosed(code: code))) }

    func send(_ text: String) async throws { sent.withLock { $0.append(text) } }

    func receive() async throws -> String {
        let next = await withCheckedContinuation { continuation in
            let ready = queue.withLock { queue -> Result<String, RealtimeClosed>? in
                if queue.frames.isEmpty {
                    queue.waiter = continuation
                    return nil
                }
                return queue.frames.removeFirst()
            }
            if let ready { continuation.resume(returning: ready) }
        }
        return try next.get()
    }

    func close() {
        closed.withLock { $0 = true }
        end(1000)
    }
}

final class FakeTransport: RealtimeTransport {
    let requests = Mutex<[URLRequest]>([])
    let sockets = Mutex<[FakeConnection]>([])

    func connect(_ request: URLRequest) async throws -> any RealtimeConnection {
        let socket = FakeConnection()
        requests.withLock { $0.append(request) }
        sockets.withLock { $0.append(socket) }
        return socket
    }

    func socket(_ index: Int) -> FakeConnection? { sockets.withLock { $0.indices.contains(index) ? $0[index] : nil } }
}

@MainActor @Suite struct RealtimeTests {
    static let workspace = try! WorkspaceURL.parse("https://kn.example.test/acme")

    @MainActor final class Heard {
        var frames: [JSONValue] = []
        var waits: [Duration] = []
    }

    static func until(_ done: () -> Bool) async -> Bool {
        let end = ContinuousClock.now + .seconds(60)
        while ContinuousClock.now < end {
            if done() { return true }
            try? await Task.sleep(for: .milliseconds(5))
        }
        return done()
    }

    static func make(_ auth: StubAuth, _ transport: FakeTransport, _ heard: Heard) -> RealtimeSocket {
        return RealtimeSocket(
            workspace: workspace, auth: auth, transport: transport, random: { 0.5 },
            sleep: { duration in
                await MainActor.run { heard.waits.append(duration) }
            },
            deliver: { heard.frames.append($0) }
        )
    }

    @Test func bearerInTheHeaderNeverInTheURLOrSubprotocol() {
        let url = RealtimeSocket.url(Self.workspace)
        #expect(url.absoluteString == "wss://kn.example.test/acme/ws/realtime")
        let request = RealtimeSocket.request(url, token: "tok-123")
        #expect(request.value(forHTTPHeaderField: "Authorization") == "Bearer tok-123")
        #expect(request.value(forHTTPHeaderField: "Sec-WebSocket-Protocol") == "kn.realtime.v1")
        #expect(request.url?.query() == nil)
        #expect(!(request.url?.absoluteString.contains("tok-123") ?? true))
    }

    @Test func reconnectBacksOffTo30s() {
        #expect(RealtimeSocket.backoff(0, random: 0.999) < .seconds(1))
        #expect(RealtimeSocket.backoff(1, random: 0.999) < .seconds(2))
        #expect(RealtimeSocket.backoff(4, random: 0.999) < .seconds(16))
        #expect(RealtimeSocket.backoff(5, random: 0.999) == .milliseconds(29_970))
        #expect(RealtimeSocket.backoff(40, random: 0.999) == .milliseconds(29_970))
        #expect(RealtimeSocket.backoff(3, random: 0) == .zero)
    }

    @Test func framesPassUnchangedAndAReconnectResubscribes() async throws {
        let transport = FakeTransport()
        let heard = Heard()
        let socket = Self.make(StubAuth(), transport, heard)
        socket.send(["type": "view.subscribe", "subscriptionId": "s-1", "view": "acme.page"])
        socket.send(["type": "subscribe", "collection": "deals"])
        socket.resume()
        #expect(await Self.until { transport.socket(0)?.sent.withLock { $0.count } == 2 })
        let first = try #require(transport.socket(0))
        #expect(first.sent.withLock { $0 }.contains(#"{"subscriptionId":"s-1","type":"view.subscribe","view":"acme.page"}"#))

        let ack: JSONValue = ["type": "view.subscribed", "subscriptionId": "s-1", "sequence": "1", "watchGeneration": "g"]
        first.push(ack)
        #expect(await Self.until { heard.frames.contains(ack) })

        first.end(1011)
        #expect(await Self.until { transport.socket(1) != nil })
        #expect(heard.frames.contains(["type": "disconnected"]))
        #expect(heard.waits.count == 1 && heard.waits[0] <= .seconds(1))
        let second = try #require(transport.socket(1))
        #expect(await Self.until { second.sent.withLock { $0 } == [#"{"collection":"deals","type":"subscribe"}"#] })
        #expect(await Self.until { heard.frames.last == ["type": "resync"] })
        socket.suspend()
    }

    @Test func aRejectedTokenReauthenticates() async throws {
        let transport = FakeTransport()
        let heard = Heard()
        let auth = StubAuth(tokens: ["tok-1", "tok-2"])
        let socket = Self.make(auth, transport, heard)
        socket.resume()
        #expect(await Self.until { transport.socket(0) != nil })
        transport.socket(0)?.end(4001)
        #expect(await Self.until { transport.socket(1) != nil })
        let tokens = transport.requests.withLock { $0.map { $0.value(forHTTPHeaderField: "Authorization") } }
        #expect(tokens == ["Bearer tok-1", "Bearer tok-2"])
        #expect(await auth.rejections == ["tok-1"])
        #expect(heard.waits.isEmpty)
        socket.suspend()
    }

    @Test func backgroundClosesAndForegroundRefetches() async throws {
        let transport = FakeTransport()
        let heard = Heard()
        let socket = Self.make(StubAuth(), transport, heard)
        socket.resume()
        #expect(await Self.until { socket.isOpen })
        socket.suspend()
        #expect(transport.socket(0)?.closed.withLock { $0 } == true)
        // The core hears `disconnected` and re-admits its views: their watch acks refetch.
        #expect(heard.frames == [["type": "disconnected"]])
        socket.resume()
        #expect(await Self.until { socket.isOpen && socket.opened == 2 })
        socket.suspend()
    }

    @Test func signedOutStopsReconnecting() async {
        let transport = FakeTransport()
        let heard = Heard()
        let socket = Self.make(StubAuth(tokens: []), transport, heard)
        socket.resume()
        #expect(await Self.until { heard.frames == [["type": "credentialsLost"]] })
        #expect(transport.requests.withLock { $0.isEmpty })
    }
}
