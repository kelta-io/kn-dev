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
- native sign-in: `Auth/`, the sign-in screen, and the user menu's six `shell.*` actions.

PR 2 adds the rest of the claim set the core models (inputs, rich text, records, lists and
views, trees, charts, stats, the action buttons, html-document), the Mac commands, route windows
and universal links. PR 2b adds the fixture workspace and R62's first smoke flows (home, a list
past a page, search, a record edited and saved, a tree) with `TreePerformanceTests`. PR 3 adds push
(registration with kn-notify's device registry, the tapped push's route, a Notification Service
Extension per platform), the release workflow and "Update required". R62's other flows, the
offline cache and the keys whose logic is still in kn-shell or TS wait (the spec's §7 → What PR 2
moved, What PR 2b moved, What PR 3 moved).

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
| `Sources/KeltaKit/Ports/` | The host ports (§2.D). `HttpPort.swift` (R20) is `WorkspaceHttp`: one ephemeral `URLSession` per workspace (a test may pass an `HttpLoader` instead: watchOS ignores a session's `protocolClasses`), its own origin only (`Origin`), the core's timeout enforced, bearer from `AuthPort`, JSON:API `Accept` unless the core names one, `Accept-Language`, a `User-Agent` of app, version and OS, no cookie or URL cache; `upload` is one `PUT` to a presigned link on `https` in the allowed origins, with only its listed headers. `AuthPort.swift` (R21) is the protocol native sign-in implements: `accessToken`, `rejected(token:)`, `unauthorized`; on a `401` `WorkspaceHttp` asks `rejected` and resends once, and a second `401` calls `unauthorized`. `HostPorts.swift` covers Navigate, External, Confirm, Clock, Files and Theme (`RouteRef`: route, params and the link's page `query`, which `WorkspaceManifest.coreTarget` puts on the core's `open` target, kn-dev spec p2/34 R9; `PickedFile.describe` reads the size before the bytes). `DeviceState.swift` (R22, R47) holds the closed `DeviceKey`s only: the last workspace, the theme mode, the install marker (p8/03: a reinstall wipes the keychain's records), and push's two (p8/02 R54: each workspace's registration id, token digest and time, and whether the explanation was shown). |
| `Sources/KeltaKit/Push/PushRegistration.swift` | R54: `PushBuild` (the app id `<team>.<bundle id>` and the APNs environment from Info.plist's `KNAppIdentifier` and `KNPushEnvironment`, filled from `$(KN_*)`; an unsigned build has no team, so it registers nothing), `PushRegistrations` (`POST /{slug}/api/notify/push-devices` with the JSON:API body, again only on a new token or after 24 h, the old row deleted when the id changes, `DELETE …/{id}` at sign-out; the device keeps a SHA-256 of the token, never the token). |
| `Sources/KeltaKit/Workspace/Compatibility.swift` | R59: `PlatformVersion` (`YYYY.M.n`, compared as numbers) and `Compatibility.updateRequired`: `native.apple.min-version` (kn-edge's platform setting, client exposure) above the app's `CFBundleShortVersionString`. |
| `Sources/KeltaKit/Ports/RealtimeSocket.swift` | The realtime socket (R48): `wss://…/{slug}/ws/realtime`, subprotocol `kn.realtime.v1`, the bearer in the header only. Frames pass to and from the core unchanged; the host keeps reconnects (1–30 s full jitter, `1012` with 0–5 s jitter, `4001` after `AuthPort.rejected`), the held `subscribe` frames replayed then `resync`, and the host events `disconnected` and `credentialsLost`. `URLSessionRealtime` is the transport (ephemeral, no cookies). |
| `Sources/KeltaKit/Core/` | The core's host (R9–R13). `CoreHost` (the uniffi `Host`: `http` through `HttpPort` on the workspace's own `/{slug}/api` paths, `timer`, `confirm`, `files.pick`; everything else a network failure), `CoreRuntime` (`@MainActor`: one `UiCore`, `run` on its own task, `open`/`close` of view sessions, `send` of inputs, the one-way effects to `CoreEffects`), `TreeStore` (the patches applied; each node a record its view observes), `AppleLocale` (the host `Locale`, R11: Foundation formats and the stringsdict plural, passing `format/specs.json`; kn-dev spec p8/14 R15's members through `NumberOptions`: `minDigits`, compact notation, `grouping`, `signDisplay`, a currency's `currencyDisplay` and `accounting`, and the kind `unit` as a `Measurement` in the unit given (`usage: .asProvided`, never the locale's preferred unit), with `percent` the percent style and the units Foundation names no further (`day`, `week`, `month`, `year` through `DateComponentsFormatter`, below a second through `Duration`'s style) drawn from a whole count of the value's plural category with the spec's figures put in; `followsDevice` and `principal(_:)`, R29), `WorkspaceSession` (the manifest and `GET /api/me/settings` read at sign-in, `GET /api/me`'s `locale` too when its `AppleLocale` follows the device (kn-dev spec p8/14 R29: the principal's locale wins, null keeps the device's; a locale the app is given, a test's, is kept), on `manifest.changed` and after 5 min in the background; the message catalog; the socket; `ui.density` written back as the caller's own setting; `shell.api-tokens`' web page). |
| `Sources/KeltaKit/Render/` | The SwiftUI side of the render tree: `NodeView` (status, error, unsupported placeholder naming its key, dialog sheets, `a11y` to accessibility), `ComponentViews.table` (one entry per claimed key; the registry's entries come from it), `CoreScreen` (one route as a view session, its size class from the column; it takes a route's list of `RouteOpen`s and opens the next when the root fails as that entry allows, `CoreScreen.fallsBack`), `WorkspaceChrome` (tabs when compact: home and four at most, then More; a split view otherwise; the core's `navigate` and `confirm`; a route opens through `WorkspaceManifest.routeOpens`), `RenderSession`, `IconView` (kn-dev spec p8/14 R6, R8: any name or alias of the set from `LucideIcons.xcassets`, template-rendered and sized with Dynamic Type; `flag:<code>` as its emoji flag; an unknown name as `square`; `IconView.image` for tab bars and labels; `kn.icon` and a badge's `icon` draw through it) and `RendererCopy` (server messages before the bundled ones; `plural` picks the host locale's category of a `{category: text}` message, else `other`; `bundled` is `catalog-messages.json` with `Renderer.strings` over it, a plural's `<key>.<category>` entries joined into `{category: text}`, which `WorkspaceSession` sends the core with the workspace's messages over it, as kn-shell does). PR 2's views: `InputViews`, `RichText`, `RecordViews` (its `DisplayValue` draws every value of a record, list cell and card: kn-dev spec p8/14 R23, R25's display `icon` decorative before the value, a `tone` as `ToneBadge` with the text and the icon in the dot's place, still a link when it is one, and a picklist's badges in the rule's tone; `DisplayParts` reads them), `ListViews` (record list, views, filter builder, kanban, gallery, calendar, `kn.data-table`, `kn.stat`), `LineGridViews` (kn-dev spec p8/15 R25: a `kn.related-list` node whose model has a write member is a grid: rows indented by depth with a disclosure, a tap opens the row editor sheet of `FieldControl`s with Cancel and Save, swipe and context-menu delete through `DeleteConfirmation`, edit mode's `onMove` and Move up / Move down, the totals as the list's footer; `LineGridIntents` holds what each gesture sends, tested by `RelatedListTests`), `TreeViews` (`kn.tree`, `kn.menu-tree`, `kn.interval-tree`; `TreeSignpost.root`, R43's paint interval), `ChartViews` (`kn.chart`, `kn.date-range-input`), `ButtonViews`, `LayoutViews` (`kn.tabs` and `kn.tab`: underline tabs, a menu past five at compact, only the selected panel drawn; `kn.accordion` and `kn.accordion-item` as a `DisclosureGroup` the core opens with `toggle`; `kn.card`) and `ProgressViews` (`kn.stage-path`: the steps in a row, at compact the step-of line and a chooser, `choose`, `move` and its confirm; `kn.timeline`: day groups, entries, `more`, `select`; its `activity` mode draws `blocks.native.activityUnavailable` until p2/30's activity model is in the core). `ChromeCommands` holds the menu bar's commands (R39: Refresh ⌘R, Go: Home ⇧⌘H, Back ⌘[, Forward ⌘], menus ⌘1–9), published by the focused window's chrome, and `RouteWindow`, a route in its own restorable window (R41). |
| `Sources/KeltaKit/Views/HtmlDocumentView.swift` | `kn.html-document`, the one WebView (R46): JavaScript off, a non-persistent store, `loadHTMLString` with no base URL, a content rule list blocking every load but `data:` images (and `https:` images after Load images); links open outside after R28's rule. The only KeltaKit file that may import WebKit (`scripts/apple_hygiene.py`); tests read it through `DocumentChecks`. |
| `Sources/KeltaKit/Resources/` | `catalog-blocks.json` and `catalog-shell.json` (symlinks to kn-sdk-web's and kn-shell's `compiled.json`, so one commit is one catalog), `catalog-messages.json` (a symlink to kn-sdk-web's generated `messages.json`: `@kn/ui`'s and `@kn/blocks`' English, R36; never hand-copy a web message), `en.lproj/Renderer.strings` (only the renderer's own keys, laid over it; `scripts/apple_hygiene.py` fails on a repeated one), `en.lproj/Plural.stringsdict` (the plural categories; no `zero` key), and `LucideIcons.xcassets` (kn-dev spec p8/14 R8): one template image set per name and alias of kn-protocol `ui/icons/icon-set.json`, generated by `scripts/lucide-assets.py` from the pinned `lucide-static` (`pnpm install` at the root first; `--check` compares); never edit it by hand. `scripts/apple_hygiene.py` fails when its names or Lucide version differ from the set. |
| `Sources/KeltaKit/Auth/` | Native sign-in (spec p8/03 §2.D): `JOSE` (base64url, PKCE, JWK thumbprint, compact JWS, ID-token claims), `DPoPSigner` (Secure Enclave key; software keys in Debug only), `Issuer` (discovery, `URLSessionIssuerTransport` with its 10 s deadline), `SessionStore` (`KeychainSessionStore`: the record and the `revoke-pending` items), `SignIn` (authorize URL with its `SignInPrompt`: none, `login` or `select_account`; callback check, code redemption), `WorkspaceAuth` (the `AuthPort` actor: single-flight refresh, offline, sign-out) and `AuthSessions` (one per workspace). The watch's hand-over (§2.H): `DeviceSignIn` (the device grant from the watch: its own key, `device_authorization`, the poll with `slow_down`, deny and expiry), `WatchHandOver` (`WatchHandOverMessage`, one versioned key of a closed shape and never a token; `WatchLink` and `SessionWatchLink` over Watch Connectivity; `DeviceApprovals`, the phone's `POST I/device-approvals` behind device owner authentication), `WatchSignIn` (the watch's run, and `PhoneWatchBridge`, the phone's list and request). The one other place `JSONDecoder` and `JSONSerialization` may appear; no logging (R39). |
| `Sources/KeltaKitTesting/` | `FixtureIssuer` (an in-process issuer behind a `URLProtocol`, or `FixtureLoader` on the watch: discovery, token, revoke, DPoP proof checks, the device grant and `device-approvals`, and served GET documents), `StubAuth`, `InMemoryKeychain`, `FixtureBrowser`, `RecordingWatchLink` and `ScriptedOwner` (`WatchDoubles`). `FixtureWorkspace` (p8/02 R62): set as the issuer's `workspace`, the same origin answers `/{slug}/api/**`: the manifest (five routes, one app menu, `home`), `/api/me/settings`, `/api/ui/messages`, two view renders (home and a `kn.tree`), the `items` and `tasks` definitions (a `tasks` route `/tasks/:id` with `slots: true` and a `detail.page` slot row whose page holds `kn.tabs`, a stage path, a `kn.timeline` and an accordion), the field types (`kn.record-form.json`'s answer) and a JSON:API store (60 `items` in pages of 25, `filter[f][eq\|in\|isnull\|icontains]`, `sort`, `fields`, `_aggregate`, a `PATCH` that needs the record's `If-Match`), with the hierarchy `work` of 100 sections × 100 topics (the 10,000-node seed). `FixtureRealtime` acknowledges each `view.subscribe`. `FixtureWorkspaceTests` holds its documents to kn-protocol and drives every smoke route through the core. Every file is `#if DEBUG`. |
| `Sources/KeltaKit/Theme/` | `ui-theme-tokens.v1` on SwiftUI (R30, R32, R33): `AppleTheme` (both modes complete, as the core will hand it), `ColorToken`, `RGB` (lower-case `#rrggbb` only), `TokenMap`, `ThemeScale`, `ChartPalette`; `ThemeColor` is a `ShapeStyle` resolved against the environment's colour scheme, so a mode switch needs no new theme, with the system's colours before any theme; `ThemeTypography` and `.themeText(_:)` map size steps to text styles that grow with Dynamic Type. |
| `Sources/KeltaKit/Layout/SizeClass.swift` | `ContainerSizeClass(width:)`: compact under 600, medium to 839, expanded from 840 (R37); `.onContainerSizeClassChange` measures a column with `onGeometryChange`. Never `horizontalSizeClass`. |
| `Sources/KeltaKit/Workspace/WorkspaceURL.swift` | `@kn/sdk`'s `parseBaseUrl` rule (R57); `http` on loopback only in Debug builds (R20). |
| `Sources/KeltaKit/Wire/` | The host's own wire formats, read before any session: `ShellConfig` and `WorkspaceProbe` (R57: the issuer must be `https`), `WorkspaceManifest` (the `GET /api/ui/manifest` document with the caller's settings: its app and user menus, home route, route paths and targets; `coreTarget` turns a route row into the core's `open` target as kn-shell's router does; `routeOpens` is a route's list of targets: for a `kn.record-detail` row, as kn-shell's `RecordDetailPage`, the `detail.page` slot row's view (`slots: true`, the route's area and collection; `slotAssignments`), the core's default record page `{recordPage: {collection}, params}`, then the generated detail), and `PushPayload` (R53: a push's `kn` member, `{workspace, notificationId, route, params}`, read from `userInfo`). The only place `JSONDecoder` may appear (R63), with `Auth/`. |
| `Sources/KeltaKit/Registry/WatchRegistry.swift` | The watch's registry (W2): `WatchRegistry.entries` (`kn.stack`, `kn.stat`, `kn.action-button` in views, and `kn.action-button` in slots), `menuActions` (`shell.sign-out`, `shell.switch-workspace`), and `WatchViews.table`, the wrist views. On watchOS `ComponentRegistry.views` is this table; the phone-only views are compiled out (`#if !os(watchOS)`). |
| `Sources/KeltaKit/Registry/ComponentRegistry.swift` | `ComponentRegistry.entries` (from `ComponentViews.table`, R14), `MenuActionTable.implemented` (all six ui-menus actions: `shell.api-tokens`, `shell.density`, `shell.sign-out`, `shell.switch-assignment`, `shell.switch-workspace`, `shell.theme-mode`, R17; ops/ui-portability R14c needs every one once a key is claimed; `shell.switch-assignment` is kn-dev spec p9/02 C16's form for a client that cannot switch in place: `AppModel.switchAssignment` signs the workspace in again with `SignInPrompt.selectAccount`, kn-identity's picker choosing, and the new session replaces the old, whose grant `WorkspaceAuth.adopt` revokes through sign-out's `revoke-pending` path; a cancel or failure revokes nothing; the tree switcher is slice 13's), `RendererManifest` and its canonical JSON. |
| `Sources/KeltaKit/Feedback/Toast.swift` | `ToastCenter` (R29): announced at the severity's priority, 4 s or 8 s for an error. |
| `Sources/KeltaKit/Accessibility/` | `AccessibilityNode` (identifier, label, value, traits, children) and, on macOS, `AccessibilitySnapshot.of(view)`, the in-process reader (R60). |
| `Sources/kn-apple-manifest/` | `swift run kn-apple-manifest [--renderer apple\|watch] [--check] [path]` writes or checks `catalog/renderer-<renderer>.json`. |
| `catalog/renderer-apple.json` | `renderer-manifest.v1` for `apple`; `scripts/ui_portability.py` holds claims to it (R14, R16). |
| `catalog/renderer-apple.json`, `catalog/renderer-watch.json` | `renderer-manifest.v1` for `apple` and `watch`; `scripts/ui_portability.py` holds claims to them (R14, R16, W5). |
| `Kelta.xcodeproj` | The app `Kelta` (iOS, iPadOS and macOS in one target, embedding the watch app on iOS) and `KeltaUITests`, the watch app `KeltaWatch` (watchOS, `$(KN_BUNDLE_ID).watchkitapp`) and `KeltaWatchUITests`, all on folder-synchronized groups (`App/`, `UITests/`, `WatchApp/`, `WatchUITests/`): adding a file does not edit the project file. Shared schemes `Kelta` and `KeltaWatch`. |
| `App/` | `KeltaApp` (explicit wiring, R6, with sign-in's), `AppModel` (choosing, signing in, signed in, offline), `RootView` (the workspace screen, R57; the sign-in screen and the user menu; the theme mode menu and the View-menu picker), `SystemBrowser` (the `WebAuthenticator` over `WebAuthenticationSession`), `PushDelegate` (R53, R54: `KeltaAppDelegate` per platform receives the APNs token and, as `PushInbox`, the tapped notification, for `AppModel`; `PushExplanation`, shown once after the first sign-in, the only place the OS prompt starts; `UpdateRequiredScreen`), `DebugFixture` (Debug only: the fixture mode, its secret scan, the fixture workspace under `KN_UI_TEST_WORKSPACE=1` and its `debug-requests` count, `KN_UI_TEST_PUSH_PROMPT` and the simulated push `KN_UI_TEST_PUSH`), `Localizable.xcstrings` (the app's own strings, keyed like the web's `shell.*`, R36; the app-only ones `shell.native.*`). |
| `NotificationService/` | The Notification Service Extension (R2, R53), one target per platform over this folder (`NotificationService-iOS`, product `KeltaNotificationService`; `NotificationService-macOS`, product `KeltaNotificationServiceMac`), embedded by the app's "Embed Foundation Extensions" phase with platform filters. It sets the thread from `aps.thread-id` and passes the content through: no request, nothing secret. |
| `scripts/archive.sh` | R58: the Release archives for iOS and macOS with `MARKETING_VERSION` = the platform version and the build number; unsigned by default (the nightly dry run), signed and exported for App Store Connect with `KN_ARCHIVE_SIGNED=1` (`apple-release.yml`). |
| `WatchApp/` | `KeltaWatchApp` (explicit wiring), `WatchModel` (waiting, choosing, signing in, signed in), `WatchRootView` (the phone's workspaces, the code, the home of watch views), `WatchDebugFixture` (Debug only: the fixture issuer, a paired phone that lists `acme`, and auto-approval). The phone's half is `App/AppModel+Watch.swift` (the list it publishes and the approval sheet). |
| `WatchUITests/` | `WatchSmokeTests`: sign in through the phone, sign out (`KN_UI_TEST_AUTH=fixture`). |
| `UITests/` | XCUITest: `LaunchTests`, `SnapshotTests`, `SignInTests` (sign-in, switching, the secret scan and the offline start through `KN_UI_TEST_AUTH=fixture`), `SmokeTests` (R62 on the fixture workspace, `Flow.launch(workspace: true)`: home, a menu's list past a page, search, a record edited and saved, a tree, a record page with tabs and a stage path), `PushTests` (the explanation after sign-in, not at launch; a simulated push opens its route), `TreePerformanceTests` (R43: `XCTOSSignpostMetric` over `TreeSignpost.root`, an expand's request count), and `XCUISnapshot.swift`, the XCUITest reader of `AccessibilityNode` (iOS builds a SwiftUI view's elements only for an assistive client or UI automation, so the in-process reader is macOS only). |
| `Config/` | `Base`, `Debug`, `Release` xcconfigs with `$(KN_*)` variables only (R55): `KN_BUNDLE_ID`, `KN_DEVELOPMENT_TEAM`, `KN_APP_NAME`, and for push and links `KN_APS_ENVIRONMENT` (`development`; Release `production`), `KN_ASSOCIATED_HOST`, `KN_APP_STORE_ID`, `KN_ENTITLEMENTS_IOS` / `KN_ENTITLEMENTS_MACOS` (the entitlements file per SDK). A signed local build sets them in the untracked `Config/Local.xcconfig` (`Local.xcconfig.example`). `Kelta.entitlements`: the Mac sandbox (Debug); `Kelta-iOS.entitlements` and `Kelta-macOS-signed.entitlements` (Release, signed): `aps-environment` and Associated Domains `applinks:` / `webcredentials:$(KN_ASSOCIATED_HOST)`, which `apple_hygiene.py` holds to the variables. `Kelta-Info.plist` merges into the generated Info.plist (`KNAppIdentifier`, `KNPushEnvironment`, `KNAppStoreId`); `NotificationService-Info.plist` and `.entitlements` are the extension's. |
| `rust-watch-nightly` | The nightly that builds the tier-3 `arm64_32-apple-watchos` slice with `-Zbuild-std` (W4); every other slice is the workspace's pinned toolchain. |
| `.xcode-version` | The pinned Xcode (R5), for CI: the `Apple` job runs on kn-dev's own Mac (`kelta-macos`), selects `/Applications/Xcode_<version>.app` and fails when the Mac lacks it (no fallback). Install the new Xcode there under that name before bumping the pin; `apple-release.yml` still runs on GitHub's `xcode-27` image, so a pin it lacks fails the release. A local build uses whatever Xcode is selected; nothing checks the pin locally, and an Xcode older than 27 may fail to build. |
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
UI tests are the check, and a failed run's `.xcresult` holds the app's UI hierarchy. In CI a failed
UI-test step uploads its bundles (`apple-ui-macos-xcresult`, `apple-ui-ios-xcresult`,
`apple-ui-watch-xcresult`): `gh run download <run> -n <name>`, then
`xcrun xcresulttool get test-results tests --path <bundle>`.

KeltaKitTests on an iOS simulator: the project shadows the package's own scheme, so open the
package alone. Create `.swiftpm/xcode/package.xcworkspace/contents.xcworkspacedata` (a workspace
whose one `FileRef` is `self:`), then run `xcodebuild -workspace .swiftpm/xcode/package.xcworkspace
-scheme KeltaKit-Package -destination … test`. The `Apple` CI job does this.

macOS UI tests need automation mode, which asks for an administrator's password the first time
(`automationmodetool`). CI enables it without authentication; on a developer's Mac, run them from
Xcode once to grant it.

From the kn-dev root: `python3 scripts/apple_hygiene.py` and `python3 scripts/ui_portability.py`.

## CI

The `Apple` job ([`.claude/docs/ci.md`](../.claude/docs/ci.md)) runs on kn-dev's self-hosted Mac
(`kelta-macos`; what it holds is in `ci.md` → Apple). It builds the framework (`scripts/build-core.sh`, the watch's slices too) before `swift test`, builds and UI-tests the watch, and runs when `kn-apple/**`, kn-ui-core, the bundled `compiled.json` catalogs, `kn-protocol/ui/**`, `kn-protocol/schemas/ui/**` or the catalog's
descriptors change. Guards run `scripts/apple_hygiene.py` on every PR.

Releases (R58): `.github/workflows/apple-release.yml`, dispatched on `main` with `version`
(`YYYY.M.n`) and `dry-run`, signs with the `apple-release` environment and uploads to TestFlight
(`altool`); `nightly.yml` calls it with `unsigned: true`, which archives with no secret.

## Docs

[`.claude/docs/architecture.md`](.claude/docs/architecture.md): how the host, the ports and the
core fit, and what each later slice adds.
