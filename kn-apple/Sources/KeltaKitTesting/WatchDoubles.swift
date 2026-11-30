// The watch hand-over's doubles (kn-dev spec p8/03 R41, R45, R46): a link that records every
// dictionary it carries, so a test can prove no token crossed it, and an owner check with a
// scripted answer. Debug builds only, like every file of this target.
#if DEBUG
import Foundation
import KeltaKit

/// A `WatchLink` in memory. Two of them `pair` into the phone's and the watch's ends: what one
/// publishes or sends, the other receives. Every dictionary is recorded as its bytes.
public final class RecordingWatchLink: WatchLink, @unchecked Sendable {
    private let lock = NSLock()
    private var dictionaries: [[String: Any]] = []
    private weak var peer: RecordingWatchLink?
    private let continuation: AsyncStream<WatchHandOverMessage>.Continuation
    public let received: AsyncStream<WatchHandOverMessage>

    public init() {
        (received, continuation) = AsyncStream.makeStream(of: WatchHandOverMessage.self)
    }

    /// The phone's and the watch's ends of one pairing.
    public static func pair() -> (phone: RecordingWatchLink, watch: RecordingWatchLink) {
        let phone = RecordingWatchLink()
        let watch = RecordingWatchLink()
        phone.peer = watch
        watch.peer = phone
        return (phone, watch)
    }

    /// Delivers a message as if the other end had sent it.
    public func deliver(_ message: WatchHandOverMessage) {
        // Through the dictionary, as Watch Connectivity carries it.
        if let decoded = WatchHandOverMessage(message.dictionary) { continuation.yield(decoded) }
    }

    public func publish(_ message: WatchHandOverMessage) { carry(message) }
    public func send(_ message: WatchHandOverMessage) { carry(message) }

    private func carry(_ message: WatchHandOverMessage) {
        let dictionary = message.dictionary
        let target = lock.withLock { () -> RecordingWatchLink? in
            dictionaries.append(dictionary)
            return peer
        }
        target?.deliver(message)
    }

    /// Every dictionary this end put on the link, as the text of its values.
    public var carried: [String] {
        lock.withLock {
            dictionaries.map { dictionary in
                dictionary.map { key, value in
                    "\(key)=" + ((value as? Data).map { String(decoding: $0, as: UTF8.self) } ?? "\(value)")
                }.joined(separator: "&")
            }
        }
    }

    public var messageCount: Int { lock.withLock { dictionaries.count } }
}

/// Device owner authentication with a scripted answer, counting the asks.
public final class ScriptedOwner: OwnerAuthentication, @unchecked Sendable {
    private let lock = NSLock()
    private var answer: Bool
    private var count = 0

    public init(passes: Bool) {
        answer = passes
    }

    public var asked: Int { lock.withLock { count } }

    public func authenticate(reason: String) async -> Bool {
        lock.withLock {
            count += 1
            return answer
        }
    }
}
#endif
