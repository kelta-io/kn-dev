# kn-apple — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev. Read it first: git, CI and releases
are there. This file adds what is specific to `kn-apple/`, the **apple renderer**: one SwiftUI app
for iPhone, iPad and Mac (native macOS, not Catalyst), user-facing only, and its watch companion
`KeltaWatch` (spec §2.W). Spec:
[`specs/p8/02-renderer-apple.md`](../specs/p8/02-renderer-apple.md); the portability contract is
[`specs/ops/ui-portability.md`](../specs/ops/ui-portability.md).

**Security path** (rule 10): all of `kn-apple/`. The HTTP port decides which origins receive the
bearer token (R20), the app will hold the session's tokens (R21), and it will host the one WebView
(R46). Every PR here waits for Craig's review.

## What is built, and what waits

The renderer draws a **render tree** that the shared Rust UI core (`kn-ui-core`, plan W3) hands it.
The core (spec p2/46) is wired in through uniffi (`KeltaCore`, PR 1b), and native sign-in
(spec p8/03) is built. So this directory holds:

- the host ports as Swift protocols, with the HTTP port and the realtime socket implemented;
- the core's host (`Core/`): its answers to effects, the host locale, the session runtime and
  the tree store;
- one `WorkspaceSession` per signed-in workspace: the manifest read, the core, the socket;
- the views of the first claim set (`Render/`), the chrome from the manifest's menus;
- the theme on SwiftUI and the size class;
- the workspace URL and the shell-config probe;
- the component registry and the generated manifest;
- the accessibility snapshot;
- native sign-in: `Auth/`, the sign-in screen, and the user menu's five `shell.*` actions.

PR 2 adds the rest of the claim set the core models (inputs, rich text, records, lists and
views, trees, charts, stats, the action buttons, html-document), the Mac commands, route windows
and universal links. The smoke flows, the offline cache and the keys whose logic is still in
kn-shell or TS wait (the spec's §7 → What PR 2 moved).

PR 4 adds the watch companion (§2.W): the `KeltaWatch` target over the same KeltaKit and core,
drawing only the watch registry's keys (`kn.stack`, `kn.stat`, `kn.action-button`) as renderer
`watch`, and its sign-in through the device grant, approved on the phone (spec p8/03 §2.H). The
watch's approvals and notifications wait for their core models (§7 → What PR 4 moved).

**Never add a Swift copy of the core's logic** (R8): no binding, `visible` rule, formula, tree
model, chart series, date range or format in Swift. If a control needs one, it waits for the core.
**Never claim a key for `apple`** (a descriptor's `renderers`) before its Swift view draws it from
the render tree, with its render fixture (R16).

## Package map

| Path | Owns |
|---|---|
| `Package.swift` | The Swift package **KeltaKit**: the library `KeltaKit`, the tool `kn-apple-manifest`, the test doubles `KeltaKitTesting` (all `#if DEBUG`, p8/03 R41), the tests `KeltaKitTests`. iOS, macOS and watchOS 26, Swift 6 language mode. `KeltaCore` is the uniffi bindings over the binary target `KnUiCore.xcframework` (R4), in Swift 5 mode (uniffi's async callbacks fail Swift 6's region checks); both are built by `scripts/build-core.sh` and never committed. |
| `Sources/KeltaKit/Ports/` | The host ports (§2.D). `HttpPort.swift` (R20) is `WorkspaceHttp`: one ephemeral `URLSession` per workspace (a test may pass an `HttpLoader` instead: watchOS ignores a session's `protocolClasses`), its own origin only (`Origin`), the core's timeout enforced, bearer from `AuthPort`, JSON:API `Accept` unless the core names one, `Accept-Language`, a `User-Agent` of app, version and OS, no cookie or URL cache; `upload` is one `PUT` to a presigned link on `https` in the allowed origins, with only its listed headers. `AuthPort.swift` (R21) is the protocol native sign-in implements: `accessToken`, `rejected(token:)`, `unauthorized`; on a `401` `WorkspaceHttp` asks `rejected` and resends once, and a second `401` calls `unauthorized`. `HostPorts.swift` covers Navigate, External, Confirm, Clock, Files and Theme (`RouteRef`, `PickedFile.describe` reads the size before the bytes). `DeviceState.swift` (R22, R47) holds the closed `DeviceKey`s only: the last workspace, the theme mode and the install marker (p8/03: a reinstall wipes the keychain's records). |
| `Sources/KeltaKit/Ports/RealtimeSocket.swift` | The realtime socket (R48): `wss://…/{slug}/ws/realtime`, subprotocol `kn.realtime.v1`, the bearer in the header only. Frames pass to and from the core unchanged; the host keeps reconnects (1–30 s full jitter, `1012` with 0–5 s jitter, `4001` after `AuthPort.rejected`), the held `subscribe` frames replayed then `resync`, and the host events `disconnected` and `credentialsLost`. `URLSessionRealtime` is the transport (ephemeral, no cookies). |
| `Sources/KeltaKit/Core/` | The core's host (R9–R13). `CoreHost` (the uniffi `Host`: `http` through `HttpPort` on the workspace's own `/{slug}/api` paths, `timer`, `confirm`, `files.pick`; everything else a network failure), `CoreRuntime` (`@MainActor`: one `UiCore`, `run` on its own task, `open`/`close` of view sessions, `send` of inputs, the one-way effects to `CoreEffects`), `TreeStore` (the patches applied; each node a record its view observes), `AppleLocale` (the host `Locale`, R11: Foundation formats and the stringsdict plural, passing `format/specs.json`), `WorkspaceSession` (the manifest and `GET /api/me/settings` read at sign-in, on `manifest.changed` and after 5 min in the background; the message catalog; the socket; `ui.density` written back as the caller's own setting; `shell.api-tokens`' web page). |
| `Sources/KeltaKit/Render/` | The SwiftUI side of the render tree: `NodeView` (status, error, unsupported placeholder naming its key, dialog sheets, `a11y` to accessibility), `ComponentViews.table` (one entry per claimed key; the registry's entries come from it), `CoreScreen` (one route as a view session, its size class from the column), `WorkspaceChrome` (tabs when compact: home and four at most, then More; a split view otherwise; the core's `navigate` and `confirm`), `RenderSession` and `RendererCopy` (server messages before `Renderer.strings`; `plural` picks `<key>.<category>` by the host locale). PR 2's views: `InputViews`, `RichText`, `RecordViews`, `ListViews` (record list, views, filter builder, kanban, gallery, calendar, `kn.data-table`, `kn.stat`), `TreeViews` (`kn.tree`, `kn.menu-tree`, `kn.interval-tree`), `ChartViews` (`kn.chart`, `kn.date-range-input`), `ButtonViews`. `ChromeCommands` holds the menu bar's commands (R39: Refresh ⌘R, Go: Home ⇧⌘H, Back ⌘[, Forward ⌘], menus ⌘1–9), published by the focused window's chrome, and `RouteWindow`, a route in its own restorable window (R41). |
| `Sources/KeltaKit/Views/HtmlDocumentView.swift` | `kn.html-document`, the one WebView (R46): JavaScript off, a non-persistent store, `loadHTMLString` with no base URL, a content rule list blocking every load but `data:` images (and `https:` images after Load images); links open outside after R28's rule. The only KeltaKit file that may import WebKit (`scripts/apple_hygiene.py`); tests read it through `DocumentChecks`. |
| `Sources/KeltaKit/Resources/` | `catalog-blocks.json` and `catalog-shell.json` (symlinks to kn-sdk-web's and kn-shell's `compiled.json`, so one commit is one catalog), `en.lproj/Renderer.strings` (the renderer's copy, keyed like the web's), `en.lproj/Plural.stringsdict` (the plural categories; no `zero` key). |
| `Sources/KeltaKit/Auth/` | Native sign-in (spec p8/03 §2.D): `JOSE` (base64url, PKCE, JWK thumbprint, compact JWS, ID-token claims), `DPoPSigner` (Secure Enclave key; software keys in Debug only), `Issuer` (discovery, `URLSessionIssuerTransport` with its 10 s deadline), `SessionStore` (`KeychainSessionStore`: the record and the `revoke-pending` items), `SignIn` (authorize URL, callback check, code redemption), `WorkspaceAuth` (the `AuthPort` actor: single-flight refresh, offline, sign-out) and `AuthSessions` (one per workspace). The watch's hand-over (§2.H): `DeviceSignIn` (the device grant from the watch: its own key, `device_authorization`, the poll with `slow_down`, deny and expiry), `WatchHandOver` (`WatchHandOverMessage`, one versioned key of a closed shape and never a token; `WatchLink` and `SessionWatchLink` over Watch Connectivity; `DeviceApprovals`, the phone's `POST I/device-approvals` behind device owner authentication), `WatchSignIn` (the watch's run, and `PhoneWatchBridge`, the phone's list and request). The one other place `JSONDecoder` and `JSONSerialization` may appear; no logging (R39). |
| `Sources/KeltaKitTesting/` | `FixtureIssuer` (an in-process issuer behind a `URLProtocol`, or `FixtureLoader` on the watch: discovery, token, revoke, DPoP proof checks, the device grant and `device-approvals`, and served GET documents), `StubAuth`, `InMemoryKeychain`, `FixtureBrowser`, `RecordingWatchLink` and `ScriptedOwner` (`WatchDoubles`). Every file is `#if DEBUG`. |
| `Sources/KeltaKit/Theme/` | `ui-theme-tokens.v1` on SwiftUI (R30, R32, R33): `AppleTheme` (both modes complete, as the core will hand it), `ColorToken`, `RGB` (lower-case `#rrggbb` only), `TokenMap`, `ThemeScale`, `ChartPalette`; `ThemeColor` is a `ShapeStyle` resolved against the environment's colour scheme, so a mode switch needs no new theme, with the system's colours before any theme; `ThemeTypography` and `.themeText(_:)` map size steps to text styles that grow with Dynamic Type. |
| `Sources/KeltaKit/Layout/SizeClass.swift` | `ContainerSizeClass(width:)`: compact under 600, medium to 839, expanded from 840 (R37); `.onContainerSizeClassChange` measures a column with `onGeometryChange`. Never `horizontalSizeClass`. |
| `Sources/KeltaKit/Workspace/WorkspaceURL.swift` | `@kn/sdk`'s `parseBaseUrl` rule (R57); `http` on loopback only in Debug builds (R20). |
| `Sources/KeltaKit/Wire/` | The host's own wire formats, read before any session: `ShellConfig` and `WorkspaceProbe` (R57: the issuer must be `https`), and `WorkspaceManifest` (the `GET /api/ui/manifest` document with the caller's settings: its app and user menus, home route and route paths). The only place `JSONDecoder` may appear (R63), with `Auth/`. |
| `Sources/KeltaKit/Registry/WatchRegistry.swift` | The watch's registry (W2): `WatchRegistry.entries` (`kn.stack`, `kn.stat`, `kn.action-button` in views, and `kn.action-button` in slots), `menuActions` (`shell.sign-out`, `shell.switch-workspace`), and `WatchViews.table`, the wrist views. On watchOS `ComponentRegistry.views` is this table; the phone-only views are compiled out (`#if !os(watchOS)`). |
| `Sources/KeltaKit/Registry/ComponentRegistry.swift` | `ComponentRegistry.entries` (from `ComponentViews.table`, R14), `MenuActionTable.implemented` (all five ui-menus actions: `shell.api-tokens`, `shell.density`, `shell.sign-out`, `shell.switch-workspace`, `shell.theme-mode`, R17; ops/ui-portability R14c needs every one once a key is claimed), `RendererManifest` and its canonical JSON. |
| `Sources/KeltaKit/Feedback/Toast.swift` | `ToastCenter` (R29): announced at the severity's priority, 4 s or 8 s for an error. |
| `Sources/KeltaKit/Accessibility/` | `AccessibilityNode` (identifier, label, value, traits, children) and, on macOS, `AccessibilitySnapshot.of(view)`, the in-process reader (R60). |
| `Sources/kn-apple-manifest/` | `swift run kn-apple-manifest [--renderer apple\|watch] [--check] [path]` writes or checks `catalog/renderer-<renderer>.json`. |
| `catalog/renderer-apple.json`, `catalog/renderer-watch.json` | `renderer-manifest.v1` for `apple` and `watch`; `scripts/ui_portability.py` holds claims to them (R14, R16, W5). |
| `Kelta.xcodeproj` | The app `Kelta` (iOS, iPadOS and macOS in one target, embedding the watch app on iOS) and `KeltaUITests`, the watch app `KeltaWatch` (watchOS, `$(KN_BUNDLE_ID).watchkitapp`) and `KeltaWatchUITests`, all on folder-synchronized groups (`App/`, `UITests/`, `WatchApp/`, `WatchUITests/`): adding a file does not edit the project file. Shared schemes `Kelta` and `KeltaWatch`. |
| `App/` | `KeltaApp` (explicit wiring, R6, with sign-in's), `AppModel` (choosing, signing in, signed in, offline), `RootView` (the workspace screen, R57; the sign-in screen and the user menu; the theme mode menu and the View-menu picker), `SystemBrowser` (the `WebAuthenticator` over `WebAuthenticationSession`), `DebugFixture` (Debug only: the fixture mode and its secret scan), `Localizable.xcstrings` (the app's own strings, keyed like the web's `shell.*`, R36; the app-only ones `shell.native.*`). |
| `WatchApp/` | `KeltaWatchApp` (explicit wiring), `WatchModel` (waiting, choosing, signing in, signed in), `WatchRootView` (the phone's workspaces, the code, the home of watch views), `WatchDebugFixture` (Debug only: the fixture issuer, a paired phone that lists `acme`, and auto-approval). The phone's half is `App/AppModel+Watch.swift` (the list it publishes and the approval sheet). |
| `WatchUITests/` | `WatchSmokeTests`: sign in through the phone, sign out (`KN_UI_TEST_AUTH=fixture`). |
| `UITests/` | XCUITest: `LaunchTests`, `SnapshotTests`, `SignInTests` (sign-in, switching, the secret scan and the offline start through `KN_UI_TEST_AUTH=fixture`), and `XCUISnapshot.swift`, the XCUITest reader of `AccessibilityNode` (iOS builds a SwiftUI view's elements only for an assistive client or UI automation, so the in-process reader is macOS only). |
| `Config/` | `Base`, `Debug`, `Release` xcconfigs with `$(KN_*)` variables only (R55): `KN_BUNDLE_ID`, `KN_DEVELOPMENT_TEAM`, `KN_APP_NAME`. A signed local build sets them in the untracked `Config/Local.xcconfig` (`Local.xcconfig.example`). `Kelta.entitlements`: the Mac sandbox. |
| `rust-watch-nightly` | The nightly that builds the tier-3 `arm64_32-apple-watchos` slice with `-Zbuild-std` (W4); every other slice is the workspace's pinned toolchain. |
| `.xcode-version` | The pinned Xcode (R5), for CI: the `Apple` job runs on GitHub's `xcode-27` image, selects `/Applications/Xcode_<version>.app` and fails when the image lacks it (no fallback). Bump it with the image: the image's README lists its Xcodes. A local build uses whatever Xcode is selected; nothing checks the pin locally, and an Xcode older than 27 may fail to build. |
| `.swiftlint.yml` | R63's rules for editors; CI enforces them with `scripts/apple_hygiene.py`. |

## Commands

From `kn-apple/` (Xcode at `.xcode-version`):

```bash
scripts/build-core.sh --host                 # KnUiCore.xcframework, this Mac's slice (once per core change)
scripts/build-core.sh                        # every slice, before an iOS build
swift test                                   # KeltaKitTests on macOS
swift run kn-apple-manifest                  # rewrite catalog/renderer-apple.json
swift run kn-apple-manifest --check catalog/renderer-apple.json
xcodebuild -project Kelta.xcodeproj -scheme Kelta -destination 'platform=macOS' \
  KN_BUNDLE_ID=test.kn-apple.unsigned build
xcodebuild -project Kelta.xcodeproj -scheme Kelta -destination 'platform=iOS Simulator,name=iPhone 17' \
  KN_BUNDLE_ID=test.kn-apple.unsigned test   # KeltaUITests
swift run kn-apple-manifest --renderer watch # rewrite catalog/renderer-watch.json
xcodebuild -project Kelta.xcodeproj -scheme KeltaWatch \
  -destination 'platform=watchOS Simulator,name=Apple Watch Series 12 (46mm)' \
  CODE_SIGNING_ALLOWED=NO KN_BUNDLE_ID=test.kn-apple.unsigned test   # KeltaWatchUITests
```

The watch has no in-process accessibility reader and the simulator tools do not drive it: its
UI tests are the check, and a failed run's `.xcresult` holds the app's UI hierarchy.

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
runner (Xcode 27; `macos-26` has Xcode 26 only). It builds the framework (`scripts/build-core.sh`, the watch's slices too) before `swift test`, builds and UI-tests the watch, and runs when `kn-apple/**`, kn-ui-core, the bundled `compiled.json` catalogs, `kn-protocol/ui/**`, `kn-protocol/schemas/ui/**` or the catalog's
descriptors change. Guards run `scripts/apple_hygiene.py` on every PR.

## Docs

[`.claude/docs/architecture.md`](.claude/docs/architecture.md): how the host, the ports and the
core fit, and what each later slice adds.
