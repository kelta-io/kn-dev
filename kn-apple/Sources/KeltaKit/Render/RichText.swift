// Rich text on the apple renderer (kn-dev spec p8/02 R45; ops/ui-portability R25–R32): a
// `rich-text.v1` document drawn natively, never as HTML. Display draws each block (paragraphs,
// headings with the header trait, quotes, lists with their markers) from `AttributedString` runs;
// a link is a link only when its `href` passes the rule again here. The editor is a `TextEditor`
// over `AttributedString`: the blocks ride as `PresentationIntent`, the marks as inline intents,
// and an edit maps the runs back to a document mechanically. The core puts it in canonical form,
// imports a paste's HTML and checks it (p2/46 R49); nothing here decides what the document means.
// Not on the watch: it draws only the wrist keys (kn-dev spec p8/02 W2, W4).
#if !os(watchOS)
import SwiftUI

enum RichText {
    /// R25's `href` rule: an `http(s)` URL with a host and no userinfo, or `mailto:` / `tel:`,
    /// lower-case scheme, no control character or space, at most 2048 characters.
    static func allowed(_ href: String) -> URL? {
        guard href.count <= 2048,
              !href.unicodeScalars.contains(where: { $0.value <= 0x20 || $0.value == 0x7f })
        else { return nil }
        if href.hasPrefix("mailto:") || href.hasPrefix("tel:") {
            return href.split(separator: ":", maxSplits: 1).last.map { !$0.isEmpty } == true ? URL(string: href) : nil
        }
        guard href.hasPrefix("http://") || href.hasPrefix("https://"),
              let components = URLComponents(string: href), let host = components.host, !host.isEmpty,
              components.user == nil, components.password == nil, !href.dropFirst(8).prefix(while: { !"/?#".contains($0) }).contains("@")
        else { return nil }
        return components.url
    }

    /// A block's inlines as runs: marks to attributes, a link as `.link` once allowed, a break as
    /// a line separator.
    static func inlines(_ items: [JSONValue]) -> AttributedString {
        var out = AttributedString()
        for item in items {
            switch item["type"]?.string {
            case "text":
                out += run(item)
            case "link":
                var linked = AttributedString()
                for child in item["children"]?.array ?? [] { linked += run(child) }
                if let href = item["href"]?.string, let url = allowed(href) { linked.link = url }
                out += linked
            case "break":
                out += AttributedString("\u{2028}")
            default:
                break
            }
        }
        return out
    }

    static func run(_ item: JSONValue) -> AttributedString {
        var text = AttributedString(item["text"]?.string ?? "")
        let marks = Set((item["marks"]?.array ?? []).compactMap(\.string))
        var intent: InlinePresentationIntent = []
        if marks.contains("bold") { intent.insert(.stronglyEmphasized) }
        if marks.contains("italic") { intent.insert(.emphasized) }
        if marks.contains("code") { intent.insert(.code) }
        if marks.contains("strike") { intent.insert(.strikethrough) }
        if !intent.isEmpty { text.inlinePresentationIntent = intent }
        if marks.contains("underline") { text.underlineStyle = .single }
        if marks.contains("strike") { text.strikethroughStyle = .single }
        return text
    }

    // MARK: The editor's runs

    /// The document as one `AttributedString`: each block's runs carry its `PresentationIntent`,
    /// blocks are separated by a newline.
    static func editable(_ document: JSONValue) -> AttributedString {
        var out = AttributedString()
        var identity = 0
        func next() -> Int {
            identity += 1
            return identity
        }
        // The newline that ends a block carries its intent, so an empty block keeps its kind.
        var last: PresentationIntent?
        func add(_ inlines: AttributedString, _ intent: PresentationIntent) {
            if let last {
                var separator = AttributedString("\n")
                separator.presentationIntent = last
                out += separator
            }
            var block = inlines
            block.presentationIntent = intent
            out += block
            last = intent
        }
        func blocks(_ items: [JSONValue], parent: PresentationIntent?) {
            for item in items {
                switch item["type"]?.string {
                case "paragraph":
                    add(inlines(item["children"]?.array ?? []), PresentationIntent(.paragraph, identity: next(), parent: parent))
                case "heading":
                    let level = Int(item["level"]?.number ?? 1)
                    add(inlines(item["children"]?.array ?? []), PresentationIntent(.header(level: level), identity: next(), parent: parent))
                case "quote":
                    blocks(item["children"]?.array ?? [], parent: PresentationIntent(.blockQuote, identity: next(), parent: parent))
                case "list":
                    let list = PresentationIntent(item["ordered"]?.bool == true ? .orderedList : .unorderedList, identity: next(), parent: parent)
                    for (index, entry) in (item["items"]?.array ?? []).enumerated() {
                        let listItem = PresentationIntent(.listItem(ordinal: index + 1), identity: next(), parent: list)
                        let children = entry["children"]?.array ?? []
                        // An item with no blocks is a run of the item itself.
                        if children.isEmpty { add(AttributedString(), listItem) } else { blocks(children, parent: listItem) }
                    }
                default:
                    break
                }
            }
        }
        blocks(document["children"]?.array ?? [], parent: nil)
        // A last block with no text keeps its kind on a newline of its own.
        if let last, out.runs.last?.presentationIntent != last {
            var separator = AttributedString("\n")
            separator.presentationIntent = last
            out += separator
        }
        return out
    }

    /// The editor's runs back to a document: consecutive runs with one intent are a block; a
    /// newline typed inside a block starts another block of its kind.
    static func document(_ text: AttributedString) -> JSONValue {
        // Each block: its intent and its inlines.
        var flat: [(intent: PresentationIntent?, inlines: [JSONValue])] = []
        var current: (intent: PresentationIntent?, inlines: [JSONValue])?
        // A block a newline opened, with nothing in it yet, takes the next run's intent.
        var opened = false
        for run in text.runs {
            let intent = run.presentationIntent
            if current?.intent != intent {
                if opened, current?.inlines.isEmpty == true {
                    current?.intent = intent
                } else {
                    if let block = current { flat.append(block) }
                    current = (intent, [])
                }
            } else if current == nil {
                current = (intent, [])
            }
            opened = false
            let pieces = String(text[run.range].characters).split(separator: "\n", omittingEmptySubsequences: false)
            for (index, piece) in pieces.enumerated() {
                if index > 0 {
                    if let block = current { flat.append(block) }
                    current = (intent, [])
                    opened = true
                }
                current?.inlines += inlineItems(String(piece), run)
            }
        }
        // A trailing block a newline opened is the end of the text, not a block.
        if let block = current, !(opened && block.inlines.isEmpty) { flat.append(block) }
        return ["type": "doc", "version": 1, "children": .array(tree(flat))]
    }

    static func inlineItems(_ piece: String, _ run: AttributedString.Runs.Run) -> [JSONValue] {
        var out: [JSONValue] = []
        let parts = piece.split(separator: "\u{2028}", omittingEmptySubsequences: false)
        for (index, part) in parts.enumerated() {
            if index > 0 { out.append(["type": "break"]) }
            guard !part.isEmpty else { continue }
            var marks: [JSONValue] = []
            let intent = run.inlinePresentationIntent ?? []
            if intent.contains(.stronglyEmphasized) { marks.append("bold") }
            if intent.contains(.code) { marks.append("code") }
            if intent.contains(.emphasized) { marks.append("italic") }
            if intent.contains(.strikethrough) || run.strikethroughStyle != nil { marks.append("strike") }
            if run.underlineStyle != nil { marks.append("underline") }
            var item: JSONValue = ["type": "text", "text": .string(String(part))]
            if !marks.isEmpty { item = .object((item.object ?? [:]).merging(["marks": .array(marks)]) { $1 }) }
            if let url = run.link {
                out.append(["type": "link", "href": .string(url.absoluteString), "children": [item]])
            } else {
                out.append(item)
            }
        }
        return out
    }

    /// Rebuilds quotes and lists from each block's intent path (outermost first).
    static func tree(_ flat: [(intent: PresentationIntent?, inlines: [JSONValue])]) -> [JSONValue] {
        typealias Path = [PresentationIntent.Kind]
        func path(_ intent: PresentationIntent?) -> Path {
            (intent?.components ?? []).reversed().map(\.kind)
        }
        func leaf(_ kind: PresentationIntent.Kind?, _ inlines: [JSONValue]) -> JSONValue {
            if case .header(let level) = kind {
                return ["type": "heading", "level": .number(Double(min(max(level, 1), 3))), "children": .array(inlines)]
            }
            return ["type": "paragraph", "children": .array(inlines)]
        }
        // Group blocks under their containers, one level at a time.
        func build(_ items: [(path: Path, inlines: [JSONValue], ids: [Int])], depth: Int) -> [JSONValue] {
            var out: [JSONValue] = []
            var index = 0
            while index < items.count {
                let item = items[index]
                guard item.path.count > depth + 1 else {
                    out.append(leaf(item.path.last, item.inlines))
                    index += 1
                    continue
                }
                let kind = item.path[depth]
                let id = item.ids[depth]
                var group: [(path: Path, inlines: [JSONValue], ids: [Int])] = []
                while index < items.count, items[index].path.count > depth + 1, items[index].ids[depth] == id {
                    group.append(items[index])
                    index += 1
                }
                switch kind {
                case .blockQuote:
                    out.append(["type": "quote", "children": .array(build(group, depth: depth + 1).filter { $0["type"]?.string == "paragraph" })])
                case .orderedList, .unorderedList:
                    var entries: [JSONValue] = []
                    var start = 0
                    while start < group.count {
                        let itemId = group[start].ids.count > depth + 1 ? group[start].ids[depth + 1] : -1
                        var end = start
                        while end < group.count, (group[end].ids.count > depth + 1 ? group[end].ids[depth + 1] : -1) == itemId { end += 1 }
                        let blocks = group[start ..< end].filter { $0.path.count > depth + 2 }
                        entries.append(["children": .array(build(Array(blocks), depth: depth + 2))])
                        start = end
                    }
                    out.append(["type": "list", "ordered": .bool(kind == .orderedList), "items": .array(entries)])
                default:
                    out += build(group, depth: depth + 1)
                }
            }
            return out
        }
        let items = flat.map { block in
            (path: path(block.intent), inlines: block.inlines, ids: (block.intent?.components ?? []).reversed().map(\.identity))
        }
        return build(items, depth: 0)
    }
}

/// A rich-text document, drawn (a detail's value, a display).
struct RichTextView: View {
    let document: JSONValue
    var testId: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            RichBlocks(blocks: document["children"]?.array ?? [], depth: 0)
        }
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier(testId ?? "")
    }
}

struct RichBlocks: View {
    let blocks: [JSONValue]
    let depth: Int

    var body: some View {
        ForEach(Array(blocks.enumerated()), id: \.offset) { _, block in
            RichBlock(block: block, depth: depth)
        }
    }
}

struct RichBlock: View {
    let block: JSONValue
    let depth: Int

    var body: some View {
        switch block["type"]?.string {
        case "heading":
            let level = Int(block["level"]?.number ?? 1)
            Text(RichText.inlines(block["children"]?.array ?? []))
                .font(level == 1 ? .title2.bold() : level == 2 ? .title3.bold() : .headline)
                .accessibilityAddTraits(.isHeader)
        case "quote":
            HStack(alignment: .top, spacing: 8) {
                Rectangle().fill(.secondary).frame(width: 3).accessibilityHidden(true)
                VStack(alignment: .leading, spacing: 6) { RichBlocks(blocks: block["children"]?.array ?? [], depth: depth) }
                    .foregroundStyle(.secondary)
            }
        case "list":
            let ordered = block["ordered"]?.bool == true
            VStack(alignment: .leading, spacing: 4) {
                ForEach(Array((block["items"]?.array ?? []).enumerated()), id: \.offset) { index, item in
                    HStack(alignment: .firstTextBaseline, spacing: 6) {
                        Text(verbatim: ordered ? "\(index + 1)." : "•").monospacedDigit()
                        VStack(alignment: .leading, spacing: 4) { RichBlocks(blocks: item["children"]?.array ?? [], depth: depth + 1) }
                    }
                }
            }
            .padding(.leading, CGFloat(depth) * 12)
        default:
            Text(RichText.inlines(block["children"]?.array ?? []))
        }
    }
}

/// The rich-text control: the document's JSON text in, a document's JSON text out.
struct RichTextEditor: View {
    let document: String
    let label: String
    let copy: RendererCopy
    let change: (String) -> Void
    @State private var text = AttributedString()
    @State private var shown = ""
    // While the user types, the core's canonical echo of an edit does not reload the editor.
    @FocusState private var focused: Bool

    var body: some View {
        TextEditor(text: $text)
            .frame(minHeight: 120)
            .focused($focused)
            .accessibilityLabel(label)
            .onAppear { load() }
            .onChange(of: document) { _, _ in if document != shown, !focused { load() } }
            .onChange(of: focused) { _, now in if !now, document != shown { load() } }
            .onChange(of: text) { _, edited in
                let next = edited.characters.isEmpty ? "" : RichText.document(edited).text
                guard next != shown else { return }
                shown = next
                change(next)
            }
    }

    private func load() {
        shown = document
        let parsed = (try? JSONValue.parse(document)) ?? ["type": "doc", "version": 1, "children": []]
        text = RichText.editable(parsed)
    }
}
#endif
