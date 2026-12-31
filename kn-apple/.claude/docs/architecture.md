# kn-apple architecture

Spec p8/02 §2 is the contract. This note says where each piece lives now and what joins it later.

## One workspace, one core

`WorkspaceSession` reads the manifest and the caller's settings, starts one `CoreRuntime` (one
`UiCore`) and opens the socket. The core does more than a host might expect: it re-reads the
manifest itself on `manifest.changed` (the host re-reads only for the chrome), re-admits its views
after `disconnected` and `credentialsLost`, and re-reads on `resync`. The host answers the core's
asking effects in `CoreHost` and carries out the one-way ones in `WorkspaceSession`. Each chrome
route is a `CoreScreen`: one view session, closed when the screen goes.

## Layers

```
App (Kelta.xcodeproj, App/)        the SwiftUI App, scenes, chrome, the workspace screen
  │  explicit wiring in KeltaApp.init (R6)
KeltaKit (Sources/KeltaKit)        ports, auth, core host, session, views, chrome, theme, registry
  │  CoreHost is the uniffi Host trait; PatchSink feeds the TreeStore
KeltaCore + KnUiCore.xcframework   kn-ui-core-ffi, built by scripts/build-core.sh (never committed)
```

The **host owns all I/O** (C2): HTTP, the socket, files and the clock. The **core owns all logic**
(R8): admission, bindings, state, sources, actions and every pure model. A Swift view receives
its node and draws it. It never reads view metadata.

## What each later slice adds

| Slice | Adds here |
|---|---|
| p8/02 PR 1b (built) | `KeltaCore` and the `KnUiCore.xcframework` binary target, `scripts/build-core.sh` (R4); `CoreHost`, `CoreRuntime` and `TreeStore` (R9–R12); `AppleLocale` (R11); the first claim set's views and fixtures (R14, R16, R18); the render fixtures through the binding (R60); the chrome from the manifest's menus (R38); realtime (R48); the manifest read (R49); `shell.density` and `shell.api-tokens` (R17) |
| p8/02 PR 2 (built) | `kn.stat`, records, inputs, lists and views, trees, charts, rich text, the action buttons and html-document (R40–R46; `Render/*Views.swift`, `Views/HtmlDocumentView.swift`), the Mac commands (R39, `ChromeCommands`), route windows (R41, `RouteWindow`), universal links (R50, `CoreRuntime.match`, `WorkspaceSession.open(link:)`), kn-edge's association file (R51) |
| p8/02 PR 2b (built) | `KeltaKitTesting/FixtureWorkspace` and `FixtureRealtime` (the fixture workspace, Debug only), `WorkspaceManifest.coreTarget` (a route row as the core's `open` target), R62's first five smoke flows (`UITests/SmokeTests.swift`), `TreePerformanceTests` (R43, `TreeSignpost`) |
| later | R62's other flows, R47's core cache and `OfflineTests`; the shell route pages, `kn.documents`, `kn.file-input` and `core.approvals.*` once the core models them |
| p8/03 PR 2 (built) | `Auth/`: `WorkspaceAuth` (the `AuthPort`: keychain record, DPoP-bound single-flight refresh, sign-out with revocation), `SignIn` through `WebAuthenticationSession`, `KeltaKitTesting` (`FixtureIssuer`, the doubles), `shell.sign-out` and `shell.switch-workspace` (R17, R57) |
| p8/03 PR 3 (built) | the watch hand-over through the device grant, with p8/02 PR 4: `DeviceSignIn`, `WatchHandOver`, `WatchSignIn`, the phone's approval sheet (R45–R47) |
| p8/02 PR 3 (built) | push: kn-notify's APNs channel and device registry; here `Push/PushRegistration` (R54), `Wire/PushPayload` and `App/PushDelegate` (R53), the Notification Service Extension per platform (`NotificationService/`, R2), the entitlements from `$(KN_*)` (R55), `scripts/archive.sh` and `apple-release.yml` (R58), `Workspace/Compatibility` and "Update required" (R59) |
| p9/13 (built) | the in-place switch of assignment (R20, R21): `WorkspaceAuth.switchAssignment` and its binding generation, `InFlightRequests` (`AuthPort.requests`), `WorkspaceSession.restart` and `readAssignments`, `Wire/OrgAssignments.swift`, the user menu's picker and "All places…" sheet (`App/RootView.swift`), the fixture's assignments |
| p8/02 PR 4 (built) | the watch target `KeltaWatch` and `renderer-watch.json` (W1–W5; `WatchRegistry`, `WatchApp/`, the watch slices of `build-core.sh`); W6's notification actions and the watch's approvals and notifications lists wait for the core's approvals model and PR 3's push |

## The accessibility snapshot

`AccessibilityNode` is the one shape the render conformance asserts (R60). Two readers fill it:

- **macOS, in process** (`AccessibilitySnapshot.of`). SwiftUI on macOS builds its accessibility
  elements only once an assistive client has asked the app something. The reader makes one public
  `AXUIElementCopyAttributeValue` read of its own application element first. Its elements answer
  the `NSAccessibility` getters without declaring the protocol, so they are read by getter name.
- **XCUITest, every platform** (`UITests/XCUISnapshot.swift`). On iOS, a unit test cannot wake
  SwiftUI's accessibility runtime, so the snapshot is read from the running app.

Both reduce roles and element types to `AccessibilityTrait` and fold anonymous groups, so one
expected snapshot holds everywhere. A heading is `header` alone: iOS also marks it static text,
and macOS does not.

## Signing and identity

No bundle id, team, profile, key or app name is in the repo (rule 0, R55, R56). The xcconfigs
name `$(KN_*)` variables; CI's unsigned build passes `KN_BUNDLE_ID=test.kn-apple.unsigned`; the
release workflow (`apple-release.yml`, R58) passes the `apple-release` environment's values to
`scripts/archive.sh` as `KN_*` build settings; the export options and the keychain are made in the
run and never written to the repo.

## Push (R53, R54)

```
APNs ──token──▶ KeltaAppDelegate ─▶ PushInbox ─▶ AppModel.pushToken ─▶ PushRegistrations
                                                     (signed-in workspace)   POST /{slug}/api/notify/push-devices
user taps ─▶ UNUserNotificationCenterDelegate (PushInbox) ─▶ PushPayload(userInfo:) ─▶ AppModel.openPush
                                                     opens kn.workspace, then the route in its core
```

- The app asks the OS for permission only from `PushExplanation`, after the first sign-in, once
  (`DeviceKey.pushAsked`). At launch it only re-registers when permission was already given.
- The registration carries the app id `<team>.<bundle id>` and the APNs environment from the build
  (Info.plist `KNAppIdentifier`, `KNPushEnvironment`); kn-notify sends to that environment. An
  unsigned build has no team and registers nothing.
- A push names its workspace by URL. A push for another workspace switches to it (signing in if
  needed); its route waits in `AppModel.pushRoute` until that workspace's core is running.
- Sign-out deletes the workspace's row before the session goes, so the server stops sending.
- The extension changes no content and makes no request: a push carries only what the user's
  notification already says (no record data, spec p8/02 R53).

## Native sign-in (spec p8/03)

`Auth/` holds the whole client; the app adds only the browser and the wiring.

- `SignIn` runs one authorization: PKCE, `state`, `nonce` and `dpop_jkt` in the authorize URL,
  the callback checked (scheme, path, one `state`, one `iss`), the code redeemed with a DPoP proof
  (`DPoPSigner`: a Secure Enclave P-256 key, software keys only in Debug).
- `WorkspaceAuth` is the `AuthPort` of one workspace. The refresh token sits in the keychain
  (`KeychainSessionStore`, `AfterFirstUnlockThisDeviceOnly`, never synchronised); the access
  token lives in memory only. One refresh at a time; a `401` asks `rejected(token:)`, which
  hands back a newer token or refreshes once. `invalid_grant` ends the session; an unreachable
  issuer keeps it (offline).
- **Switching assignment** (kn-dev spec p9/13 R20): `switchAssignment(to:)` is the refresh with
  `org_assignment`, in the same single flight. Before it is sent, `InFlightRequests.cancelAll()`
  cancels every request the workspace's HTTP ports have in flight; none is retried. A switch (or a
  replacing sign-in) moves the binding `generation`: `rejected(token:)` hands a newer token only
  to a token of the current generation, else `AuthError.switched`, so no request refused at the
  old node is replayed at the new one. On tokens `AppModel.bindings` moves and every screen of the
  workspace calls `WorkspaceSession.restart()`; a step-up signs in again with `select_account`.
- `AuthSessions` keeps one `WorkspaceAuth` per workspace: switching moves no token (R44). A
  revocation that cannot be sent waits as a `revoke-pending` item until the next launch.
- `URLSessionIssuerTransport` talks to the issuer only, on an ephemeral session with a 10 s
  deadline. `KeltaKitTesting.FixtureIssuer` stands in for it in tests and in the app's
  `KN_UI_TEST_AUTH=fixture` mode (Debug only, R41). With `KN_UI_TEST_WORKSPACE=1` the same
  origin also serves `FixtureWorkspace` (p8/02 R62): the manifest, two views, a paged JSON:API
  store with a 10,000-node hierarchy, and `FixtureRealtime` acknowledging view watches.

## Opening a route

The chrome holds routes by name (`ChromeRoute`: a menu link, the home route, a core `navigate`).
`WorkspaceManifest.coreTarget` turns one into the core's `open` target from the manifest's
`ui-routes` row, as kn-shell's router does: a `component` row is `{component: {key, props},
params}` (the row's `params` as props; their `$route` bindings resolve in the core), a `view`
row `{view, params}`, a `redirect` its target's. p2/46 R37 also names a `{route, params}`
target, which kn-ui-core does not read yet; when it does, the chrome can hand it the name.

A `kn.report-page` target always carries `query`, `{}` counts, so the core treats the page as one
with an address (kn-dev spec p11/02 R29). The app has no address bar: `PageParameters` is that
address and its history, kept by the chrome for as long as it holds the page.

## The watch (spec p8/02 §2.W, p8/03 §2.H)

The watch app `KeltaWatch` links the same KeltaKit and `KnUiCore.xcframework` (its watchOS slices:
`arm64` and `arm64_32` for devices, `arm64` for the simulator). It is a smaller host, not a second
renderer of the phone's: `ComponentRegistry.views` is `WatchViews.table` on watchOS, the phone-only
views are compiled out, and every `WorkspaceSession` it opens passes `renderer: "watch"` to the
core, so the core marks every key the watch does not claim as unsupported.

- **Home.** The manifest's `watchViews` (each `ui-views` row of `formFactor: watch` the caller may
  read), each opened as a core view session. kn-core checks such a view against `watch` alone at
  publish (W3); `ui.portability.required-renderers` never holds `watch` (W1).
- **Sign-in.** The phone publishes its signed-in workspaces over Watch Connectivity (application
  context: workspace, issuer, display name). The watch discovers the workspace itself, refuses a
  listed issuer it did not discover (R43), makes its own key and runs the device grant
  (`DeviceSignIn`). It shows the user code and sends it to the phone, whose sheet (no code
  field) approves it with `POST I/device-approvals` behind device owner authentication. The watch
  polls the token endpoint and keeps its own record: no token or code the issuer mints ever crosses
  the link (`WatchAuthTests`).
- **Sessions.** The watch's grant is its own: signing out on the phone does not end it, and the
  watch signs out with its own revocation (R47).
- **Fixture mode.** watchOS proxies `URLSession` and ignores `protocolClasses`, so
  `WatchDebugFixture` passes `FixtureLoader` (an `HttpLoader`) to the HTTP port and the issuer's
  transport instead.
