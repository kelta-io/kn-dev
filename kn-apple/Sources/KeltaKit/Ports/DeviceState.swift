// Device-only state (kn-dev spec p8/02 R22, R47, R54): the last workspace, the theme mode and the push registrations, so the
// app shell starts offline before any sign-in, and the install marker (p8/03 R33). User preferences roam through the user settings
// (`/api/me/setting-values`, the core's), never here, and no record data is ever stored here.
import Foundation

/// The closed set of device-only keys. A new key is a change to this enum, so a scan of the
/// suite (`UserPrefsTests › no record data in UserDefaults`) knows every key that may exist.
public enum DeviceKey: String, CaseIterable, Sendable {
    case lastWorkspace = "kn.device.last-workspace"
    case themeMode = "kn.device.theme-mode"
    /// Set at the first launch after an install, once the keychain was wiped (p8/03 R33).
    case installMarker = "kn.device.install-marker"
    /// Each workspace's push registration (p8/02 R54): the registry row's id, a digest of the
    /// token and when it was sent. Never the token itself, never record data.
    case pushDevices = "kn.device.push-devices"
    /// Set once the push explanation was shown, after the first sign-in (R54).
    case pushAsked = "kn.device.push-asked"
}

/// The app's own `UserDefaults` suite, read and written only through `DeviceKey`.
public final class DeviceState: @unchecked Sendable {
    let defaults: UserDefaults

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

    /// Whether this install already wiped the keychain's leftovers (p8/03 R33).
    public var installed: Bool {
        get { defaults.bool(forKey: DeviceKey.installMarker.rawValue) }
        set { defaults.set(newValue, forKey: DeviceKey.installMarker.rawValue) }
    }

    /// Whether the push explanation was already shown on this device (R54).
    public var pushAsked: Bool {
        get { defaults.bool(forKey: DeviceKey.pushAsked.rawValue) }
        set { defaults.set(newValue, forKey: DeviceKey.pushAsked.rawValue) }
    }

    /// Every key the suite holds that this app wrote (the `kn.` prefix).
    public func storedKeys() -> [String] {
        defaults.dictionaryRepresentation().keys.filter { $0.hasPrefix("kn.") }.sorted()
    }
}
