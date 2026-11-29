# kn-apple architecture

Spec p8/02 §2 is the contract. This note says where each piece lives now and what joins it later.

## Layers

```
App (Kelta.xcodeproj, App/)        the SwiftUI App, scenes, chrome, the workspace screen
  │  explicit wiring in KeltaApp.init (R6)
KeltaKit (Sources/KeltaKit)        ports, auth, theme, size class, registry, snapshot
  │  ports are Swift protocols today; uniffi foreign traits once the core exists
KeltaCore + KnUiCore.xcframework   (not built: kn-ui-core, plan W3)
```

The **host owns all I/O** (C2): HTTP, the socket, files and the clock. The **core owns all logic**
(R8): admission, bindings, state, sources, actions and every pure model. A Swift view receives
its node and draws it. It never reads view metadata.

## What each later slice adds

| Slice | Adds here |
|---|---|
| `p2/xx-ui-core` (W3) | `KeltaCore` and `binaryTarget(path: "KnUiCore.xcframework")` in `Package.swift`; `scripts/build-core.sh` (R4) and its test; the `ViewSession` actor per screen (R9–R12); the node store and patches (R11); `ComponentRegistry` entries with their views and render fixtures (R14, R16, R18); the logic fixtures through the binding (R60); the chrome from the manifest's menus (R38), the Mac commands (R39), windows (R41), lists, trees, charts, rich text and html-document (R40–R46); realtime (R48), the manifest read (R49), deep links (R50), offline (R47) |
| p8/03 PR 2 (built) | `Auth/`: `WorkspaceAuth` (the `AuthPort`: keychain record, DPoP-bound single-flight refresh, sign-out with revocation), `SignIn` through `WebAuthenticationSession`, `KeltaKitTesting` (`FixtureIssuer`, the doubles), `shell.sign-out` and `shell.switch-workspace` (R17, R57) |
| p8/03 PR 3 | the watch hand-over through the device grant, with p8/02 PR 4 |
| p8/02 PR 3 | push: kn-notify's APNs channel, the device registry, registration and the Notification Service Extension per platform (R52–R54), `apple-release.yml` (R58), `native.apple.min-version` (R59) |
| p8/02 PR 4 | the watch target and `renderer-watch.json` (W1–W6) |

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
release workflow (PR 3) passes the `apple-release` environment's values.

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
- `AuthSessions` keeps one `WorkspaceAuth` per workspace: switching moves no token (R44). A
  revocation that cannot be sent waits as a `revoke-pending` item until the next launch.
- `URLSessionIssuerTransport` talks to the issuer only, on an ephemeral session with a 10 s
  deadline. `KeltaKitTesting.FixtureIssuer` stands in for it in tests and in the app's
  `KN_UI_TEST_AUTH=fixture` mode (Debug only, R41).
