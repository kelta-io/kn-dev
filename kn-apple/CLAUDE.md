# kn-apple — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev. Read it first: git, CI and releases
are there. This file adds what is specific to `kn-apple/`, the **apple renderer**: one SwiftUI app
for iPhone, iPad and Mac (native macOS, not Catalyst), user-facing only. Spec:
[`specs/p8/02-renderer-apple.md`](../specs/p8/02-renderer-apple.md); the portability contract is
[`specs/ops/ui-portability.md`](../specs/ops/ui-portability.md).

**Security path** (rule 10): all of `kn-apple/`. The HTTP port decides which origins receive the
bearer token (R20), the app will hold the session's tokens (R21), and it will host the one WebView
(R46). Every PR here waits for Craig's review.

## What is built, and what waits

The renderer draws a **render tree** that the shared Rust UI core (`kn-ui-core`, plan W3) hands it.
The core has no spec or crate yet, and native sign-in (`p8/xx-native-auth`, W7) has none either.
So this directory holds only what stands without them:

- the host ports as Swift protocols, with the HTTP port implemented;
- the theme on SwiftUI and the size class;
- the workspace URL and the shell-config probe;
- an empty component registry and the generated manifest;
- the accessibility snapshot;
- the app's first screen.

**Never add a Swift copy of the core's logic** (R8): no binding, `visible` rule, formula, tree
model, chart series, date range or format in Swift. If a control needs one, it waits for the core.
**Never claim a key for `apple`** (a descriptor's `renderers`) before its Swift view draws it from
the render tree, with its render fixture (R16).

## Package map

| Path | Owns |
|---|---|
| `Package.swift` | The Swift package **KeltaKit**: the library `KeltaKit`, the tool `kn-apple-manifest`, the tests `KeltaKitTests`. iOS and macOS 26, Swift 6 language mode. `KeltaCore` (uniffi bindings over `KnUiCore.xcframework`, R4) joins with the core. |
| `Sources/KeltaKit/Ports/` | The host ports (§2.D). `HttpPort.swift` (R20) is `WorkspaceHttp`: one ephemeral `URLSession` per workspace, its own origin only (`Origin`), the core's timeout enforced, bearer from `AuthPort`, JSON:API `Accept` unless the core names one, `Accept-Language`, a `User-Agent` of app, version and OS, no cookie or URL cache; `upload` is one `PUT` to a presigned link on `https` in the allowed origins, with only its listed headers. `AuthPort.swift` (R21) is the protocol native sign-in implements. `HostPorts.swift` covers Navigate, External, Confirm, Clock, Files and Theme (`RouteRef`, `PickedFile.describe` reads the size before the bytes). `DeviceState.swift` (R22, R47) holds the closed `DeviceKey`s only: the last workspace and the theme mode. |
| `Sources/KeltaKit/Theme/` | `ui-theme-tokens.v1` on SwiftUI (R30, R32, R33): `AppleTheme` (both modes complete, as the core will hand it), `ColorToken`, `RGB` (lower-case `#rrggbb` only), `TokenMap`, `ThemeScale`, `ChartPalette`; `ThemeColor` is a `ShapeStyle` resolved against the environment's colour scheme, so a mode switch needs no new theme, with the system's colours before any theme; `ThemeTypography` and `.themeText(_:)` map size steps to text styles that grow with Dynamic Type. |
| `Sources/KeltaKit/Layout/SizeClass.swift` | `ContainerSizeClass(width:)`: compact under 600, medium to 839, expanded from 840 (R37); `.onContainerSizeClassChange` measures a column with `onGeometryChange`. Never `horizontalSizeClass`. |
| `Sources/KeltaKit/Workspace/WorkspaceURL.swift` | `@kn/sdk`'s `parseBaseUrl` rule (R57); `http` on loopback only in Debug builds (R20). |
| `Sources/KeltaKit/Wire/` | The host's own wire formats, read before any session: `ShellConfig` and `WorkspaceProbe` (R57: the issuer must be `https`). The only place `JSONDecoder` may appear (R63). |
| `Sources/KeltaKit/Registry/ComponentRegistry.swift` | `ComponentRegistry.entries` (empty until the core, R14), `MenuActionTable.implemented` (`shell.theme-mode`, R17), `RendererManifest` and its canonical JSON. |
| `Sources/KeltaKit/Feedback/Toast.swift` | `ToastCenter` (R29): announced at the severity's priority, 4 s or 8 s for an error. |
| `Sources/KeltaKit/Accessibility/` | `AccessibilityNode` (identifier, label, value, traits, children) and, on macOS, `AccessibilitySnapshot.of(view)`, the in-process reader (R60). |
| `Sources/kn-apple-manifest/` | `swift run kn-apple-manifest [--check] [path]` writes or checks `catalog/renderer-apple.json`. |
| `catalog/renderer-apple.json` | `renderer-manifest.v1` for `apple`; `scripts/ui_portability.py` holds claims to it (R14, R16). |
| `Kelta.xcodeproj` | The app `Kelta` (iOS, iPadOS and macOS in one target) and `KeltaUITests`, both on folder-synchronized groups (`App/`, `UITests/`): adding a file does not edit the project file. Shared scheme `Kelta`. |
| `App/` | `KeltaApp` (explicit wiring, R6), `AppModel`, `RootView` (the workspace screen, R57; the theme mode menu and the View-menu picker), `Localizable.xcstrings` (the app's own strings, keyed like the web's `shell.*`, R36; the app-only ones `shell.native.*`). |
| `UITests/` | XCUITest: `LaunchTests`, `SnapshotTests`, and `XCUISnapshot.swift`, the XCUITest reader of `AccessibilityNode` (iOS builds a SwiftUI view's elements only for an assistive client or UI automation, so the in-process reader is macOS only). |
| `Config/` | `Base`, `Debug`, `Release` xcconfigs with `$(KN_*)` variables only (R55): `KN_BUNDLE_ID`, `KN_DEVELOPMENT_TEAM`, `KN_APP_NAME`. A signed local build sets them in the untracked `Config/Local.xcconfig` (`Local.xcconfig.example`). `Kelta.entitlements`: the Mac sandbox. |
| `.xcode-version` | The pinned Xcode (R5), for CI: the `Apple` job runs on GitHub's `xcode-27` image, selects `/Applications/Xcode_<version>.app` and fails when the image lacks it (no fallback). Bump it with the image: the image's README lists its Xcodes. A local build uses whatever Xcode is selected; nothing checks the pin locally, and an Xcode older than 27 may fail to build. |
| `.swiftlint.yml` | R63's rules for editors; CI enforces them with `scripts/apple_hygiene.py`. |

## Commands

From `kn-apple/` (Xcode at `.xcode-version`):

```bash
swift test                                   # KeltaKitTests on macOS
swift run kn-apple-manifest                  # rewrite catalog/renderer-apple.json
swift run kn-apple-manifest --check catalog/renderer-apple.json
xcodebuild -project Kelta.xcodeproj -scheme Kelta -destination 'platform=macOS' \
  KN_BUNDLE_ID=test.kn-apple.unsigned build
xcodebuild -project Kelta.xcodeproj -scheme Kelta -destination 'platform=iOS Simulator,name=iPhone 17' \
  KN_BUNDLE_ID=test.kn-apple.unsigned test   # KeltaUITests
```

KeltaKitTests on an iOS simulator: the project shadows the package's own scheme, so open the
package alone. Create `.swiftpm/xcode/package.xcworkspace/contents.xcworkspacedata` (a workspace
whose one `FileRef` is `self:`), then run `xcodebuild -workspace .swiftpm/xcode/package.xcworkspace
-scheme KeltaKit-Package -destination … test`. The `Apple` CI job does this.

macOS UI tests need automation mode, which asks for an administrator's password the first time
(`automationmodetool`). CI enables it without authentication; on a developer's Mac, run them from
Xcode once to grant it.

From the kn-dev root: `python3 scripts/apple_hygiene.py` and `python3 scripts/ui_portability.py`.

## CI

The `Apple` job ([`.claude/docs/ci.md`](../.claude/docs/ci.md)) runs on GitHub's hosted `xcode-27`
runner (Xcode 27; `macos-26` has Xcode 26 only) when `kn-apple/**`, `kn-protocol/ui/**`, `kn-protocol/schemas/ui/**` or the catalog's
descriptors change. Guards run `scripts/apple_hygiene.py` on every PR.

## Docs

[`.claude/docs/architecture.md`](.claude/docs/architecture.md): how the host, the ports and the
future core fit, and what each later slice adds.
