// The app (kn-dev spec p8/02 R2, R6): one SwiftUI `App` for iPhone, iPad and Mac. Wiring is
// explicit here: the device state, the feedback centre and the app model are built in `init`,
// with no reflection or dynamic lookup. The core session factory and the component registry's
// views join this wiring with kn-ui-core (W3); sign-in joins with native auth (W7).
import KeltaKit
import SwiftUI

@main
struct KeltaApp: App {
    @State private var model: AppModel
    @State private var toasts: ToastCenter

    init() {
        let defaults = UserDefaults.standard
        let state = DeviceState(defaults: defaults)
        _model = State(initialValue: AppModel(device: state, app: .current()))
        _toasts = State(initialValue: ToastCenter())
    }

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .environment(toasts)
                .environment(\.keltaTheme, model.theme)
                .preferredColorScheme(model.themeMode.colorScheme)
        }
        .commands {
            // View → the theme mode (R39), the same choice as `shell.theme-mode`.
            CommandGroup(after: .toolbar) {
                ThemeModePicker(model: model)
            }
        }
    }
}
