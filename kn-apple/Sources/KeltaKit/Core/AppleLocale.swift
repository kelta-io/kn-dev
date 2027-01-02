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

    /// No tag was given: the device's locale, which a signed-in principal's `locale` replaces
    /// (kn-dev spec p8/14 R29).
    public let followsDevice: Bool

    /// `tag` is a BCP 47 tag; none means the device's current locale.
    public init(tag: String? = nil) {
        locale = tag.map { Locale(identifier: $0) } ?? .autoupdatingCurrent
        followsDevice = tag == nil
    }

    /// The locale a session formats in (kn-dev spec p8/14 R29): the principal's `locale` (`GET
    /// /api/me`, BCP 47) when this one follows the device, else this one. A missing, empty or
    /// malformed tag keeps the device's.
    public func principal(_ tag: String?) -> AppleLocale {
        guard followsDevice, let tag, !tag.isEmpty, tag.count <= 35,
              tag.allSatisfy({ $0.isASCII && ($0.isLetter || $0.isNumber || $0 == "-" || $0 == "_") })
        else { return self }
        return AppleLocale(tag: tag.replacingOccurrences(of: "_", with: "-"))
    }

    public func format(spec: String) -> String {
        guard let spec = try? JSONValue.parse(spec), let kind = spec["kind"]?.string,
              let value = spec["value"]?.string
        else { return "—" }
        let options = NumberOptions(spec)
        let style = spec["style"]?.string
        switch kind {
        case "number":
            guard let number = Self.decimal(value) else { return "—" }
            let fixed = style == "fixed"
            var format = options.apply(Decimal.FormatStyle(locale: locale))
            if options.compact { format = format.notation(.compactName) }
            if let digits = options.fraction(fallback: 3, floor: fixed ? options.digits ?? 3 : 0) {
                format = format.precision(.fractionLength(digits))
            }
            return number.formatted(format)
        case "integer":
            guard let number = Self.decimal(value) else { return "—" }
            var format = options.apply(Decimal.FormatStyle(locale: locale))
            // Compact keeps the locale's compact rounding (`15K`); otherwise no fraction.
            format = options.compact ? format.notation(.compactName) : format.precision(.fractionLength(0))
            return number.formatted(format)
        case "percent":
            guard let number = Self.decimal(value) else { return "—" }
            return number.formatted(percent(options, fallback: 1))
        case "currency":
            guard let number = Self.decimal(value) else { return "—" }
            return currency(number, spec: spec, options: options)
        case "unit":
            guard let number = Self.decimal(value) else { return "—" }
            return unit(number, spec: spec, options: options)
        case "datetime":
            guard let date = Self.instant(value) else { return "—" }
            let zone = spec["timeZone"]?.string.flatMap(TimeZone.init(identifier:)) ?? Self.utc
            let timed = spec["time"]?.bool == true
            return formatter(style: style, withTime: true, timed: timed, zone: zone).string(from: date)
        case "date":
            // A calendar date: drawn at its UTC midnight in UTC, so no zone moves it.
            guard let date = Self.instant("\(value)T00:00:00Z") else { return "—" }
            return formatter(style: style, withTime: false, timed: false, zone: Self.utc).string(from: date)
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

    // MARK: Numbers (kn-dev spec p8/14 R15)

    private func percent(_ options: NumberOptions, fallback: Int) -> Decimal.FormatStyle.Percent {
        var format = options.apply(Decimal.FormatStyle.Percent(locale: locale))
        if let digits = options.fraction(fallback: fallback, floor: 0) { format = format.precision(.fractionLength(digits)) }
        return format
    }

    /// A currency: its code's symbol, narrow symbol, code or name, the accounting form of a
    /// negative, compact notation. With `digits`, at least `minDigits` (else `digits`); with only
    /// `minDigits`, at least that many and the code's own at most.
    private func currency(_ number: Decimal, spec: JSONValue, options: NumberOptions) -> String {
        let code = spec["currency"]?.string ?? ""
        let digits: ClosedRange<Int>? =
            if let most = options.digits { min(options.minDigits ?? most, most) ... most }
            else if let least = options.minDigits { least ... max(least, Self.currencyDigits(code)) }
            else { nil }
        guard Locale.Currency.isoCurrencies.contains(where: { $0.identifier == code }) else {
            // A code Foundation does not know: the number alone.
            var plain = options.apply(Decimal.FormatStyle(locale: locale))
            if options.compact { plain = plain.notation(.compactName) }
            if let digits { plain = plain.precision(.fractionLength(digits)) }
            return number.formatted(plain)
        }
        var format = Decimal.FormatStyle.Currency(code: code, locale: locale)
        if !options.grouping { format = format.grouping(.never) }
        let accounting = spec["accounting"]?.bool == true
        let sign: CurrencyFormatStyleConfiguration.SignDisplayStrategy = switch options.sign {
        case "always": accounting ? .accountingAlways(showZero: true) : .always(showZero: true)
        case "exceptZero": accounting ? .accountingAlways(showZero: false) : .always(showZero: false)
        default: accounting ? .accounting : .automatic
        }
        format = format.sign(strategy: sign)
        switch spec["currencyDisplay"]?.string {
        case "narrowSymbol": format = format.presentation(.narrow)
        case "code": format = format.presentation(.isoCode)
        case "name": format = format.presentation(.fullName)
        default: break
        }
        if options.compact { format = format.notation(.compactName) }
        if let digits { format = format.precision(.fractionLength(digits)) }
        return number.formatted(format)
    }

    /// A code's own fraction digits (2 for EUR, 0 for JPY).
    private static func currencyDigits(_ code: String) -> Int {
        let formatter = NumberFormatter()
        formatter.locale = posix
        formatter.numberStyle = .currency
        formatter.currencyCode = code
        return formatter.maximumFractionDigits
    }

    /// The kind `unit`: one of ECMA-402's simple units (kn-protocol `ui/units.json`), drawn as
    /// given, never converted to the locale's preferred unit. Foundation's own units are a
    /// `Measurement`; `percent` is the percent style; `day`, `week`, `month` and `year`, which
    /// `UnitDuration` lacks, are the calendar's units, and the units below a second `Duration`'s.
    /// An unknown unit: the number alone.
    private func unit(_ number: Decimal, spec: JSONValue, options: NumberOptions) -> String {
        let name = spec["unit"]?.string ?? ""
        let display = spec["unitDisplay"]?.string ?? "short"
        let digits = options.fraction(fallback: 3, floor: 0) ?? 0 ... 3
        if name == "percent" { return (number / 100).formatted(percent(options, fallback: 3)) }
        if let dimension = Self.dimension(name) {
            // The core rounded the value already: a Double keeps its digits here.
            let amount = number.isZero ? 0 : NSDecimalNumber(decimal: number).doubleValue
            let width: Measurement<Dimension>.FormatStyle.UnitWidth =
                switch display { case "narrow": .narrow; case "long": .wide; default: .abbreviated }
            let figures = options.apply(FloatingPointFormatStyle<Double>(locale: locale)).precision(.fractionLength(digits))
            return Measurement(value: amount, unit: dimension)
                .formatted(.measurement(width: width, usage: .asProvided, numberFormatStyle: figures).locale(locale))
        }
        let figures = number.formatted(options.apply(Decimal.FormatStyle(locale: locale)).precision(.fractionLength(digits)))
        if let component = Self.calendarUnit(name) {
            let formatter = DateComponentsFormatter()
            var calendar = Calendar(identifier: .gregorian)
            calendar.locale = locale
            formatter.calendar = calendar
            formatter.allowedUnits = component
            formatter.unitsStyle = switch display { case "narrow": .abbreviated; case "long": .full; default: .short }
            return sampled(number, figures: figures) { count in
                var parts = DateComponents()
                parts.setValue(count, for: Self.calendarComponent(component))
                return formatter.string(from: parts)
            }
        }
        if let (unit, duration) = Self.subsecond(name) {
            // `UnitDuration` has no long names below a second; `Duration`'s style has them.
            let width: Duration.UnitsFormatStyle.UnitWidth =
                switch display { case "narrow": .narrow; case "long": .wide; default: .abbreviated }
            var style = Duration.UnitsFormatStyle(allowedUnits: [unit], width: width)
            style.locale = locale
            return sampled(number, figures: figures) { duration($0).formatted(style) }
        }
        return figures
    }

    /// A unit's text drawn by a formatter that takes whole counts only: it draws a whole count of
    /// the value's own plural category, whose figures become `figures` (the spec's digits, sign
    /// and grouping).
    private func sampled(_ number: Decimal, figures: String, draw: (Int) -> String?) -> String {
        let category = plural(n: NSDecimalNumber(decimal: number).stringValue)
        let sample = [0, 1, 2, 3, 4, 5, 6, 7, 10, 11, 21, 100, 1_000_000].first { plural(n: String($0)) == category } ?? 5
        guard let drawn = draw(sample) else { return figures }
        guard let range = drawn.range(of: Decimal(sample).formatted(Decimal.FormatStyle(locale: locale))) else { return figures }
        return drawn.replacingCharacters(in: range, with: figures)
    }

    private static func calendarUnit(_ name: String) -> NSCalendar.Unit? {
        switch name {
        case "day": .day
        case "week": .weekOfMonth
        case "month": .month
        case "year": .year
        default: nil
        }
    }

    private static func calendarComponent(_ unit: NSCalendar.Unit) -> Calendar.Component {
        switch unit {
        case .day: .day
        case .weekOfMonth: .weekOfMonth
        case .month: .month
        default: .year
        }
    }

    private static func subsecond(_ name: String) -> (Duration.UnitsFormatStyle.Unit, (Int) -> Duration)? {
        switch name {
        case "millisecond": (.milliseconds, { .milliseconds($0) })
        case "microsecond": (.microseconds, { .microseconds($0) })
        case "nanosecond": (.nanoseconds, { .nanoseconds($0) })
        default: nil
        }
    }

    /// Foundation's unit for an ECMA-402 simple unit name.
    private static func dimension(_ name: String) -> Dimension? {
        switch name {
        case "acre": UnitArea.acres
        case "hectare": UnitArea.hectares
        case "bit": UnitInformationStorage.bits
        case "byte": UnitInformationStorage.bytes
        case "kilobit": UnitInformationStorage.kilobits
        case "kilobyte": UnitInformationStorage.kilobytes
        case "megabit": UnitInformationStorage.megabits
        case "megabyte": UnitInformationStorage.megabytes
        case "gigabit": UnitInformationStorage.gigabits
        case "gigabyte": UnitInformationStorage.gigabytes
        case "terabit": UnitInformationStorage.terabits
        case "terabyte": UnitInformationStorage.terabytes
        case "petabyte": UnitInformationStorage.petabytes
        case "celsius": UnitTemperature.celsius
        case "fahrenheit": UnitTemperature.fahrenheit
        case "centimeter": UnitLength.centimeters
        case "foot": UnitLength.feet
        case "inch": UnitLength.inches
        case "kilometer": UnitLength.kilometers
        case "meter": UnitLength.meters
        case "mile": UnitLength.miles
        case "mile-scandinavian": UnitLength.scandinavianMiles
        case "millimeter": UnitLength.millimeters
        case "yard": UnitLength.yards
        case "degree": UnitAngle.degrees
        case "fluid-ounce": UnitVolume.fluidOunces
        case "gallon": UnitVolume.gallons
        case "liter": UnitVolume.liters
        case "milliliter": UnitVolume.milliliters
        case "gram": UnitMass.grams
        case "kilogram": UnitMass.kilograms
        case "ounce": UnitMass.ounces
        case "pound": UnitMass.pounds
        case "stone": UnitMass.stones
        case "hour": UnitDuration.hours
        case "minute": UnitDuration.minutes
        case "second": UnitDuration.seconds
        default: nil
        }
    }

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
    /// picks for the web's options, so both hosts draw a style alike. `timed` adds hours and
    /// minutes to a style that has none (kn-dev spec p8/45 R17).
    private func formatter(style: String?, withTime: Bool, timed: Bool, zone: TimeZone) -> DateFormatter {
        let key = "\(style ?? "")|\(withTime)|\(timed)|\(zone.identifier)"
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
            case "monthDay":
                formatter.setLocalizedDateFormatFromTemplate(timed ? "MMMdjmm" : "MMMd")
                if timed { formatter.dateFormat = Self.numericHour(Self.plainGlue(formatter.dateFormat)) }
            case "monthYear": formatter.setLocalizedDateFormatFromTemplate("MMMMy")
            case "year": formatter.setLocalizedDateFormatFromTemplate("y")
            case "weekday": formatter.setLocalizedDateFormatFromTemplate("EEE")
            case "short", "long", "full":
                formatter.dateStyle = switch style { case "short": .short; case "long": .long; default: .full }
                formatter.timeStyle = timed ? .short : .none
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

/// A format spec's number members (kn-dev spec p8/14 R15), each sent only when the value format
/// says so; the same reading as the web's `Intl` options, so both hosts draw a vector alike.
struct NumberOptions {
    let digits: Int?
    let minDigits: Int?
    let compact: Bool
    let grouping: Bool
    /// `auto`, `always`, `exceptZero` or `negative`.
    let sign: String?

    init(_ spec: JSONValue) {
        digits = Self.count(spec["digits"])
        minDigits = Self.count(spec["minDigits"])
        compact = spec["notation"]?.string == "compact"
        grouping = spec["grouping"]?.bool != false
        sign = spec["signDisplay"]?.string
    }

    private static func count(_ value: JSONValue?) -> Int? {
        value?.number.flatMap { $0.rounded() == $0 && $0 >= 0 && $0 <= 20 ? Int($0) : nil }
    }

    /// Fraction digits: at most `digits` (else `fallback`), at least `minDigits` (else `floor`).
    /// With compact notation and no `digits`, none: the locale's compact rounding (`1.2M`).
    func fraction(fallback: Int, floor: Int) -> ClosedRange<Int>? {
        if compact, digits == nil { return minDigits.map { $0 ... $0 } }
        let least = minDigits ?? floor
        return least ... max(digits ?? fallback, least)
    }

    /// `negative` is Foundation's automatic sign: the core sends no negative zero.
    var signStrategy: NumberFormatStyleConfiguration.SignDisplayStrategy {
        switch sign {
        case "always": .always(includingZero: true)
        case "exceptZero": .always(includingZero: false)
        default: .automatic
        }
    }

    func apply(_ format: Decimal.FormatStyle) -> Decimal.FormatStyle {
        let signed = format.sign(strategy: signStrategy)
        return grouping ? signed : signed.grouping(.never)
    }

    func apply(_ format: Decimal.FormatStyle.Percent) -> Decimal.FormatStyle.Percent {
        let signed = format.sign(strategy: signStrategy)
        return grouping ? signed : signed.grouping(.never)
    }

    func apply(_ format: FloatingPointFormatStyle<Double>) -> FloatingPointFormatStyle<Double> {
        let signed = format.sign(strategy: signStrategy)
        return grouping ? signed : signed.grouping(.never)
    }
}
