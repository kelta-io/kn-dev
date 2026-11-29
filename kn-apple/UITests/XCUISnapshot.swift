// The accessibility snapshot through XCUITest (kn-dev spec p8/02 R34, R60): the running app's
// elements as the same `AccessibilityNode` the macOS in-process reader builds, on iOS, iPadOS and
// macOS. Element types reduce to the shared trait vocabulary; containers with no identifier,
// label or value fold into their parent, as the in-process reader folds SwiftUI's groups.
import KeltaKit
import XCTest

@MainActor
extension AccessibilityNode {
    /// The snapshot of `element` and everything under it.
    static func of(_ element: XCUIElement) throws -> AccessibilityNode {
        let root = try element.snapshot()
        return AccessibilityNode(children: root.children.flatMap(read))
    }

    private static func read(_ snapshot: any XCUIElementSnapshot) -> [AccessibilityNode] {
        let children = snapshot.children.flatMap(read)
        let identifier = nonEmpty(snapshot.identifier)
        let label = nonEmpty(snapshot.label)
        let value = (snapshot.value as? String).flatMap(nonEmpty) ?? (snapshot.value as? NSNumber)?.stringValue
        var traits = traits(of: snapshot.elementType)
        if snapshot.isSelected { traits.append(.selected) }
        if !snapshot.isEnabled, snapshot.elementType == .button { traits.append(.notEnabled) }
        if identifier == nil, label == nil, value == nil, traits.isEmpty { return children }
        return [AccessibilityNode(identifier: identifier, label: label, value: value, traits: traits, children: children)]
    }

    private static func traits(of type: XCUIElement.ElementType) -> [AccessibilityTrait] {
        switch type {
        case .button, .menuButton, .popUpButton: [.button]
        case .link: [.link]
        case .image, .icon: [.image]
        case .staticText: [.staticText]
        case .textField, .secureTextField, .searchField, .textView: [.textField]
        case .switch, .toggle, .checkBox: [.toggle]
        case .slider, .stepper, .incrementArrow, .decrementArrow: [.adjustable]
        default: []
        }
    }

    private static func nonEmpty(_ text: String) -> String? { text.isEmpty ? nil : text }
}
