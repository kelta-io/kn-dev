// The accessibility snapshot (kn-dev spec p8/02 R34, R60): what the render conformance asserts per
// node, instead of pixels. A snapshot is the tree of accessibility elements a view exposes: its
// identifier, label, value, traits and children, in reading order.
//
// Two readers fill the same `AccessibilityNode`, so one expected snapshot holds on every Apple
// platform:
// - in process on macOS (`AccessibilitySnapshot.of`, below): a mounted SwiftUI view read through
//   AppKit's `NSAccessibility`, fast enough for a unit test per render fixture;
// - through XCUITest on iOS, iPadOS and macOS (`KeltaUITests/XCUISnapshot.swift`): iOS builds a
//   SwiftUI view's accessibility elements only for an assistive client or UI automation, and a
//   unit test is neither, so on iOS the snapshot is read from the running app.
// Neither knows the render tree: the core's render fixtures (W3) feed them later.
import SwiftUI
#if os(macOS)
import ApplicationServices
#endif

/// The traits a snapshot names: the same words on macOS and iOS.
public enum AccessibilityTrait: String, Codable, Sendable, CaseIterable, Comparable {
    case button, header, image, link, selected, staticText, textField, toggle, adjustable, notEnabled

    public static func < (lhs: Self, rhs: Self) -> Bool { lhs.rawValue < rhs.rawValue }
}

/// One accessibility element and its children, in reading order.
public struct AccessibilityNode: Codable, Equatable, Sendable, CustomStringConvertible {
    public var identifier: String?
    public var label: String?
    public var value: String?
    public var traits: [AccessibilityTrait]
    public var children: [AccessibilityNode]

    public init(identifier: String? = nil, label: String? = nil, value: String? = nil, traits: [AccessibilityTrait] = [], children: [AccessibilityNode] = []) {
        self.identifier = identifier
        self.label = label
        self.value = value
        // A heading is static text on iOS and not on macOS: the snapshot names it a header only.
        let unique = Set(traits)
        self.traits = (unique.contains(.header) ? unique.subtracting([.staticText]) : unique).sorted()
        self.children = children
    }

    /// The first node, depth first, whose identifier is `id`.
    public func find(_ id: String) -> AccessibilityNode? {
        if identifier == id { return self }
        for child in children {
            if let hit = child.find(id) { return hit }
        }
        return nil
    }

    /// Every node, depth first.
    public var flattened: [AccessibilityNode] { [self] + children.flatMap(\.flattened) }

    public var description: String { lines(indent: 0).joined(separator: "\n") }

    private func lines(indent: Int) -> [String] {
        var parts: [String] = []
        if let identifier { parts.append("#\(identifier)") }
        if let label { parts.append("label=\(label.debugDescription)") }
        if let value { parts.append("value=\(value.debugDescription)") }
        if !traits.isEmpty { parts.append("[\(traits.map(\.rawValue).joined(separator: ","))]") }
        let me = String(repeating: "  ", count: indent) + (parts.isEmpty ? "(group)" : parts.joined(separator: " "))
        return [me] + children.flatMap { $0.lines(indent: indent + 1) }
    }
}

#if os(macOS)
/// Mounts a view and reads its accessibility tree (macOS, in process).
@MainActor
public enum AccessibilitySnapshot {
    /// The snapshot of `view` drawn at `size`: a root group whose children are the view's elements.
    /// Groups with no identifier, label, value or trait are folded into their parent, so the
    /// snapshot does not depend on how SwiftUI nests its internal containers.
    public static func of<V: View>(_ view: V, size: CGSize = CGSize(width: 390, height: 844)) -> AccessibilityNode {
        let host = NSHostingView(rootView: view)
        host.frame = CGRect(origin: .zero, size: size)
        let window = NSWindow(contentRect: host.frame, styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        window.orderFrontRegardless()
        wakeAccessibility()
        host.layoutSubtreeIfNeeded()
        host.display()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        let children = (host.accessibilityChildren() ?? []).flatMap { read($0) }
        window.orderOut(nil)
        window.contentView = nil
        return AccessibilityNode(children: children)
    }

    /// SwiftUI on macOS builds its accessibility elements only once an assistive client has asked
    /// the app anything, as VoiceOver or Accessibility Inspector would. One read of the process's
    /// own application element (public `AXUIElement` API, no permission needed for one's own
    /// process) is that request; without it a hosted view exposes no children.
    private static func wakeAccessibility() {
        let app = NSApplication.shared
        if !app.isRunning, app.activationPolicy() == .prohibited {
            app.setActivationPolicy(.accessory)
            app.finishLaunching()
        }
        var role: CFTypeRef?
        _ = AXUIElementCopyAttributeValue(AXUIElementCreateApplication(getpid()), kAXRoleAttribute as CFString, &role)
    }

    /// SwiftUI's elements are `NSObject`s that answer the `NSAccessibility` getters without
    /// declaring the protocol, so each value is read by its getter's name.
    private static func get(_ object: NSObject, _ key: String) -> Any? {
        let getter = key.hasPrefix("accessibility") ? key : "isAccessibility" + key.dropFirst("accessibility".count)
        guard object.responds(to: Selector(getter)) else { return nil }
        return object.value(forKey: key)
    }

    private static func read(_ any: Any) -> [AccessibilityNode] {
        guard let object = any as? NSObject else { return [] }
        let children = ((get(object, "accessibilityChildren") as? [Any]) ?? []).flatMap { read($0) }
        let identifier = nonEmpty(get(object, "accessibilityIdentifier") as? String)
        let role = (get(object, "accessibilityRole") as? String).map(NSAccessibility.Role.init(rawValue:))
        let subrole = (get(object, "accessibilitySubrole") as? String).map(NSAccessibility.Subrole.init(rawValue:))
        var all = traits(role: role, subrole: subrole)
        // A static text's label is its value on macOS; a snapshot names it the label, as iOS does.
        var label = stringValue(get(object, "accessibilityLabel"))
        var value = stringValue(get(object, "accessibilityValue"))
        if role == .staticText, label == nil {
            label = value
            value = nil
        }
        if object.responds(to: #selector(NSAccessibilityProtocol.isAccessibilitySelected)), (object.value(forKey: "accessibilitySelected") as? Bool) == true {
            all.append(.selected)
        }
        if role == .button, object.responds(to: #selector(NSAccessibilityProtocol.isAccessibilityEnabled)), (object.value(forKey: "accessibilityEnabled") as? Bool) == false {
            all.append(.notEnabled)
        }
        if identifier == nil, label == nil, value == nil, all.isEmpty { return children }
        return [AccessibilityNode(identifier: identifier, label: label, value: value, traits: all, children: children)]
    }

    private static func traits(role: NSAccessibility.Role?, subrole: NSAccessibility.Subrole?) -> [AccessibilityTrait] {
        switch role {
        case .button?, .popUpButton?, .menuButton?: return [.button]
        case .link?: return [.link]
        case .image?: return [.image]
        case .staticText?: return [.staticText]
        case .textField?, .textArea?: return [.textField]
        case .checkBox?: return [.toggle]
        case .slider?, .incrementor?: return [.adjustable]
        case NSAccessibility.Role(rawValue: "AXHeading")?: return [.header]
        default: return []
        }
    }

    private static func stringValue(_ value: Any?) -> String? {
        switch value {
        case let text as String: return nonEmpty(text)
        case let attributed as NSAttributedString: return nonEmpty(attributed.string)
        case let number as NSNumber: return number.stringValue
        default: return nil
        }
    }

    private static func nonEmpty(_ text: String?) -> String? {
        guard let text, !text.isEmpty else { return nil }
        return text
    }
}
#endif
