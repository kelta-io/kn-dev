// The realtime socket (kn-dev spec p8/02 R48; kn-protocol `asyncapi/realtime.v1.yaml`): one per
// signed-in workspace, `wss://<api origin>/{slug}/ws/realtime` with the subprotocol
// `kn.realtime.v1` and the token in `Authorization: Bearer` only (never in the URL or a
// subprotocol entry, which only browsers need). The core is its only user, so frames pass to and
// from the core unchanged; the core runs view watches and refetches. The host keeps what only a
// socket knows: reconnects (1 s to 30 s with full jitter, 1012 at once, 4001 after a fresh
// token), the collections held across a reconnect, and the host events `disconnected` and
// `credentialsLost`, after which the core re-admits its views.
import Foundation

/// One open socket: text frames each way, and the close code once it ends.
public protocol RealtimeConnection: Sendable {
    func send(_ text: String) async throws
    /// The next text frame; throws `RealtimeClosed` when the socket ends.
    func receive() async throws -> String
    func close()
}

public struct RealtimeClosed: Error, Equatable {
    /// The server's close code, when it sent one.
    public var code: Int?

    public init(code: Int?) {
        self.code = code
    }
}

/// Opens sockets; a test supplies its own.
public protocol RealtimeTransport: Sendable {
    func connect(_ request: URLRequest) async throws -> any RealtimeConnection
}

@MainActor
public final class RealtimeSocket {
    public static let subprotocol = "kn.realtime.v1"
    static let backoffBase = 1_000
    static let backoffMax = 30_000
    static let restartJitter = 5_000

    private let url: URL
    private let auth: any AuthPort
    private let transport: any RealtimeTransport
    private let deliver: @MainActor (JSONValue) -> Void
    private let random: @Sendable () -> Double
    private let sleep: @Sendable (Duration) async throws -> Void

    private var loop: Task<Void, Never>?
    private var connection: (any RealtimeConnection)?
    private var waiting: [String] = []
    /// The collections the core holds (`subscribe` frames by collection), sent again on a reconnect.
    private var held: [String: String] = [:]
    private var connections = 0
    private var sending: Task<Void, Never>?

    /// - Parameter deliver: hands a received frame (or a host event) to the core.
    public init(
        workspace: WorkspaceURL,
        auth: any AuthPort,
        transport: any RealtimeTransport = URLSessionRealtime(),
        random: @escaping @Sendable () -> Double = { Double.random(in: 0 ..< 1) },
        sleep: @escaping @Sendable (Duration) async throws -> Void = { try await Task.sleep(for: $0) },
        deliver: @escaping @MainActor (JSONValue) -> Void
    ) {
        url = Self.url(workspace)
        self.auth = auth
        self.transport = transport
        self.random = random
        self.sleep = sleep
        self.deliver = deliver
    }

    /// The socket URL: the workspace origin as `ws`/`wss`, then `/{slug}/ws/realtime`. No query.
    static func url(_ workspace: WorkspaceURL) -> URL {
        var components = URLComponents()
        components.scheme = workspace.origin.scheme == "https" ? "wss" : "ws"
        components.host = workspace.origin.host
        components.port = workspace.origin.port
        components.path = "/\(workspace.slug)/ws/realtime"
        return components.url!
    }

    /// The upgrade request: the token in the header, the one subprotocol, nothing in the URL.
    static func request(_ url: URL, token: String) -> URLRequest {
        var request = URLRequest(url: url)
        request.setValue("Bearer \(token)", forHTTPHeaderField: "Authorization")
        request.setValue(subprotocol, forHTTPHeaderField: "Sec-WebSocket-Protocol")
        return request
    }

    /// The wait before reconnect `attempt` (0 for the first): full jitter under a ceiling that
    /// doubles from 1 s to 30 s.
    static func backoff(_ attempt: Int, random: Double) -> Duration {
        let ceiling = min(backoffMax, backoffBase << min(max(0, attempt), 16))
        return .milliseconds(Int(random * Double(ceiling)))
    }

    /// How many sockets were opened, for tests.
    public var opened: Int { connections }
    public var isOpen: Bool { connection != nil }

    /// Opens the socket (the app is in the foreground); reconnects until `suspend`.
    public func resume() {
        guard loop == nil else { return }
        loop = Task { [weak self] in await self?.run() }
    }

    /// Closes the socket (the app went to the background, or signed out). The core hears
    /// `disconnected`, so its views re-admit when the socket is back.
    public func suspend() {
        loop?.cancel()
        loop = nil
        if connection != nil {
            connection?.close()
            connection = nil
            deliver(["type": "disconnected"])
        }
    }

    /// A new access token: the socket reconnects with it.
    public func tokenChanged() {
        guard loop != nil else { return }
        suspend()
        resume()
    }

    /// A `realtime.send` frame of the core.
    public func send(_ frame: JSONValue) {
        if frame["type"]?.string == "subscribe", let collection = frame["collection"]?.string {
            held[collection] = frame.text
        } else if frame["type"]?.string == "unsubscribe", let collection = frame["collection"]?.string {
            held[collection] = nil
        }
        let text = frame.text
        guard let connection else {
            // Until the socket is open; a held collection is sent from `held` instead.
            if frame["type"]?.string != "subscribe", frame["type"]?.string != "unsubscribe" { waiting.append(text) }
            return
        }
        // One after another, in the core's order.
        let previous = sending
        sending = Task {
            await previous?.value
            try? await connection.send(text)
        }
    }

    private func run() async {
        var attempt = 0
        var restart = false
        while !Task.isCancelled {
            if attempt > 0 || restart {
                let wait = restart
                    ? .milliseconds(Int(random() * Double(Self.restartJitter)))
                    : Self.backoff(attempt - 1, random: random())
                restart = false
                do { try await sleep(wait) } catch { return }
            }
            let token: String
            do {
                token = try await auth.accessToken()
            } catch {
                // Signed out or the issuer is gone: nothing to reconnect with.
                deliver(["type": "credentialsLost"])
                loop = nil
                return
            }
            guard !Task.isCancelled else { return }
            let socket: any RealtimeConnection
            do {
                socket = try await transport.connect(Self.request(url, token: token))
            } catch {
                attempt += 1
                continue
            }
            guard !Task.isCancelled else {
                socket.close()
                return
            }
            connections += 1
            connection = socket
            attempt = 0
            await opened(socket)
            let code = await receive(socket)
            guard !Task.isCancelled else { return }
            connection = nil
            deliver(["type": "disconnected"])
            switch code {
            case 4001:
                // Re-authenticate: a fresh token, then at once.
                _ = try? await auth.rejected(token: token)
            case 1012:
                restart = true
            default:
                attempt = 1
            }
        }
    }

    /// Sends the held collections again, then what waited, then tells the core to re-read.
    private func opened(_ socket: any RealtimeConnection) async {
        let replay = Array(held.values).sorted() + waiting
        waiting.removeAll()
        for text in replay { try? await socket.send(text) }
        if connections > 1, !held.isEmpty { deliver(["type": "resync"]) }
    }

    private func receive(_ socket: any RealtimeConnection) async -> Int? {
        while !Task.isCancelled {
            do {
                let text = try await socket.receive()
                if let frame = try? JSONValue.parse(text), frame.object != nil { deliver(frame) }
            } catch let closed as RealtimeClosed {
                return closed.code
            } catch {
                return nil
            }
        }
        return nil
    }
}

/// The transport over `URLSessionWebSocketTask`: an ephemeral session, no cookies.
public struct URLSessionRealtime: RealtimeTransport {
    private let session: URLSession

    public init(configure: (URLSessionConfiguration) -> Void = { _ in }) {
        let configuration = URLSessionConfiguration.ephemeral
        configuration.httpCookieStorage = nil
        configuration.httpShouldSetCookies = false
        configure(configuration)
        session = URLSession(configuration: configuration)
    }

    public func connect(_ request: URLRequest) async throws -> any RealtimeConnection {
        let task = session.webSocketTask(with: request)
        task.resume()
        return Connection(task: task)
    }

    struct Connection: RealtimeConnection, @unchecked Sendable {
        // `URLSessionWebSocketTask` is thread-safe; it is not marked Sendable.
        let task: URLSessionWebSocketTask

        func send(_ text: String) async throws {
            try await task.send(.string(text))
        }

        func receive() async throws -> String {
            do {
                switch try await task.receive() {
                case .string(let text): return text
                case .data: throw RealtimeClosed(code: 1003)
                @unknown default: throw RealtimeClosed(code: nil)
                }
            } catch let closed as RealtimeClosed {
                throw closed
            } catch {
                let code = task.closeCode
                throw RealtimeClosed(code: code == .invalid ? nil : code.rawValue)
            }
        }

        func close() {
            task.cancel(with: .normalClosure, reason: nil)
        }
    }
}
