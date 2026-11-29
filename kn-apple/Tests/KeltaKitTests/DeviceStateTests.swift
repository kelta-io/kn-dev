import Foundation
import Testing
@testable import KeltaKit

/// Spec p8/02 R22, R47: only the closed device keys are stored, and no record data.
struct DeviceStateTests {
    func suite() -> UserDefaults {
        let name = "kn.test.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: name)!
        defaults.removePersistentDomain(forName: name)
        return defaults
    }

    @Test func keepsTheLastWorkspaceAndTheMode() throws {
        let state = DeviceState(defaults: suite())
        #expect(state.lastWorkspace == nil)
        #expect(state.themeMode == .system)
        state.lastWorkspace = try WorkspaceURL.parse("https://kelta.example/acme")
        state.themeMode = .dark
        #expect(state.lastWorkspace?.description == "https://kelta.example/acme")
        #expect(state.themeMode == .dark)
    }

    @Test func storesOnlyTheDeviceKeys() throws {
        let state = DeviceState(defaults: suite())
        state.lastWorkspace = try WorkspaceURL.parse("https://kelta.example/acme")
        state.themeMode = .light
        #expect(Set(state.storedKeys()).isSubset(of: Set(DeviceKey.allCases.map(\.rawValue))))
    }
}
