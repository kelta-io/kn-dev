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
        if let text = server[key]?.string { return text }
        return Bundle.module.localizedString(forKey: key, value: key, table: "Renderer")
    }
}

/// One open view, as its node views see it.
@MainActor
public struct RenderSession {
    public let store: TreeStore
    public let copy: RendererCopy
    let send: @MainActor (_ node: String, _ name: String, _ payload: JSONValue?) -> Void

    public init(store: TreeStore, copy: RendererCopy = RendererCopy(), send: @escaping @MainActor (String, String, JSONValue?) -> Void) {
        self.store = store
        self.copy = copy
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
