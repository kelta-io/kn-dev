// The apple host's Locale (kn-dev spec p8/02 R11, p2/46 R11, R33): the two synchronous calls the
// core makes mid-render, drawn with Foundation. The core has already chosen the kind, rounded
// `value` exactly (decimal text, read here as a `Decimal`, never a float) and decided nulls,
// durations and byte units; this only draws the locale's glyphs. kn-protocol
// `ui/conformance/format/specs.json` fixes what it draws, as it does the web's `Intl` locale.
import Foundation
import KeltaCore
import Synchronization

public final class AppleLocale: HostLocale {
    public let locale: Locale
    private let formatters = Mutex<[String: DateFormatter]>([:])

    private static let posix = Locale(identifier: "en_US_POSIX")
    private static let utc = TimeZone(identifier: "UTC")!

    /// `tag` is a BCP 47 tag; none means the device's current locale.
    public init(tag: String? = nil) {
        locale = tag.map { Locale(identifier: $0) } ?? .autoupdatingCurrent
    }

    public func format(spec: String) -> String {
        guard let spec = try? JSONValue.parse(spec), let kind = spec["kind"]?.string,
              let value = spec["value"]?.string
        else { return "—" }
        let digits = spec["digits"]?.number.flatMap { $0.rounded() == $0 && $0 >= 0 ? Int($0) : nil }
        let style = spec["style"]?.string
        switch kind {
        case "number":
            guard let number = Self.decimal(value) else { return "—" }
            let most = digits ?? 3
            let least = style == "fixed" ? most : 0
            return number.formatted(Decimal.FormatStyle(locale: locale).precision(.fractionLength(least ... most)))
        case "integer":
            guard let number = Self.decimal(value) else { return "—" }
            return number.formatted(Decimal.FormatStyle(locale: locale).precision(.fractionLength(0)))
        case "percent":
            guard let number = Self.decimal(value) else { return "—" }
            return number.formatted(
                Decimal.FormatStyle.Percent(locale: locale).precision(.fractionLength(0 ... (digits ?? 1)))
            )
        case "currency":
            guard let number = Self.decimal(value) else { return "—" }
            let code = spec["currency"]?.string ?? ""
            guard Locale.Currency.isoCurrencies.contains(where: { $0.identifier == code }) else {
                // A code Foundation does not know: the number alone.
                var plain = Decimal.FormatStyle(locale: locale)
                if let digits { plain = plain.precision(.fractionLength(digits)) }
                return number.formatted(plain)
            }
            var currency = Decimal.FormatStyle.Currency(code: code, locale: locale)
            if let digits { currency = currency.precision(.fractionLength(digits)) }
            return number.formatted(currency)
        case "datetime":
            guard let date = Self.instant(value) else { return "—" }
            let zone = spec["timeZone"]?.string.flatMap(TimeZone.init(identifier:)) ?? Self.utc
            return formatter(style: style, withTime: true, zone: zone).string(from: date)
        case "date":
            // A calendar date: drawn at its UTC midnight in UTC, so no zone moves it.
            guard let date = Self.instant("\(value)T00:00:00Z") else { return "—" }
            return formatter(style: style, withTime: false, zone: Self.utc).string(from: date)
        default:
            return value
        }
    }

    /// The CLDR plural category of `n` (decimal text). Foundation selects it through a stringsdict
    /// whose every category maps to its own name. Foundation reads only the number, not the
    /// digits written: a whole value written with fraction digits ("1.0") is asked as a value
    /// with a fraction, so the rules that require no visible fraction digits (English "one",
    /// Polish "few") do not match, as CLDR says. It never answers `zero` (the stringsdict has no
    /// such key, since Foundation would read it as the value 0): the few languages with a CLDR
    /// `zero` category get `other` there, and an exact `=0` case still matches (spec p8/02 R11).
    public func plural(n: String) -> String {
        guard let number = Double(n), number.isFinite else { return "other" }
        let fraction = n.split(separator: ".", maxSplits: 1).dropFirst().first.map(\.count) ?? 0
        if fraction == 0, let whole = Int64(exactly: number) {
            return String(format: Self.integerFormat, locale: locale, whole)
        }
        let asked = number.rounded(.towardZero) == number ? number + (number < 0 ? -0.5 : 0.5) : number
        return String(format: Self.decimalFormat, locale: locale, asked)
    }

    private static let integerFormat = Bundle.module.localizedString(forKey: "integer", value: nil, table: "Plural")
    private static let decimalFormat = Bundle.module.localizedString(forKey: "decimal", value: nil, table: "Plural")

    private static func decimal(_ text: String) -> Decimal? {
        Decimal(string: text, locale: posix)
    }

    private static func instant(_ text: String) -> Date? {
        try? Date(text, strategy: .iso8601)
    }

    /// The hour fields of `pattern` at one letter, outside quoted literals.
    static func numericHour(_ pattern: String) -> String {
        rewriteUnquoted(pattern) { $0.replacing(/([HhKk])\1+/) { String($0.output.1) } }
    }

    /// A medium date and short time joined with CLDR's plain glue (`{1}, {0}`), as `Intl` draws
    /// them, not the `atTime` glue newer ICUs pick ("Mar 30, 2026 at 12:00 AM"): a quoted word
    /// between the date and the time becomes a comma.
    static func plainGlue(_ pattern: String) -> String {
        pattern.replacing(/\s*'[^']+'\s*(?=[HhKkj])/, with: ", ")
    }

    private static func rewriteUnquoted(_ pattern: String, _ edit: (String) -> String) -> String {
        pattern.split(separator: "'", omittingEmptySubsequences: false).enumerated()
            .map { $0.offset.isMultiple(of: 2) ? edit(String($0.element)) : String($0.element) }
            .joined(separator: "'")
    }

    /// One formatter per style and zone. A template is an ICU skeleton, the same one `Intl`
    /// picks for the web's options, so both hosts draw a style alike.
    private func formatter(style: String?, withTime: Bool, zone: TimeZone) -> DateFormatter {
        let key = "\(style ?? "")|\(withTime)|\(zone.identifier)"
        return formatters.withLock { cache in
            if let formatter = cache[key] { return formatter }
            let formatter = DateFormatter()
            formatter.locale = locale
            formatter.timeZone = zone
            formatter.calendar = Calendar(identifier: .gregorian)
            switch style {
            case "time":
                // `Intl`'s numeric hour: the skeleton's one-letter hour, which ICU's generator
                // widens to two in some locales ("09:05" for "9:05" in German).
                formatter.setLocalizedDateFormatFromTemplate("jmm")
                formatter.dateFormat = Self.numericHour(formatter.dateFormat)
            case "monthDay": formatter.setLocalizedDateFormatFromTemplate("MMMd")
            case "monthYear": formatter.setLocalizedDateFormatFromTemplate("MMMMy")
            case "year": formatter.setLocalizedDateFormatFromTemplate("y")
            case "weekday": formatter.setLocalizedDateFormatFromTemplate("EEE")
            case "full": formatter.dateStyle = .full
            default:
                formatter.dateStyle = .medium
                formatter.timeStyle = withTime ? .short : .none
                if withTime { formatter.dateFormat = Self.plainGlue(formatter.dateFormat) }
            }
            cache[key] = formatter
            return formatter
        }
    }
}
