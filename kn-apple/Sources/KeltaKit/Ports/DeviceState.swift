// Device-only state (kn-dev spec p8/02 R22, R47): the last workspace and the theme mode, so the
// app shell starts offline before any sign-in. User preferences roam through the user settings
// (`/api/me/setting-values`, the core's), never here, and no record data is ever stored here.
import Foundation

/// The closed set of device-only keys. A new key is a change to this enum, so a scan of the
/// suite (`UserPrefsTests › no record data in UserDefaults`) knows every key that may exist.
public enum DeviceKey: String, CaseIterable, Sendable {
    case lastWorkspace = "kn.device.last-workspace"
    case themeMode = "kn.device.theme-mode"
}

/// The app's own `UserDefaults` suite, read and written only through `DeviceKey`.
public final class DeviceState: @unchecked Sendable {
    private let defaults: UserDefaults

    /// - Parameter defaults: the app's suite; a test passes its own.
    public init(defaults: UserDefaults) {
        self.defaults = defaults
    }

    public var lastWorkspace: WorkspaceURL? {
        get { defaults.string(forKey: DeviceKey.lastWorkspace.rawValue).flatMap { try? WorkspaceURL.parse($0) } }
        set { defaults.set(newValue?.description, forKey: DeviceKey.lastWorkspace.rawValue) }
    }

    public var themeMode: ThemeMode {
        get { defaults.string(forKey: DeviceKey.themeMode.rawValue).flatMap(ThemeMode.init(rawValue:)) ?? .system }
        set { defaults.set(newValue.rawValue, forKey: DeviceKey.themeMode.rawValue) }
    }

    /// Every key the suite holds that this app wrote (the `kn.` prefix).
    public func storedKeys() -> [String] {
        defaults.dictionaryRepresentation().keys.filter { $0.hasPrefix("kn.") }.sorted()
    }
}
