// The core's wire values (kn-dev spec p8/02 R9–R11): the binding passes `render-tree.v1`,
// `render-patch.v1`, `core-input.v1` and `core-effect.v1` documents as JSON text, and this is the
// one place that reads and writes them (R63). A value is carried as it came: the renderer reads a
// node's props, model and accessibility, and decides nothing from them.
import Foundation

/// A JSON value. Numbers are doubles: the core sends decimals as text, so no count or amount
/// needs more than a double holds exactly.
public enum JSONValue: Sendable, Hashable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([JSONValue])
    case object([String: JSONValue])

    public enum WireError: Error, Equatable {
        case notJSON
    }

    /// Parses one JSON document.
    public static func parse(_ text: String) throws -> JSONValue {
        guard let data = text.data(using: .utf8),
              let any = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed])
        else { throw WireError.notJSON }
        return JSONValue(any)
    }

    /// Parses one JSON document's bytes (an answer's body).
    public static func parse(data: Data) throws -> JSONValue {
        guard let any = try? JSONSerialization.jsonObject(with: data, options: [.fragmentsAllowed]) else {
            throw WireError.notJSON
        }
        return JSONValue(any)
    }

    /// The value as JSON bytes (a request's body).
    public var data: Data { Data(text.utf8) }

    init(_ any: Any) {
        switch any {
        case is NSNull:
            self = .null
        case let number as NSNumber:
            // `JSONSerialization` gives a boolean as an `NSNumber` of the `__NSCFBoolean` class.
            if CFGetTypeID(number) == CFBooleanGetTypeID() {
                self = .bool(number.boolValue)
            } else {
                self = .number(number.doubleValue)
            }
        case let text as String:
            self = .string(text)
        case let list as [Any]:
            self = .array(list.map(JSONValue.init))
        case let map as [String: Any]:
            self = .object(map.mapValues(JSONValue.init))
        default:
            self = .null
        }
    }

    var foundation: Any {
        switch self {
        case .null: return NSNull()
        case .bool(let value): return NSNumber(value: value)
        case .number(let value):
            if value.rounded() == value, abs(value) < 9_007_199_254_740_992 { return NSNumber(value: Int64(value)) }
            return NSNumber(value: value)
        case .string(let value): return value
        case .array(let list): return list.map(\.foundation)
        case .object(let map): return map.mapValues(\.foundation)
        }
    }

    /// The value as compact JSON text, keys sorted, for the core.
    public var text: String {
        let data = (try? JSONSerialization.data(
            withJSONObject: foundation,
            options: [.fragmentsAllowed, .sortedKeys, .withoutEscapingSlashes]
        )) ?? Data("null".utf8)
        return String(decoding: data, as: UTF8.self)
    }

    public subscript(key: String) -> JSONValue? {
        if case .object(let map) = self { return map[key] }
        return nil
    }

    public subscript(index: Int) -> JSONValue? {
        if case .array(let list) = self, list.indices.contains(index) { return list[index] }
        return nil
    }

    public var string: String? {
        if case .string(let value) = self { return value }
        return nil
    }

    public var bool: Bool? {
        if case .bool(let value) = self { return value }
        return nil
    }

    public var number: Double? {
        if case .number(let value) = self { return value }
        return nil
    }

    public var array: [JSONValue]? {
        if case .array(let value) = self { return value }
        return nil
    }

    public var object: [String: JSONValue]? {
        if case .object(let value) = self { return value }
        return nil
    }

    public var isNull: Bool { self == .null }
}

extension JSONValue: ExpressibleByStringLiteral, ExpressibleByBooleanLiteral, ExpressibleByNilLiteral,
    ExpressibleByArrayLiteral, ExpressibleByDictionaryLiteral, ExpressibleByIntegerLiteral
{
    public init(stringLiteral value: String) { self = .string(value) }
    public init(booleanLiteral value: Bool) { self = .bool(value) }
    public init(nilLiteral: ()) { self = .null }
    public init(arrayLiteral elements: JSONValue...) { self = .array(elements) }
    public init(integerLiteral value: Int) { self = .number(Double(value)) }
    public init(dictionaryLiteral elements: (String, JSONValue)...) {
        self = .object(Dictionary(elements, uniquingKeysWith: { _, last in last }))
    }
}
