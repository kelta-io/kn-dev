// Compatibility with the server (kn-dev spec p8/02 R59). A server newer than the app keeps
// working (a key the app lacks is the unsupported placeholder). Only the platform setting
// `native.apple.min-version` (client exposure, so `GET /api/me/settings` carries it) stops an app:
// when it is above the app's `CFBundleShortVersionString`, the app shows "Update required" with
// the App Store link and does nothing else.
import Foundation

/// A platform version, `<YYYY>.<M>.<n>` (the release's tag, ROADMAP → Releases), compared part by
/// part as numbers.
public struct PlatformVersion: Comparable, Sendable, CustomStringConvertible {
    public let parts: [Int]

    public init?(_ text: String) {
        let pieces = text.split(separator: ".", omittingEmptySubsequences: false)
        guard pieces.count == 3 else { return nil }
        var parts: [Int] = []
        for piece in pieces {
            guard !piece.isEmpty, piece.count <= 4, piece.allSatisfy(\.isASCII), let number = Int(piece), number >= 0 else { return nil }
            parts.append(number)
        }
        self.parts = parts
    }

    public static func < (lhs: PlatformVersion, rhs: PlatformVersion) -> Bool {
        lhs.parts.lexicographicallyPrecedes(rhs.parts)
    }

    public var description: String { parts.map(String.init).joined(separator: ".") }
}

public enum Compatibility {
    /// `native.apple.min-version`.
    public static let minVersionKey = "native.apple.min-version"

    /// Whether the server requires a newer app: its minimum is set and above `appVersion`. A
    /// minimum that does not parse requires nothing (the setting's schema refuses one anyway); an
    /// app version that does not parse (a developer's `0.0.0` parses) is below any minimum.
    public static func updateRequired(settings: [String: JSONValue], appVersion: String) -> Bool {
        guard let text = settings[minVersionKey]?.string, let minimum = PlatformVersion(text) else { return false }
        guard let app = PlatformVersion(appVersion) else { return true }
        return app < minimum
    }
}
