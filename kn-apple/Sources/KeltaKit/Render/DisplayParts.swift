// The members of a value's display (kn-protocol `render-models/kn.record-list.v1` `$defs/display`)
// that kn-dev spec ops/ui-ledger R18 and p8/14 R23 add, read from the core's tree (R19: the core
// decides what each type shows, its icon and tone included; this only reads it, R8).
// `DisplayValue` draws them.
import Foundation

public struct DisplayParts: Equatable, Sendable {
    /// A status tone (R5); `neutral` draws `muted-fg` on `accent`.
    public enum Tone: String, Equatable, Sendable {
        case success, info, warning, danger, neutral

        /// The colour token of the tone's text and tint; `nil` is neutral.
        public var token: ColorToken? {
            switch self {
            case .success: .success
            case .info: .info
            case .warning: .warning
            case .danger: .danger
            case .neutral: nil
            }
        }
    }

    public struct Badge: Equatable, Sendable {
        public let text: String
        public let tone: Tone
        /// A free colour: the dot only (C5).
        public let color: RGB?
        /// An icon of the set (kn-dev spec p8/14 R11), drawn before the text in place of the dot.
        public var icon: String? = nil
    }

    public struct Row: Equatable, Sendable {
        public let key: String
        public let text: String
    }

    public let badges: [Badge]
    public let check: Bool?
    public let rows: [Row]
    public let more: Int
    public let copy: Bool
    public let age: String?
    /// A formatted number: tabular figures (R9).
    public let numeric: Bool
    /// Kn-dev spec p8/14 R10, R21–R23: an icon of the set drawn before the value (a reference's
    /// collection's, or the field display's: the first true rule's, a flag, the fixed icon).
    /// Always decorative: the text carries the value.
    public let icon: String?
    /// Kn-dev spec p8/14 R23: the first true display rule's tone. The value draws as a tone
    /// badge with its text (ops/ui-ledger R5: never colour alone), and a picklist's badges take it.
    public let tone: Tone?

    public init(_ value: JSONValue?) {
        let ruled = value?["tone"]?.string.flatMap(Tone.init(rawValue:))
        badges = (value?["badges"]?.array ?? []).compactMap { badge in
            guard let text = badge["text"]?.string else { return nil }
            let tone = ruled ?? badge["tone"]?.string.flatMap(Tone.init(rawValue:)) ?? .neutral
            return Badge(text: text, tone: tone, color: badge["color"]?.string.flatMap { RGB(hex: $0.lowercased()) },
                         icon: badge["icon"]?.string)
        }
        check = value?["check"]?.bool
        rows = (value?["rows"]?.array ?? []).compactMap { row in
            guard let key = row["key"]?.string, let text = row["text"]?.string else { return nil }
            return Row(key: key, text: text)
        }
        more = Int(value?["more"]?.number ?? 0)
        copy = value?["copy"]?.bool == true
        age = value?["age"]?.string
        numeric = value?["numeric"]?.bool == true
        icon = value?["icon"]?.string.flatMap { $0.isEmpty ? nil : $0 }
        tone = value?["tone"]?.string.flatMap(Tone.init(rawValue:))
    }
}
