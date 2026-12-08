// The host ports of kn-dev spec p8/02 §2.D besides HTTP and Auth: what the core asks of the app
// for navigation, the browser, feedback, files and time. Port contracts are ops/ui-portability
// R18–R24 and p2/45's; each protocol becomes a uniffi foreign trait once the core exists (W3).
// The core decides every rule (which URL may open, which file is too large, what a route
// means); a port only does what it is told on this platform.
import Foundation
import UniformTypeIdentifiers

/// A destination as blocks name it: a route key and its params, never a URL (R27), and the page's
/// query when its link carries one (kn-dev spec p2/34 R9: a related list's "show all" opens the
/// child's list with its `filter`).
public struct RouteRef: Codable, Hashable, Sendable {
    public var route: String
    public var params: [String: String]
    public var query: [String: String]

    public init(route: String, params: [String: String] = [:], query: [String: String] = [:]) {
        self.route = route
        self.params = params
        self.query = query
    }

    private enum CodingKeys: String, CodingKey { case route, params, query }

    /// A stored route from before `query` decodes with none.
    public init(from decoder: any Decoder) throws {
        let container = try decoder.container(keyedBy: CodingKeys.self)
        route = try container.decode(String.self, forKey: .route)
        params = try container.decode([String: String].self, forKey: .params)
        query = try container.decodeIfPresent([String: String].self, forKey: .query) ?? [:]
    }
}

/// Navigate (R27): push onto the current column's stack, or replace its top.
@MainActor
public protocol NavigatePort: AnyObject {
    func navigate(_ to: RouteRef)
    func replace(_ with: RouteRef)
}

/// openExternal (R28): the system browser, Maps for `geo:`. The core has already checked the URL.
@MainActor
public protocol ExternalPort: AnyObject {
    func openExternal(_ url: URL)
}

/// Confirm (R29): a `confirmationDialog` with the core's `confirm` prompt, its texts already
/// resolved in the user's language (core-effect.v1).
public struct ConfirmPrompt: Sendable, Equatable {
    public var testId: String
    public var title: String
    /// The record's name, shown as data, never as copy.
    public var name: String
    public var confirm: String
    public var cancel: String

    public init(testId: String, title: String, name: String, confirm: String, cancel: String) {
        self.testId = testId
        self.title = title
        self.name = name
        self.confirm = confirm
        self.cancel = cancel
    }
}

@MainActor
public protocol ConfirmPort: AnyObject {
    func confirm(_ prompt: ConfirmPrompt) async -> Bool
}

/// Clock (R26): UTC now and the device's IANA zone. `viewTimeZone` is the core's.
public protocol ClockPort: Sendable {
    func now() -> Date
    func deviceTimeZone() -> String
}

public struct SystemClock: ClockPort {
    public init() {}
    public func now() -> Date { Date() }
    public func deviceTimeZone() -> String { TimeZone.current.identifier }
}

/// A file the user picked, with its size read from the file's resource values before any read,
/// so the core decides `shell.fileInput.tooLarge` first (R23).
public struct PickedFile: Sendable, Equatable {
    public var url: URL
    public var name: String
    public var size: Int64
    public var contentType: String?

    public init(url: URL, name: String, size: Int64, contentType: String?) {
        self.url = url
        self.name = name
        self.size = size
        self.contentType = contentType
    }

    /// Reads the name, size and type of `url` without reading its bytes.
    public static func describe(_ url: URL) throws -> PickedFile {
        let values = try url.resourceValues(forKeys: [.fileSizeKey, .totalFileSizeKey, .contentTypeKey, .nameKey])
        let size = Int64(values.totalFileSize ?? values.fileSize ?? 0)
        return PickedFile(url: url, name: values.name ?? url.lastPathComponent, size: size, contentType: values.contentType?.preferredMIMEType)
    }
}

/// What `Files.capture` may take (R24). The Mac offers none.
public enum CaptureKind: String, Sendable, CaseIterable {
    case photo, video, document
}

/// Files (R23–R25): pick, capture, save and share. Upload is the HTTP port's `upload`.
@MainActor
public protocol FilesPort: AnyObject {
    func pick(accept: [UTType], multiple: Bool) async -> [PickedFile]
    /// The kinds this device can capture; empty on macOS.
    func captureKinds() -> Set<CaptureKind>
    func capture(_ kind: CaptureKind) async -> PickedFile?
    func save(_ data: Data, suggestedName: String) async -> Bool
    func share(_ file: URL) async
}

/// Theme (R30): the core's resolved theme, applied by the host (§2.E).
@MainActor
public protocol ThemePort: AnyObject {
    func apply(_ theme: AppleTheme)
    /// Back to the built-in look: no theme tokens, no density. The mode stays.
    func reset()
}
