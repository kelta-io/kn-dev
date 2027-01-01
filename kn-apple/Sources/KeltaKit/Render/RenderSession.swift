// What every node view of one open view reads (kn-dev spec p8/02 R10, R11, R36): the session's
// store, the way back to the core, and the renderer's copy.
import Foundation
import SwiftUI

/// The renderer's own strings, keyed as `@kn/blocks`' messages: the workspace's message catalog
/// first (a plain text entry), else the app's bundled English (R36).
public struct RendererCopy: Sendable {
    public var server: [String: JSONValue]

    public init(server: [String: JSONValue] = [:]) {
        self.server = server
    }

    public func text(_ key: String) -> String {
        server[key]?.string ?? Self.bundled[key]?.string ?? key
    }

    /// A message with its `{name}` arguments put in (the web's plain placeholders).
    public func format(_ key: String, _ arguments: [String: String]) -> String {
        arguments.reduce(text(key)) { out, argument in out.replacingOccurrences(of: "{\(argument.key)}", with: argument.value) }
    }

    /// A plural message (`{one, other, …}` on the web) with `{count}` and its other arguments put
    /// in: the form for the locale's category, else `other`, from the server's forms, else the
    /// bundled ones.
    public func plural(_ key: String, count: String, _ arguments: [String: String] = [:], locale: AppleLocale = AppleLocale()) -> String {
        let category = locale.plural(n: count)
        let all = arguments.merging(["count": count]) { mine, _ in mine }
        let forms = server[key]?.object ?? Self.bundled[key]?.object
        let chosen = forms?[category]?.string ?? forms?["other"]?.string ?? key
        return all.reduce(chosen) { out, argument in out.replacingOccurrences(of: "{\(argument.key)}", with: argument.value) }
    }
}

extension RendererCopy {
    /// The bundled English as the core's message catalog (R36), as kn-shell hands the core
    /// `@kn/ui`'s and `@kn/blocks`' messages: `catalog-messages.json`, generated from those
    /// packages and bundled by symlink (so one commit is one catalog), with this renderer's own
    /// keys from `Renderer.strings` over it. The workspace's catalog is laid over both, so a key
    /// the workspace does not define still reaches the screen as text, never as its key.
    public static let bundled: [String: JSONValue] = {
        var out: [String: JSONValue] = [:]
        if let url = Bundle.module.url(forResource: "catalog-messages", withExtension: "json"),
           let data = try? Data(contentsOf: url), let messages = (try? JSONValue.parse(data: data))?.object {
            out = messages
        }
        if let url = Bundle.module.url(forResource: "Renderer", withExtension: "strings"),
           let table = NSDictionary(contentsOf: url) as? [String: String] {
            out.merge(catalog(table)) { _, own in own }
        }
        return out
    }()

    /// `Renderer.strings` in the catalog's shape: a plural's `<key>.<category>` entries (those
    /// with an `other`) become one `{category: text}` object, the web's plural message.
    static func catalog(_ table: [String: String]) -> [String: JSONValue] {
        let categories: Set<Substring> = ["zero", "one", "two", "few", "many", "other"]
        var out: [String: JSONValue] = [:]
        var plurals: [String: [String: JSONValue]] = [:]
        for (key, text) in table {
            if let dot = key.lastIndex(of: "."), case let category = key[key.index(after: dot)...],
               categories.contains(category), table["\(key[..<dot]).other"] != nil {
                plurals[String(key[..<dot]), default: [:]][String(category)] = .string(text)
            } else {
                out[key] = .string(text)
            }
        }
        for (key, forms) in plurals { out[key] = .object(forms) }
        return out
    }
}

/// A view inside another one (kn-dev spec p11/07 R1): a session of its own, which whoever opened it
/// resizes and closes.
@MainActor
public struct NestedView {
    let session: RenderSession
    let resize: @MainActor (_ sizeClass: String) -> Void
    let close: @MainActor () -> Void
}

/// One open view, as its node views see it.
@MainActor
public struct RenderSession {
    public let store: TreeStore
    public let copy: RendererCopy
    let send: @MainActor (_ node: String, _ name: String, _ payload: JSONValue?) -> Void
    /// Follows a model's link (`{route, params}`) and opens an `href`: the host's navigation.
    let follow: @MainActor (JSONValue) -> Void
    let openHref: @MainActor (String) -> Void
    /// Opens a model's link in a new window (R41), where the device has windows.
    let openWindow: (@MainActor (JSONValue) -> Void)?
    /// Copies the page's own web address, without its query (kn-dev spec p11/02 R40); nil where the
    /// page has none.
    let copyLink: (@MainActor () -> Void)?
    /// Opens a target a model names as a session inside this one; nil where there is no runtime.
    let nest: (@MainActor (JSONValue) -> NestedView?)?

    public init(
        store: TreeStore,
        copy: RendererCopy = RendererCopy(),
        follow: @escaping @MainActor (JSONValue) -> Void = { _ in },
        openHref: @escaping @MainActor (String) -> Void = { _ in },
        openWindow: (@MainActor (JSONValue) -> Void)? = nil,
        copyLink: (@MainActor () -> Void)? = nil,
        nest: (@MainActor (JSONValue) -> NestedView?)? = nil,
        send: @escaping @MainActor (String, String, JSONValue?) -> Void
    ) {
        self.store = store
        self.copy = copy
        self.follow = follow
        self.openHref = openHref
        self.openWindow = openWindow
        self.copyLink = copyLink
        self.nest = nest
        self.send = send
    }

    /// A renderer event (R10): the node, the event's name and its typed payload.
    public func dispatch(_ node: String, _ name: String, _ payload: JSONValue? = nil) {
        send(node, name, payload)
    }
}

extension EnvironmentValues {
    @Entry var renderSession: RenderSession?
}
