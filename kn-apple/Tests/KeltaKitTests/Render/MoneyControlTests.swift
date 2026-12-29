import Foundation
import SwiftUI
import Testing
@testable import KeltaKit

/// Kn-dev spec p10/03 R33 on the apple renderer: a money control offers the core's currencies and
/// keeps the amount to the picked one's digits.
@MainActor
struct MoneyControlTests {
    private func json(_ text: String) throws -> JSONValue {
        try JSONValue.parse(data: Data(text.utf8))
    }

    @Test func offersTheCoresCurrencies() throws {
        let money = try json(#"{"fixed":false,"editable":true,"amount":null,"currencies":[{"code":"EUR","exponent":2},{"code":"JPY","exponent":0}]}"#)
        #expect(MoneyControl.codes(money, picked: "") == ["EUR", "JPY"])
        #expect(MoneyControl.codes(money, picked: "JPY") == ["EUR", "JPY"])
        // A stored currency that is no longer offered stays shown.
        #expect(MoneyControl.codes(money, picked: "DEM") == ["EUR", "JPY", "DEM"])
        #expect(MoneyControl.value("12.5", "EUR") == ["amount": "12.5", "currency": "EUR"])
    }

    @Test func refusesADigitBeyondTheExponent() {
        #expect(MoneyControl.fits("12.50", digits: 2))
        #expect(!MoneyControl.fits("12.505", digits: 2))
        #expect(MoneyControl.fits("1200", digits: 0))
        #expect(!MoneyControl.fits("1200.", digits: 0))
        #expect(MoneyControl.fits("1.2345", digits: nil))
    }

    #if os(macOS)
    @Test func drawsAnAmountAndACurrency() throws {
        let copy = RenderSession(store: TreeStore(session: "s")) { _, _, _ in }.copy
        for fixed in [true, false] {
            let control = try json("""
            {"field":"price","label":"Price","renderer":"money","value":{"amount":"12.50","currency":"EUR"},"error":null,
             "required":false,"help":null,"disabled":false,"money":{"fixed":\(fixed),"editable":\(!fixed),"code":"EUR",
             "amount":{"step":"0.01","digits":2},"currencies":[{"code":"EUR","exponent":2}]}}
            """)
            let snapshot = AccessibilitySnapshot.of(FieldControl(control: control, copy: copy) { _, _ in })
            let ids = snapshot.flattened.compactMap(\.identifier)
            #expect(ids.contains("field-price"), "\(snapshot)")
            #expect(ids.contains("field-price-currency"), "\(snapshot)")
        }
    }
    #endif
}
