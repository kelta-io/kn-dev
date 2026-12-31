// The apple host's side of the core's effects (kn-dev spec p8/02 R9, R12, R20; p2/46 R15, R43,
// R44): which effect reaches which port. The core has already applied the URL policy; the host
// repeats the checks it owns where the effect happens, as the web host does: an `http` path stays
// workspace-relative under `/api/` or `/modules/`, an `openExternal` URL is `http`, `https`,
// `mailto` or `tel`. Credentials are the HTTP port's (R20, R21): no effect carries one.
import Foundation
import KeltaCore
import Synchronization

/// What the core hands the main actor, in the order it made them: a patch, or a one-way effect.
public enum CoreDelivery: Sendable {
    case patch(JSONValue)
    case effect(JSONValue)
}

/// The core's deliveries in the order they came, from any thread. The runtime takes them on the main
/// actor: its delivery loop when `arrivals` says there are some, and a renderer's event at once.
final class DeliveryQueue: Sendable {
    /// One element, at least, after each `push`.
    let arrivals: AsyncStream<Void>
    private let signal: AsyncStream<Void>.Continuation
    private let waiting = Mutex<[CoreDelivery]>([])

    init() {
        (arrivals, signal) = AsyncStream.makeStream(of: Void.self, bufferingPolicy: .bufferingNewest(1))
    }

    func push(_ delivery: CoreDelivery) {
        waiting.withLock { $0.append(delivery) }
        signal.yield()
    }

    /// Everything waiting, oldest first.
    func take() -> [CoreDelivery] {
        waiting.withLock { waiting in
            defer { waiting.removeAll() }
            return waiting
        }
    }
}

/// The FFI driver's `Host` and `PatchSink`. Answered effects run here, on the driver's task;
/// patches and one-way effects go, in order, to one queue the runtime takes on the main actor.
public final class CoreHost: KeltaCore.Host, KeltaCore.PatchSink {
    private let http: any HttpPort
    private let workspace: WorkspaceURL
    private let clock: any ClockPort
    private let confirm: @Sendable (ConfirmPrompt) async -> Bool
    private let deliveries: DeliveryQueue

    /// The headers an `http` effect may carry (core-effect.v1's closed set).
    static let requestHeaders: Set<String> = ["If-Match", "Content-Type", "Accept", "Idempotency-Key"]
    /// The answer headers the core reads (core-input.v1).
    static let answerHeaders = ["ETag", "Location", "Content-Type"]

    init(
        http: any HttpPort,
        workspace: WorkspaceURL,
        clock: any ClockPort = SystemClock(),
        confirm: @escaping @Sendable (ConfirmPrompt) async -> Bool,
        deliveries: DeliveryQueue
    ) {
        self.http = http
        self.workspace = workspace
        self.clock = clock
        self.confirm = confirm
        self.deliveries = deliveries
    }

    // MARK: PatchSink

    public func apply(patch: String) {
        guard let patch = try? JSONValue.parse(patch) else { return }
        deliveries.push(.patch(patch))
    }

    // MARK: Host

    public func now() -> String {
        clock.now().formatted(Date.ISO8601FormatStyle(includingFractionalSeconds: true))
    }

    public func send(effect: String) {
        guard let effect = try? JSONValue.parse(effect) else { return }
        deliveries.push(.effect(effect))
    }

    public func answer(effect: String) async -> String {
        guard let effect = try? JSONValue.parse(effect) else { return Self.failure("network") }
        switch effect["kind"]?.string {
        case "http":
            return await request(effect)
        case "timer":
            let after = max(0, effect["afterMs"]?.number ?? 0)
            do {
                try await Task.sleep(for: .milliseconds(Int64(after)))
            } catch {
                return Self.failure("cancelled")
            }
            return #"{"fired":true}"#
        case "confirm":
            let prompt = effect["prompt"] ?? .null
            let confirmed = await confirm(ConfirmPrompt(
                testId: prompt["testId"]?.string ?? "",
                title: prompt["title"]?.string ?? "",
                name: prompt["name"]?.string ?? "",
                confirm: prompt["confirm"]?.string ?? "",
                cancel: prompt["cancel"]?.string ?? ""
            ))
            return JSONValue.object(["confirmed": .bool(confirmed)]).text
        case "files.pick", "files.capture":
            // Files arrive with the records slice (PR 2): no file is chosen.
            return #"{"files":[]}"#
        default:
            // `upload`, `files.save`, `files.share` and the device ports: this host offers none yet,
            // so the core never asks for them; an answer is still owed.
            return Self.failure("network")
        }
    }

    // MARK: HTTP

    private func request(_ effect: JSONValue) async -> String {
        guard let method = effect["method"]?.string, let path = effect["path"]?.string, Self.pathAllowed(path),
              var components = workspace.url(path: "/\(workspace.slug)\(path)")
                  .flatMap({ URLComponents(url: $0, resolvingAgainstBaseURL: false) })
        else { return Self.failure("network") }
        let query = (effect["query"]?.array ?? []).compactMap { pair -> URLQueryItem? in
            guard let name = pair[0]?.string, let value = pair[1]?.string else { return nil }
            return URLQueryItem(name: name, value: value)
        }
        if !query.isEmpty { components.queryItems = query }
        guard let url = components.url else { return Self.failure("network") }
        var headers: [String: String] = [:]
        for (name, value) in effect["headers"]?.object ?? [:] where Self.requestHeaders.contains(name) {
            if let value = value.string { headers[name] = value }
        }
        let body = effect["body"].flatMap { $0.isNull ? nil : $0 }
        if body != nil, headers["Content-Type"] == nil { headers["Content-Type"] = "application/vnd.api+json" }
        let timeout = UInt32(clamping: Int(effect["timeoutMs"]?.number ?? 30_000))
        let response: HttpResponse
        do {
            response = try await http.send(HttpRequest(
                method: method, url: url, headers: headers, body: body?.data, timeoutMs: timeout
            ))
        } catch {
            switch error {
            case .timedOut: return Self.failure("timeout")
            case .cancelled: return Self.failure("cancelled")
            default: return Self.failure("network")
            }
        }
        return Self.answer(response)
    }

    /// An HTTP response as the core's answer: `body` is the parsed JSON body, absent for an empty
    /// or non-JSON one.
    static func answer(_ response: HttpResponse) -> String {
        var headers: [String: JSONValue] = [:]
        for name in answerHeaders {
            if let value = response.headers.first(where: { $0.key.caseInsensitiveCompare(name) == .orderedSame })?.value {
                headers[name] = .string(value)
            }
        }
        var result: [String: JSONValue] = ["status": .number(Double(response.status)), "headers": .object(headers)]
        let type = headers["Content-Type"]?.string ?? ""
        if !response.body.isEmpty, type.contains("json"), let body = try? JSONValue.parse(data: response.body) {
            result["body"] = body
        }
        return JSONValue.object(result).text
    }

    static func failure(_ reason: String) -> String {
        JSONValue.object(["failure": .string(reason)]).text
    }

    /// Whether the host sends `path`: the core's rule again, before the request (the web host's
    /// `pathAllowed`).
    public static func pathAllowed(_ path: String) -> Bool {
        guard path.hasPrefix("/api/") || path.hasPrefix("/modules/"), !path.hasPrefix("//") else { return false }
        if path.contains(where: { "?#\\".contains($0) || $0.isWhitespace }) { return false }
        let lower = path.lowercased()
        if lower.contains("%2f") || lower.contains("%5c") { return false }
        return path.split(separator: "/", omittingEmptySubsequences: false).allSatisfy { segment in
            let decoded = segment.lowercased().replacingOccurrences(of: "%2e", with: ".")
            return decoded != "." && decoded != ".."
        }
    }

    /// Whether `openExternal` may open `url` (the web host's `externalAllowed`).
    public static func externalAllowed(_ text: String) -> URL? {
        guard let url = URL(string: text), let scheme = url.scheme?.lowercased() else { return nil }
        switch scheme {
        case "http", "https":
            guard let host = url.host(), !host.isEmpty, url.user() == nil, url.password() == nil else { return nil }
            return url
        case "mailto", "tel":
            return url.path().isEmpty && (URLComponents(url: url, resolvingAgainstBaseURL: false)?.path ?? "").isEmpty
                ? nil : url
        default:
            return nil
        }
    }
}
