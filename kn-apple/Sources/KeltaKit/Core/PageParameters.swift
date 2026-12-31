// A report page's chosen values as its address holds them (kn-dev spec p11/02 R29): `p.<key>` query
// members. The web keeps them in the browser's address and history. The app has no address bar, so
// the chrome keeps them for each open page: each change is a new entry, so Back and Forward undo and
// redo it, and the page opens on the values it was left with after Refresh or a pushed record. The
// core chooses and reads every value; this only stores the texts.
import Foundation
import Observation

@MainActor @Observable
public final class PageParameters {
    /// What a parameter's member of the query starts with.
    nonisolated static let prefix = "p."

    private var entries: [[String: String]]
    private var at = 0
    /// Counts the changes the core did not make (Back, Forward, a link), which the open page must be
    /// told of.
    public private(set) var steps = 0

    public init(query: [String: String] = [:]) {
        entries = [Self.of(query)]
    }

    public var current: [String: String] { entries[at] }
    public var canGoBack: Bool { at > 0 }
    public var canGoForward: Bool { at + 1 < entries.count }

    /// The core wrote the page's values: they replace every `p.` member as one new entry, and what
    /// Back had left ahead is gone, as in a browser.
    func write(_ query: [String: String]) {
        let next = Self.of(query)
        guard next != current else { return }
        entries.removeSubrange((at + 1)...)
        entries.append(next)
        at += 1
    }

    /// A link opens this page again: it goes to the link's values, as a new entry.
    func visit(_ query: [String: String]) {
        let before = at
        write(query)
        if at != before { steps += 1 }
    }

    func back() { step(-1) }
    func forward() { step(1) }

    private func step(_ by: Int) {
        guard entries.indices.contains(at + by) else { return }
        at += by
        steps += 1
    }

    /// `query` with the page's values in place of its own.
    func placed(in query: [String: JSONValue]) -> [String: JSONValue] {
        query.filter { !$0.key.hasPrefix(Self.prefix) }.merging(current.mapValues(JSONValue.string)) { _, own in own }
    }

    /// `target` opening on the page's values. A target without a `query` has no address and stays as it is.
    func placed(in target: JSONValue) -> JSONValue {
        guard var open = target.object, let query = open["query"]?.object else { return target }
        open["query"] = .object(placed(in: query))
        return .object(open)
    }

    /// The parameters among a query's members.
    nonisolated static func of(_ query: [String: String]) -> [String: String] {
        query.filter { $0.key.hasPrefix(prefix) }
    }

    /// The parameters a web address carries, read as a browser reads its query: `+` is a space, and
    /// the first of two members with one name counts.
    nonisolated static func of(_ url: URL) -> [String: String] {
        guard var parts = URLComponents(url: url, resolvingAgainstBaseURL: false) else { return [:] }
        parts.percentEncodedQuery = parts.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%20")
        let pairs = (parts.queryItems ?? []).map { ($0.name, $0.value ?? "") }
        return of(Dictionary(pairs) { first, _ in first })
    }
}

/// The parameters of each page the chrome holds open, by its route's id.
@MainActor
final class PageParametersBook {
    private var pages: [String: PageParameters] = [:]

    func page(_ id: String, query: [String: String]) -> PageParameters {
        if let page = pages[id] { return page }
        let page = PageParameters(query: query)
        pages[id] = page
        return page
    }

    /// A link opens `id`, which may be open already.
    func visit(_ id: String, query: [String: String]) { pages[id]?.visit(query) }

    /// Forgets the pages that were left, so a report opened again starts from its own values.
    func keep(_ ids: Set<String>) {
        pages = pages.filter { ids.contains($0.key) }
    }
}
