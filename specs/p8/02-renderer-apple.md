# P8.02 — The Apple renderer: one native SwiftUI app for iPhone, iPad and Mac

> **Status:** 🟢 Built, 2026-11-30. PR 1a (kelta-io/kn-dev#878), PR 1b (kelta-io/kn-dev#893),
> PR 2 (kelta-io/kn-dev#894), PR 2b, 3 and 4 as one PR (kelta-io/kn-dev#898), and the bundled
> message copy with the iOS result bundles (kelta-io/kn-dev#899) are merged, each after Craig's
> review. The `Apple` CI job runs every KeltaKit test and the macOS, iPhone, iPad and watch UI
> tests on the self-hosted Mac (`.claude/docs/ci.md` → Apple); the first unattended run on `main`
> passed 2026-11-30. The black-box cases tagged `forSlice('p8/02')` pass on a local test stack
> (2026-11-30, §7 → The black-box run): `apple-app-site-association.spec.ts` 3 of 3,
> `push-devices.spec.ts` 4 of 4. What each PR built and moved is under §7. **Not done:**
> - a signed archive and the TestFlight upload (`apple-release.yml`) need the `apple-release`
>   environment's secrets, which are not set;
> - the work §7 moved: R62's other smoke flows and the nightly live stack, R47's offline cache,
>   the keys whose model is not in the core (approvals, files, the shell route pages), R53's mark
>   read on tap, W2's other keys, W4's lists and W6;
> - the record's activity on Apple: `kn.timeline` `activity` draws a notice until p2/30's activity
>   model moves from `@kn/blocks` into the core (§7 → The record page's blocks).
>
> §5 answered by Craig (2026-11-28), each as recommended.
> **Repos:** kn-dev (new `kn-apple/`, `kn-protocol/`, `kn-sdk-web/` descriptors, `kn-shell/`
> catalog, `kn-edge/`, `kn-notify/`, `scripts/`, `.github/workflows/`) ·
> **Extractor session:** the session that adds this file · **Implementer session:** the session that opens PR 1a
> **Reference:** `kelta-io/kelta` at `0e1bb42b5ef207dc379b4ac95e8a5a190177e12c`, for the user's
> jobs only. Today's Kelta has no native renderer: it has a Capacitor hook for push
> (`kelta-ui/app/src/push/deviceRegistration.ts`), an IndexedDB replica with an outbox
> (`kelta-ui/app/src/offline/`) and the end-user shell (`shells/EndUserShell/`: top navigation,
> global search, notification bell, offline indicator). This spec keeps the jobs and none of
> those shapes. Every claim about kn-dev was checked at `73cc84e9`.

## 0. Phase, slice and decisions already taken

**Phase 8, slice 02.** It is the Apple half of the "one UI from metadata on every host" plan
(spec ops/ui-portability → Scope). The plan's workstreams this slice relies on:

| Workstream | What | State |
|---|---|---|
| W1 | The portability contract: `surface`, `renderers`, required renderers, the R8 validator, R14's coverage check, host ports, rich text as an AST | built (spec ops/ui-portability) |
| W2 | No module code UI: every runtime page is catalog components | built (spec p4/16, PRs #864, #875) |
| W3 | `kn-ui-core`: the shared Rust UI core (view metadata plus data in, a platform-neutral render tree out) | spec [p2/46](../p2/46-ui-core.md) (reviewed 2026-11-28, not built): `render-tree.v1`, `render-patch.v1`, the `ViewSession` FFI and `kn-protocol/ui/conformance/render/` (its §7); a hard dependency (§9) |
| W4 | The runtime controls (trees, charts, layout and input controls) with their apple notes | specs p2/42–p2/45 |
| W7 | Native sign-in | spec [p8/03](03-native-auth.md) (security, 🟡 spec reviewed); a hard dependency (§9) |

**Craig's decisions (2026-11-28), not reopened here:**
- One multiplatform **SwiftUI** app for **iPhone, iPad and Mac**. The Mac target is native
  SwiftUI on macOS, not Mac Catalyst.
- **User-facing side only.** No setup area and no designers on Apple; admins use the web. The Mac
  app embeds no setup WebView. The `desktop` renderer id covers Windows and Linux only.
- It uses `kn-ui-core` through **uniffi**. Each catalog key maps to a SwiftUI view. No WebView
  draws a runtime page. The one WebView is `kn.html-document`'s content-only view (spec p4/16 Q1
  (a)).

## 1. Scope

Inventory rows: `shell.native-apple` (new), `shell.pwa-native` (decision changed, §3 C1),
`notify.push` (APNs only, §2.I), `shell.offline-sync` (the minimum cache only, §2.H).

The slice builds `kn-apple/`, a new top-level directory: a Swift package of the renderer, its host
ports and the core binding, and an Xcode project with the app targets. A signed-in user of any
tenant does the user-facing jobs of today's end-user shell natively:

- **Navigate:** the app menus and the home route.
- **Records:** open a record list (`kn.record-list`), search, open a record (`kn.record-detail`),
  then create, edit and save it (`kn.record-form`).
- **Approvals:** approve, reject, recall and submit (the `core.approvals.*` record actions).
- **Views:** dashboards, charts, KPI tiles and trees, drawn from views.
- **Files:** attach, take a photo, download and share.
- **Notifications:** read them in the app and get them as push.

What CI enforces: the renderer manifest, its equal-sets coverage (ops/ui-portability R14), the
shared conformance fixtures through the Swift binding, and XCUITest smoke flows on a macOS
runner. No gate suite moves. The slice adds a fixture writer to `acceptance/ui-runtime` (R60) and
cases to `acceptance/api` (device registry, R52) and `acceptance/edge` (association file, R51).

**Not in scope:** sign-in itself (`p8/03-native-auth`), the core (`p2/xx-ui-core`), Android
(`p8/xx-renderer-android`), Windows and Linux (`p8/xx-renderer-desktop`), and the setup area.

### Terms

| Term | Meaning |
|---|---|
| core | `kn-ui-core` (W3) and its uniffi crate `kn-ui-core-ffi`: view admission, bindings, state, sources, actions and every pure model (tree rows, chart series, stat delta, date ranges, formats, rich text). |
| render tree | What the core hands a renderer: nodes keyed by a stable node id, each with a catalog key, resolved props, slots, children, an accessibility label and a test id. Contract `kn-protocol/schemas/ui/render-tree.v1.schema.json` (W3). |
| patch | One change to the render tree, by node id (`render-patch.v1`, W3). |
| host | The app: it owns the screen, the OS services and the network, and implements the ports. |
| workspace | One tenant on one deployment, named by its workspace URL `https://<host>/<slug>` (`@kn/sdk`'s `parseBaseUrl` rule). |
| KeltaKit | The Swift package: the renderer, the ports and the binding. |

## 2. Behavior to keep (the contract this slice builds)

### A. The app and the Swift package

| # | Rule | Source |
|---|---|---|
| R1 | `kn-apple/` holds the following: <ul><li>`Package.swift`, the Swift package **KeltaKit**, with the libraries `KeltaKit` (the renderer and the ports) and `KeltaCore` (the generated uniffi Swift bindings over the binary target `KnUiCore`);</li><li>`Kelta.xcodeproj` with the app targets (R2), using Xcode's folder-synchronized groups, so adding a file does not edit the project file;</li><li>`catalog/renderer-apple.json` (R15);</li><li>`scripts/` (R4);</li><li>`CLAUDE.md` and `.claude/docs/`.</li></ul> No generator (XcodeGen, Tuist) is needed. | rule 6: explicit wiring |
| R2 | Targets: one multiplatform app target `Kelta` for iOS, iPadOS and macOS (one SwiftUI `App`, `WindowGroup` scenes; no Catalyst), a Notification Service Extension per platform (R53), and the test targets `KeltaKitTests` (unit and conformance) and `KeltaUITests` (XCUITest). The watch target is §2.W (§5 Q1). | Craig 2026-11-28 |
| R3 | Minimum OS: **iOS and iPadOS 26, macOS 26**, at Swift 6 language mode with strict concurrency (§5 Q2). Raising the minimum is a release-note change, never a silent one. | §5 Q2 |
| R4 | The core ships as **`KnUiCore.xcframework`**, built from the same kn-dev commit by `kn-apple/scripts/build-core.sh`. <ul><li>It runs `cargo build --release -p kn-ui-core-ffi` for `aarch64-apple-ios`, `aarch64-apple-ios-sim`, `aarch64-apple-darwin` and `x86_64-apple-darwin`.</li><li>It joins the two macOS slices with `lipo` and runs `uniffi-bindgen generate --language swift`.</li><li>It makes the framework with `xcodebuild -create-xcframework`.</li></ul> The framework and the generated Swift are build outputs, never committed (`.gitignore`). `Package.swift` names the framework as a local `binaryTarget(path:)`. A mismatch between the bindings and the framework fails at build, not at run. | ROADMAP → Releases: one commit is one version |
| R5 | The Rust toolchain is the workspace's pinned `rust-toolchain.toml`, with the Apple targets added to it. The Swift toolchain is the Xcode version pinned in `kn-apple/.xcode-version` and checked by `build-core.sh`. | reproducible builds |
| R6 | Wiring is explicit in the `App`'s `init`. It builds the ports, the core session factory and the component registry (R14) in code, with no reflection or dynamic lookup. The one typed `AppConfig` holds only build facts (R55). | rule 6 |
| R7 | The app contains no tenant-, customer- or brand-specific code, asset, string or build setting. Branding comes from the tenant's theme at run time (R56). | rule 0 |

### B. The render-tree contract

| # | Rule | Source |
|---|---|---|
| R8 | The renderer never interprets view metadata. Bindings, `visible` rules, formulas, state, sources, actions, admission, the structure checks, setup-code refusals and every pure model run in the core. The renderer receives a render tree and draws each node by its catalog key. Every pure function the web renderer has in a logic module (ops/ui-portability R16) reaches Swift only through the core, never as a Swift copy. | ops/ui-portability H3, plan W3 |
| R9 | A page is a core **session**: `ViewSession.open(target, context)` where `target` is a route key and params or a view name. `context` holds the workspace, the caller's locale, time zone and `calendar.week-start`, the container size class (R33) and the required renderer (`apple`). The core fetches the render document (`GET /{slug}/api/ui-views/{name}/render`) and the sources through the HTTP port (R20), and returns the first tree. | p2/29 → Metadata, admission and render |
| R10 | **Events go to the core.** A control's event (`press`, `change`, `select`, `submit`, `expand`, `loadMore`, `dismiss`, a confirm answer) is sent as `dispatch({nodeId, event, payload})`. `payload` is a typed value of the descriptor's event schema, never a closure. The renderer keeps no copy of view state; a text field's in-progress text is the only local value, and it is sent as `change` on commit (return, focus loss, or a 300 ms pause), as on the web. | p2/29 R7; p2/45 R8 |
| R11 | **The core answers with patches.** `dispatch` and every source completion return ordered patches: `insert`, `remove`, `move`, `replace` and `props`, each by node id, under the tree's `generation`. The renderer applies them in order on the main actor to an `@Observable` node store keyed by node id. A renderer event's own patch is in the store before `dispatch` returns, as on the web (p2/46 R16): a patch applied later lets a redraw put an older text back into a field while the user types, and the next key then loses characters. A SwiftUI view reads only its own node, so a patch redraws only the nodes it names. A patch for an older generation is dropped. A moved `contentHash` or a `view.invalidated` (realtime) makes the core send `replace` of the root; the renderer clears dialogs and focus first (realtime.v1 → View watches). | realtime.v1 → View watches; p2/29 |
| R12 | **Threading.** The core runs off the main actor: KeltaKit calls it from one `CoreActor` per session. uniffi async functions are awaited there. Only patch application and SwiftUI run on the main actor. A session whose screen goes away is closed (`ViewSession.close`), which cancels its reads. | rule 8 (no orphan work) |
| R13 | **Failures are nodes.** An unknown key, or a key whose `renderers` lacks `apple`, draws the unsupported placeholder (`kn.unsupported`, p2/29), with the key in its accessibility label for support. A node's source error draws the node's error state with retry (p2/29 R8). A sibling still renders. A core panic is caught at the FFI boundary (uniffi's `catch_unwind`); the session then shows the page error and is reopened by Retry. The app never crashes on data. | p2/29 R6, R8 |
| R14 | **The registry** is one Swift table, `ComponentRegistry`, from catalog key to a SwiftUI view type taking its node. It is written by hand, in code, with one entry per key. It is the source of the manifest (R15). A key outside the table is R13's placeholder. | p2/29 R7 (a node reaches code only through the table) |

### C. The renderer manifest and coverage

| # | Rule | Source |
|---|---|---|
| R15 | `kn-apple/catalog/renderer-apple.json` (`renderer-manifest.v1`, `renderer: "apple"`) lists the keys the registry draws, by placement (`view`, `route`, `slot`, `record-action`), and the `ui-menus` actions the app implements. `swift run kn-apple-manifest` writes it from `ComponentRegistry` and the menu action table; CI checks it by diff on the macOS runner (R61). | ops/ui-portability R13 |
| R16 | A descriptor claims `apple` (adds it to `renderers`, a minor version under R5 there) **in the same PR** as its Swift view and its fixtures. `scripts/ui_portability.py` then holds claims and the manifest to equal sets. Its rule (d) changes: a claim of `apple` passes once `renderer-apple.json` exists. | ops/ui-portability R5, R14 |
| R17 | Every `ui-menu-items.v1` action is implemented (R14 c): `shell.sign-out`, `shell.switch-workspace` (R53), `shell.theme-mode`, `shell.density` (R30) and `shell.api-tokens`. The last one opens the web page through `openExternal`, because personal tokens are an admin-like job (§4). | ops/ui-portability R11, R14 (c) |
| R18 | **The first claim set** (the implementer's PR order, §7) is every runtime key in the user-facing path, which is all 51 `surface: runtime` descriptors at `73cc84e9` plus p2/44 and p2/45's controls as they land. Two exceptions: <ul><li>the code-only `kn.tree-select` is reached through `kn.record-input`'s hierarchical lookup;</li><li>`shell.api-tokens` and `shell.app-consents` are route pages that open the web (R17).</li></ul> A route page the app draws natively (`shell.app-home`, `shell.view`, `shell.search-results`, `shell.access-denied`, `shell.change-password`) is a SwiftUI screen in the registry. | `kn-shell/catalog/components.json` |
| R19 | **The operator step.** Once every runtime key in the catalog claims `apple`, an operator may raise `ui.portability.required-renderers` to `["web", "apple"]` (ops/ui-portability R7, Q1). From then on, kn-core refuses a view the app could not draw (R8 there). Before raising it, `POST /api/ui-view-validations` lists the affected views (R10 there). The app works before the step: a key it lacks is R13's placeholder. | ops/ui-portability R7–R10 |

### D. Host ports

The ports are the ones ops/ui-portability and p2/45 define; this is the apple implementation
of each. Port contracts live in `kn-protocol/ui/ports.md` (p2/45 → Contracts); the core calls
them through uniffi **foreign traits** (callback interfaces) that KeltaKit implements.

| # | Rule | Source |
|---|---|---|
| R20 | **HTTP.** The core never opens a socket. Every request goes through the `Http` port: `send({method, url, headers, body, timeoutMs}) → {status, headers, body}`, over one `URLSession` per workspace (ephemeral configuration, no cookie store, no URL cache). <ul><li>The port refuses a URL whose origin is not the workspace's (ops/ui-portability R24), except `Files.upload`'s presigned link (R25).</li><li>Every request has the timeout the core passes (rule 8): the API client's defaults, and `sourceTimeoutMs` for view sources.</li><li>It adds `Authorization: Bearer <access token>` from the Auth port, `Accept: application/vnd.api+json`, `Accept-Language`, and a `User-Agent` of the app name, version and OS (no device id).</li></ul> ATS stays on with no exceptions: HTTPS only, except loopback in Debug builds. | ops/ui-portability R24; rule 8 |
| R21 | **Auth.** The `Auth` port gives the core `accessToken() async → token`, `rejected(token:) async → token` (after a `401`: the newer token, or one refresh; spec p8/03 R37) and `unauthorized()`. Native auth (§9) implements both: refresh before expiry, one refresh at a time, and a `401` after a refresh ends the session and shows sign-in. The core retries nothing after an answered `401`, as `@kn/sdk` does. No token is ever logged, put in a URL or written outside the keychain. | p5/19 C11 (CLI client); `@kn/sdk` http |
| R22 | **UserPrefs.** User preferences go through the user settings (`/api/me/setting-values`): `ui.layout.collapsed`, `ui.list.mode-choices`, `ui.tree.state`, theme mode and density. This is the same port the web has, so a preference roams between the web and the app. Device-only state (the last workspace, the window layout) is in `UserDefaults` under the app's own suite. No record data is stored there. | ops/ui-portability R20 |
| R23 | **Files.pick.** `PhotosPicker` for images and video, `fileImporter` for documents. The picker gets `accept` as `UTType`s and `multiple`. `size` is read from the file's resource values before any read, so `shell.fileInput.tooLarge` is decided first (R33 there). | ops/ui-portability R33 |
| R24 | **Files.capture** (iPhone and iPad only): `photo` and `video` through the camera, `document` through VisionKit's document camera, which yields one PDF. The Mac does not offer capture, and the block hides it (R33 there). Permission is asked at the first capture, never at launch. | ops/ui-portability R33 |
| R25 | **Files.save, share and upload.** <ul><li>`save` writes bytes, or downloads a presigned `{url}` with `URLSession` (no `Authorization` header to another origin), then offers `fileExporter`.</li><li>`share` is `ShareLink` with the file.</li><li>`upload` sends one `PUT` to a presigned link with only its listed headers and the core's timeout (p2/45 R4). Its origin must be one of `edge.connect-origins` (client setting, from the manifest).</li><li>Temporary files are in the app's caches directory and are deleted after the save or share.</li></ul> | p2/45 R4; p6/04 |
| R26 | **Clock.** The core asks the host for `now` (UTC instant) and the device's IANA zone. `viewTimeZone` (the profile's zone, then the device's) is the core's, as on the web. A zone change (`NSSystemTimeZoneDidChange`) re-resolves open sessions' clocks. | p2/43 R30 |
| R27 | **Navigate.** Blocks name destinations as `{route, params}` (R22 there). The host maps a route key to a screen: <ul><li>`navigate` pushes onto the current column's `NavigationStack`;</li><li>`replace` replaces the top of the stack;</li><li>a route of another menu switches the sidebar item or tab first.</li></ul> `href` is not offered (no `<a>`). Instead, "Copy link" and "Share link" on a record build the web URL from the manifest's route path, so a link sent from the app opens on the web and in the app (R50). | ops/ui-portability R22 |
| R28 | **openExternal** opens the system browser (`openURL`), after the block's URL checks (R23 there: `http`, `https`, `mailto`, `tel`; a module redirect's rules). `replace` has no meaning natively and is ignored. A `geo:` link (p2/45 R24) opens Maps. | ops/ui-portability R23 |
| R29 | **Toast** is a non-modal banner at the top of the window, announced to VoiceOver with `AccessibilityNotification.Announcement`, at the severity's priority (`error` high). It dismisses after 4 s, or 8 s for `error`, and never covers the keyboard. **Confirm** (`ViewConfirmPrompt`) is a `confirmationDialog` whose title and buttons come from message keys and whose `name` is shown as data. | p2/41 R19 |
| R30 | **Theme.** The `Theme` port receives the core's resolved theme (mode, density, tokens and scale, R21 there) and applies it (§2.E). `shell.theme-mode` offers light, dark and system. `shell.density` offers its three values, which on touch only change list row height (R31). | ops/ui-portability R21 |
| R31 | **Scanner, Location, Ink** (p2/45 R1–R3): VisionKit `DataScannerViewController` (iPhone and iPad; the Mac has none), Core Location (asked at the call, never at launch, given up after `timeoutMs`), and `ImageRenderer` (SwiftUI) for the ink PNG. Each is offered only where `available()` is true. | p2/45 R1–R3 |

### E. Theme tokens, type and accessibility

| # | Rule | Source |
|---|---|---|
| R32 | **Colours.** Each `ui-theme-tokens.v1` colour token is a `Color` from an asset-free `ThemeColors` value, built from both modes' maps and picked by the trait collection's `colorScheme`. Light and dark switch without reopening a session. `defaultMode: system` follows the OS. The chart palette (`tokens.chart`, p2/43 R34) is the series colours. | p2/23; ops/ui-portability R35 |
| R33 | **Scale.** `scale.typography.size` steps map to text styles so they grow with **Dynamic Type**: `xs` caption2, `sm` footnote, `base` body, `lg` title3, `xl` title2, `2xl` title. The theme's point size is the style's size at the default content size (`.large`), scaled by `UIFontMetrics`/`Font.custom(_:size:relativeTo:)`. `family` `system`, `serif`, `mono` are `.default`, `.serif` and `.monospaced` designs. `spacing.unit` and `radius` are points. Text never truncates at accessibility sizes: rows grow, and grids drop to one column. | ops/ui-portability R35, R36 |
| R34 | **VoiceOver from descriptors.** Each node's accessibility label, value, hint and traits come from the render tree (the core builds them from the descriptor's `a11y` and the node's data), never from Swift strings. The test id is the `accessibilityIdentifier`, so XCUITest finds the web's test ids. Charts use `accessibilityChartDescriptor` (audio graph and data table) from the core's series (p2/43 R18). Trees speak level, position and expanded state (p2/42 R19). Tones are never colour alone (p2/44 R22). | p2/29; p2/42 R19; p2/43 R18 |
| R35 | **Other settings honoured:** Reduce Motion (no animated transitions), Increase Contrast (tokens' contrast pairs are already ≥ 4.5:1; the system's increased-contrast variant applies to system controls), Bold Text, Smart Invert (images and charts are marked `accessibilityIgnoresInvertColors`), and Full Keyboard Access on iPad and Mac (every control is focusable in reading order). Touch targets are at least 44 × 44 points. | WCAG 2.2 AA; Apple HIG |
| R36 | **Copy** comes from `GET /api/ui/messages` in the caller's locale (p2/41). The app ships no translations of catalog copy. Its own strings (sign-in, workspace, offline banner) are a String Catalog in the app, keyed like the web's `shell.*` messages, and the server's messages override them when present. The components' English (`@kn/ui`'s and `@kn/blocks`' messages, which the core falls back to as kn-shell's does) is `catalog-messages.json`, generated with the catalogs (kn-sdk-web `pnpm run catalog`) and bundled by symlink, so the app has every message the web has; `Renderer.strings` holds only the renderer's own keys and repeats none of them (`scripts/apple_hygiene.py`). Plurals use the server's ICU rules through the core. Right-to-left locales mirror the layout (SwiftUI's `layoutDirection`). | p2/41 → Copy |

### F. Layout by size class, Mac menus and shortcuts

| # | Rule | Source |
|---|---|---|
| R37 | **Size classes are container width**, as on the web (p2/44 §2.A): compact under 600 points, medium 600–839, expanded from 840. The host measures each column with `onGeometryChange` and passes the class to the core, which resolves the layout of every control. The apple renderer never reads `horizontalSizeClass` to decide a control's layout, so an iPad in Split View and a narrow Mac window draw what a phone draws. | p2/44 → size classes |
| R38 | **App chrome.** <ul><li>The window is compact: a `TabView` of the app menus (at most 4 tabs and "More"), each with its own `NavigationStack`.</li><li>Medium or expanded: a `NavigationSplitView` with the menus in the sidebar.</li></ul> Search, notifications and the user menu are in the toolbar. The home route is the first screen. The chrome is a host mechanism, the same for every tenant; the menus' content is data. | `shells/EndUserShell/TopNavBar.tsx` (the job: menus, search, bell, user menu) |
| R39 | **Mac commands.** The menu bar has these items: <ul><li>**File:** New Window ⌘N, New Record ⇧⌘N (when the current route is a list the caller may create in), Close ⌘W;</li><li>**Edit:** the system items, plus Save ⌘S in a form;</li><li>**View:** Refresh ⌘R (reread the page's sources), the theme mode, Show Sidebar ⌃⌘S;</li><li>**Go:** Search ⌘F, Back ⌘[, Forward ⌘], Home ⇧⌘H, and each app menu ⌘1–⌘9;</li><li>**Window** and **Help**, as the system makes them.</li></ul> The same shortcuts work on an iPad with a keyboard and show in the ⌘ overlay. Shortcuts are host mechanisms; no view metadata defines one (a tenant-defined shortcut is not a job any user has). | Apple HIG |
| R40 | **Tables on wide screens.** `kn.record-list`'s table mode and `kn.data-table` draw a SwiftUI `Table`, with sortable columns, at expanded width on the Mac and iPad. At compact or medium width, they draw a `List` of the record's display field and two subtitle columns, in the column order the list view sets. | p2/28 list modes |
| R41 | **Windows.** On iPad and Mac, a record or a view opens in a new window ("Open in New Window", ⌘-click, drag). It is a `WindowGroup(for: RouteRef.self)` scene whose value is `{workspace, route, params}`, restored at relaunch. Each window has its own sessions. One sign-in covers every window of a workspace (§5 Q4). | Apple HIG |

### G. Lists, trees, charts, rich text and HTML

| # | Rule | Source |
|---|---|---|
| R42 | **Lists** draw with `List` (lazy rows, cell reuse), or a `LazyVStack` inside a `ScrollView` where a control needs a custom layout. Paging is the source's: the last visible row's `onAppear` sends `loadMore`. No list draws all its rows eagerly. Pull to refresh sends `refresh`. Swipe actions are the row's record actions the core lists for it, with destructive ones confirmed (R29). | p2/28; p2/29 sources |
| R43 | **Trees** (`kn.tree`) draw the core's visible-row list (p2/42 R18) as a flat lazy `List` with an indent per depth, a disclosure button and "Show more" rows. The renderer does not use `OutlineGroup`, which would need the whole tree. They meet p2/42 R27's budget on an iPhone of the minimum OS: on the 10,000-node seed, the root level paints within 300 ms of its data, and an expand makes at most two requests. Expand and collapse go to the core as events; the tree's state roams through `ui.tree.state`. | p2/42 R18, R19, R27 |
| R44 | **Charts** (`kn.chart`) draw with Swift Charts: `BarMark`, `LineMark` and `AreaMark` from the core's series (p2/43 R15), the theme's palette, ticks from the core's tick list (R16 there), and drill-through as `select` events with the raw key (R20 there). The chart's data table is the accessibility chart descriptor and a "Show table" toggle. `kn.stat` and `kn.date-range-input` are native views over the core's delta and range (p2/43 notes). | p2/43 → Renderers (apple), C8 |
| R45 | **Rich text** (`rich-text.v1`, a field value or a display) draws from the document: blocks as a `VStack` of `Text` built from `AttributedString` runs (`marks` to bold, italic, underline, strikethrough and monospaced; a `link` as `.link` attributes checked against R25's `href` rule again). Lists are indented with their markers, and headings get the `.header` trait. No HTML is ever parsed or drawn for rich text. The **editor** is a `TextEditor` over `AttributedString` (iOS and macOS 26) limited to the subset. The core turns its runs into a canonical document on save, and the import of pasted HTML happens in the core (ops/ui-portability R28). | ops/ui-portability R25–R32 |
| R46 | **`kn.html-document`** is the one WebView: a `WKWebView` with JavaScript disabled (`allowsContentJavaScript = false`), a non-persistent data store and a content rule list that blocks every load except `data:` images. It receives `loadHTMLString` with a `nil` base URL. Links open through `openExternal` after R28's checks. It is not a security relaxation of the web's sandbox (p4/16 Q1 (a)). | p4/16 Q1 |

### H. Data: the cache, offline and the realtime socket

| # | Rule | Source |
|---|---|---|
| R47 | **The minimum offline behaviour** (§5 Q3): <ul><li>**Reads keep the last answer.** The core keeps, in memory only, the last render document and source pages of the pages open in this run. When the network fails, the screen keeps showing them under a "Last updated <time>" banner and Retry. Nothing about records is written to disk.</li><li>**Writes do not queue.** A save while offline fails with `shell.offline.saveFailed`, and the form keeps its unsaved values until the user retries or leaves. Leaving asks first (R29).</li><li>**The app shell starts offline** from the device-only state: the last workspace and the theme. It shows sign-in-free chrome with the offline banner until the network returns.</li></ul> | `kelta-ui/…/offline/` (the job: see stale data while offline); `shell.offline-sync` usage: 0 |
| R48 | **Realtime** is the socket of `realtime.v1`: `URLSessionWebSocketTask` to `wss://<api origin>/{slug}/ws/realtime`, subprotocol `kn.realtime.v1`, and the token in `Authorization: Bearer` (never in the URL or a subprotocol entry, which only browsers need). The host owns the socket; frames pass to and from the core unchanged, and the core runs subscriptions, `view.subscribe` and refetch. Reconnects back off from 1 s to 30 s with jitter. A new access token reconnects. The socket closes when the app goes to the background and reopens in the foreground; then the core refetches what is shown (`subscribed` → refetch, realtime.v1 → Delivery). `manifest.changed` re-reads the manifest. | realtime.v1 |
| R49 | **The manifest** (`GET /api/ui/manifest`) is read at sign-in, on `manifest.changed` and when the app comes to the foreground after more than 5 minutes. It gives the routes, menus, theme, slot assignments and the client settings the app needs. The app keeps it in memory only. | p2/33 |

### I. Links, deep links and push notifications

| # | Rule | Source |
|---|---|---|
| R50 | **Universal links.** A web URL of a workspace (`https://<host>/<slug>/<route path>`) opens in the app when the app's Associated Domains name that host. The core maps the path to `{route, params}` through the manifest's route table, the same matching as kn-shell's router, so no path rule exists twice. A path that matches no route opens the home route with `shell.notFound`. A link to a workspace the user is not signed in to asks to add it (R53). A custom URL scheme is not used for navigation; native auth may use one for its redirect (§9). | ops/ui-portability R22 |
| R51 | **The association file** is served by kn-edge at `/.well-known/apple-app-site-association` on the root base. It is generated from the platform setting `native.apple.app-ids`: a unique array of `<TEAMID>.<bundle id>` strings, scope platform, visibility `server`, seeded default `[]`. Its body is `{"applinks": {"details": [{"appIDs": [...], "components": [{"/": "/*"}]}]}, "webcredentials": {"apps": [...]}}`. With an empty setting it answers `404`. It needs no sign-in and is cached for 1 hour. The setting is data, so an operator who builds their own app adds its id without a deploy (rule 1). | rule 1; Apple's AASA format |
| R52 | **Push: APNs through kn-notify.** kn-notify gets the `push` channel for Apple devices only in this slice: <ul><li>**Device registry:** `POST /api/notify/push-devices` (JSON:API, the caller's own device: `platform` `apple`, `token`, `environment` `production` \| `sandbox`, `appId`, `locale`) and `DELETE /api/notify/push-devices/{id}`. A token is unique per app id; re-registering moves it to the new caller. A user has at most 20 devices (`409 PUSH_DEVICE_LIMIT`).</li><li>**Credential:** the `apns` credential type in the vault (team id, key id, the `.p8` auth key as `Secret`), one per app id. The platform's app id is `native.apple.app-ids`.</li><li>**Send:** `POST /api/notify/push-messages` (`SEND_PUSH`) renders a stored template (title the subject, body the text part) and queues it; delivery is HTTP/2 to APNs (`reqwest`, ALPN `h2`) with an ES256 provider token signed by kn-jose, token-based auth, and the request timeout of rule 8. Retries and the outbox follow kn-notify's channel rules.</li><li>**Pruning:** a `410 Unregistered` or `400 BadDeviceToken` deletes the device row.</li></ul> | p1/04 → `push.apns.*` become the `apns` credential; `notify.push` |
| R53 | **What a push carries.** No record data and no message text beyond what the user's notification already says: `aps.alert` with the notification's title and body in the user's locale, `aps.thread-id` the template key, `mutable-content: 1`, and `kn: {workspace, notificationId, route, params}`. The Notification Service Extension adds nothing secret. Tapping a push opens `{route, params}` and marks the notification read through `/api/me/notifications/{id}/read`. A user with push off still gets the in-app list (`/api/me/notifications`). A tenant may turn push off with the tenant setting `notify.push.enabled` (default `true`). | `notify.in-app-notifications`; rule 1 |
| R54 | **Registration.** The app asks for notification permission after the first sign-in, once, from an explanation screen, never at first launch. It registers the token per signed-in workspace and deletes it at sign-out and at workspace removal. The `environment` comes from the build (`aps-environment` entitlement), never from the user. | Apple HIG |

### J. Distribution, workspaces and branding

| # | Rule | Source |
|---|---|---|
| R55 | **Signing stays out of the repo.** The bundle id, team id, provisioning profiles, the App Store Connect API key and the APNs key are not in kn-dev. CI reads them from the GitHub environment `apple-release`: secrets `APPLE_TEAM_ID`, `APPLE_BUNDLE_ID`, `ASC_API_KEY_ID`, `ASC_API_ISSUER`, `ASC_API_KEY_P8`, `APPLE_SIGNING_CERT_P12` and `APPLE_SIGNING_CERT_PASSWORD` (one `.p12` with the Apple Distribution and Mac Installer Distribution identities, in a temporary keychain), and the variables `APPLE_ASSOCIATED_HOST` and `APPLE_APP_STORE_ID`. The entitlements (`aps-environment`, `applinks:`, `webcredentials:`) come from build settings, never a committed host or team id. `kn-apple/Config/Release.xcconfig` holds `$(KN_BUNDLE_ID)`-style variables only. A local build uses the developer's own team, set in an untracked `Local.xcconfig`. | rule 0; rule 5 |
| R56 | **One app for every tenant.** The App Store app is generic: its name and icon are the platform's product brand (an operator decision, set in the release environment, not a tenant's). A tenant's look is its theme at run time: logo (`ui-theme-logo.v1`), colours, scale and default mode. There is no per-tenant build, icon, bundle id or string. A white-label app for one customer is an operator building the same source with their own `apple-release` values; it needs no code change. | rule 0 |
| R57 | **Choosing a workspace.** The first screen asks for the workspace URL (`https://<host>/<slug>`, `parseBaseUrl`'s rule: HTTPS, no userinfo, query or fragment, exactly one slug segment). <ul><li>It also accepts an opened universal link, which fills the URL.</li><li>The app reads `GET /ui/shell/config.json` from that origin (`shell-config.v1`) to learn the issuer base and checks that the issuer is HTTPS, then hands both to native auth.</li><li>After sign-in, the workspace's display name and logo come from the manifest's theme.</li></ul> A user may add several workspaces and switch between them (`shell.switch-workspace`). Each keeps its own tokens, push registration and windows. No list of tenants is ever shown or fetched. | `@kn/sdk` `parseBaseUrl`; shell-config.v1 |
| R58 | **Releases.** `apple-release.yml` (dispatch on `main`, with a platform version) does the following: <ul><li>it builds the framework (R4) and archives the app for iOS and macOS;</li><li>it sets `CFBundleShortVersionString` to the platform version (`<YYYY>.<M>.<n>`) and the build number to the run number;</li><li>it uploads both to TestFlight with `xcrun altool` through the App Store Connect API key (notarization is for distribution outside the store, so not used).</li></ul> Promotion from TestFlight to the App Store is a manual step in App Store Connect. The Mac build is also App Store-distributed (sandboxed: network client, user-selected files, camera off). | ROADMAP → Releases |
| R59 | **Compatibility with the server.** The app reads the server's `contractVersion` (view-render.v1) and the manifest. A server newer than the app keeps working, and a key the app lacks is R13's placeholder. When the server's minimum app version setting `native.apple.min-version` (platform, `client`, default `null`) is above the app's version, the app shows "Update required" with an App Store link and does nothing else. | p2/29 R6 |

### K. What CI enforces

| # | Rule | Source |
|---|---|---|
| R60 | **Shared fixtures, three kinds.** <ul><li>The **logic fixtures** in `kn-protocol/ui/conformance/*` (tree, chart, stat, date-range, format, and each later control's) run in `KeltaKitTests` through the Swift binding. This proves the FFI carries every value unchanged (decimals as strings, instants, nulls).</li><li>The **render fixtures** (`kn-protocol/ui/conformance/render/*.json`, W3: a definition plus source data in, a render tree out) run per key the manifest claims. The Swift test mounts each node's view and asserts its accessibility snapshot (identifier, label, value, traits, children order), not pixels.</li><li>The **smoke fixtures** (`kn-apple/Tests/Fixtures/`) are JSON:API answers recorded from the test stack by `acceptance/ui-runtime/tests/native-fixtures.spec.ts`, which fails when the committed files differ. They feed XCUITest's fixture HTTP port.</li></ul> | ops/ui-portability R14 |
| R61 | **The `Apple` CI job** runs on a GitHub-hosted macOS runner when `kn-apple/**`, the core's crates, `kn-protocol/ui/**`, `kn-protocol/schemas/ui/**` or the catalog change (`monorepo/affects.toml`). It does the following: <ul><li>builds the framework, cached by the hash of its inputs;</li><li>runs `swift test` (unit, logic and render conformance);</li><li>checks `renderer-apple.json` by diff;</li><li>runs `xcodebuild test` for `KeltaUITests` on one iPhone simulator, one iPad simulator and macOS.</li></ul> It is part of the `Quality Gate`. `scripts/ui_portability.py` (Linux, the protocol job) checks claims against the committed manifest. | `.claude/docs/ci.md` |
| R62 | **The smoke flows** (XCUITest, on the fixture HTTP port): sign-in stubbed by a test Auth port; open the home route; open a menu's record list and scroll past a page; search; open a record; edit and save it (the `PATCH` the fixture expects, with `If-Match`); approve a pending record; open a dashboard with a chart and a stat; expand a tree; pick and upload a file (a fixture presigned link); open a notification from a simulated push payload; switch to dark mode and the largest Dynamic Type size and find no truncated label; and on macOS, the File, View and Go shortcuts. **Nightly** runs the same flows against a live `kn` stack started natively on the macOS runner (`kn serve` with Postgres and NATS from their release binaries). | the jobs of §1 |
| R63 | **The source guard.** No Swift file in `KeltaKit` decides data: a `swiftlint` custom rule refuses `JSONSerialization`, `JSONDecoder` of a view definition, and any import of `JavaScriptCore`. `WebKit` may be imported only in the `kn.html-document` view. | ops/ui-portability R16 (same intent) |

### W. The watch companion (§5 Q1: yes)

| # | Rule | Source |
|---|---|---|
| W1 | ops/ui-portability R1 gains the renderer id **`watch`**: the enum of `component.v1`'s `renderers` and of `renderer-manifest.v1` becomes `web`, `apple`, `android`, `desktop`, `watch`. A `runtime` descriptor still contains `web` (R2 there). `watch` is never allowed in `ui.portability.required-renderers` (its check refuses it), so no app view is ever refused for a key the watch lacks. | §5 Q1 |
| W2 | Only wrist-fit keys claim `watch`: `kn.stat`, `kn.alert` (p2/44), `kn.record-summary` (new: a record's display field and up to three fields, p2/44's card rules), `kn.action-button`, the `core.approvals.approve` and `.reject` record actions, and `kn.stack`. The set grows by claim, never by default. | §5 Q1 |
| W3 | **Watch views are their own views.** A `ui-views` row of area `app` may set `formFactor: watch` (new attribute, default `standard`). kn-core's R8 check runs on such a row against `["watch"]` instead of the required renderers: every node key must claim `watch` (`422 VIEW_RENDERER_MISSING`, the detail naming `watch`). The UI manifest lists the caller's watch views (`watchViews`: name and title) for the watch's home. | ops/ui-portability R8 |
| W4 | The watch target is a watchOS 26 app in the same Xcode project, reusing `KeltaKit`'s ports and the core for `arm64_32-apple-watchos` and `aarch64-apple-watchos`. These are tier-3 Rust targets, built with `-Zbuild-std` on a pinned nightly, only for the framework's watch slices. Its home lists the watch views, the approvals waiting for the user, and the notifications. It signs in through the paired iPhone (spec p8/03 §2.H: the watch gets its own grant through the device grant, approved in the phone app; no token crosses Watch Connectivity), never by typing a URL on the wrist. | §5 Q1 |
| W5 | `renderer-watch.json` is written from the watch registry and checked like R15. R14's equal-sets check applies to `watch` as to every renderer. | ops/ui-portability R14 |
| W6 | Push to the watch is the iPhone's push mirrored by watchOS, with the approve and reject notification actions (`UNNotificationCategory`) sent as the record actions. | R52 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **No Capacitor, no Tauri.** `shell.pwa-native` is decided `change`: native apps are fully native renderers over `kn-ui-core`, not a WebView shell. ROADMAP → Frontend tooling drops "Capacitor; evaluate Tauri 2". | yes (a new app) | Craig 2026-11-27 and 2026-11-28. A WebView shell cannot meet native accessibility, input and layout, and keeps the browser-only assumptions ops/ui-portability removed. |
| C2 | **The host owns all I/O** (HTTP, socket, files, clock); the core owns all logic. | no | One logic implementation for every host; the OS's networking (proxies, VPN, ATS, background rules) applies, and the core binary has no TLS stack. |
| C3 | **No offline replica and no write outbox** (R47). | yes | Today's replica and outbox (`kelta-ui/…/offline/`) had no users (the `_changes` feed: 0 requests in 30 days) and no test. A replica on a phone is record data on a device, which needs encryption, remote wipe and field-level security rules of its own. It is §5 Q3's later step. |
| C4 | **Push is APNs only, through kn-notify** (R52). The device registry is new and JSON:API. | yes (API) | `notify.push` had 1 tenant with 2 devices. Web Push (VAPID) and FCM wait for the web and Android renderers; the registry's `platform` grows by value. |
| C5 | **Universal links from a platform setting** (R51). | yes (a new public path) | Rule 1: an operator's own app build needs its app id served without a deploy. |
| C6 | **Personal API tokens and app consents open the web** (R17, R18). | yes | They are account administration, which Craig placed on the web. |
| C7 | **ops/ui-portability R14 (d)** stops failing every `apple` claim; it requires `renderer-apple.json` instead (R16). R1 gains `watch` (W1, §5 Q1). | no | The renderer now exists. |

## 4. Not ported / out of this slice

| What | Why | Where it goes |
|---|---|---|
| The setup area, designers, the view builder, the theme editor | Craig 2026-11-28: admins use the web | web (`shell.setup-hub`) |
| Sign-in: system browser, PKCE, keychain refresh token, a native client profile, the watch hand-over | A kn-identity security slice | `p8/03-native-auth` (§9) |
| The core itself (render tree, patches, sessions) | Its own workstream | `p2/xx-ui-core` (W3, §9) |
| An offline replica and queued writes | No usage (C3); needs device-data security rules | §5 Q3, a later slice if a tenant needs it |
| Widgets (WidgetKit), Live Activities, App Intents and Shortcuts, Spotlight indexing, Handoff | New jobs no user has today; each needs data on the device or in the OS index | a later slice, by demand |
| Web Push and FCM | No renderer for them yet | `p8/xx-renderer-android`, web push with `notify.push` |
| Mac Catalyst and a setup WebView on the Mac | Craig 2026-11-28 | — |
| Tenant-defined keyboard shortcuts | No job; shortcuts are host mechanisms (R39) | — |
| visionOS, tvOS, CarPlay | No job | — |

## 5. Open questions (answered)

Craig answered on 2026-11-28: "Yes to all five" (Q1–Q4 and Q6), each as recommended. Q5's
design is accepted as recommended; the account and the app's name are operator configuration,
outside the repo.

- **Q1. Is there an Apple Watch companion, and how is it scoped?** **Answer (Craig, 2026-11-28): yes, as §2.W.**
  It is a watchOS target in the same Xcode project that reuses KeltaKit's ports and the core. It
  has a **new renderer id `watch`**, claimed only by the few keys that fit a wrist (`kn.stat`,
  `kn.alert`, a compact record summary, approve and reject, notifications). Watch
  views are their own small views (`formFactor: watch`), checked by the same R8 validator against
  `watch`. That keeps R14 from forcing every `apple` key onto the watch, and keeps the required
  renderers of app views unchanged. This PR amends ops/ui-portability R1 to name `watch`. The schema
  enums change only when the watch is built. Cost: tier-3 Rust targets on nightly for the watch
  slices (W4).
- **Q2. Minimum OS.** **Answer (Craig, 2026-11-28): iOS, iPadOS and macOS 26** (watchOS 26), the
  current major minus one at the first release. Then raise it once a year, when a new major
  ships, to "current minus one". This gives Swift 6 concurrency, `@Observable`, `onGeometryChange`,
  the `AttributedString` `TextEditor` (R45) and the newest Swift Charts accessibility, with no
  back-deployment shims. The alternative, iOS 18 and macOS 15, reaches a few more old devices,
  but needs a UIKit rich-text editor and more availability checks.
- **Q3. Offline.** **Answer (Craig, 2026-11-28): R47's minimum** for the first release: the last answers in
  memory, a stale banner, and no queued writes. A later slice adds an encrypted replica of pinned
  lists with queued writes and `If-Match` conflicts, only when a field-work tenant needs it. That
  slice needs its own security review (device loss, wipe, field-level security on the device).
- **Q4. Multi-window on iPad and Mac.** **Answer (Craig, 2026-11-28): yes** (R41). Records and views open in
  their own windows, restored at relaunch. One sign-in per workspace covers all its windows. The
  cost is small in SwiftUI, and it is how Mac users work. Multiple workspaces side by side in
  separate windows come with it.
- **Q5. Who publishes the App Store app?** **Answer (Craig, 2026-11-28): accepted as
  recommended:** one app under the platform
  operator's account, named for the product, generic for every tenant (R56). A customer who wants
  their own listing builds the same source with their own release environment, an operator task
  with no code change. The account and the app's name are operator configuration (the `apple-release` environment,
  R55), outside the repo.
- **Q6. Push on by default for a tenant?** **Answer (Craig, 2026-11-28): yes** (`notify.push.enabled` default
  `true`). Each user still decides through the OS prompt. A push carries only what the in-app
  notification shows (R53).

Design calls taken here, not questions:
- Host-owned I/O through ports (C2).
- Patches by node id onto an `@Observable` store (R11).
- Size class from container width, not `horizontalSizeClass` (R37).
- A flat lazy `List` for trees, not `OutlineGroup` (R43).
- Swift Charts.
- Accessibility snapshots, not pixel snapshots, as the conformance check (R60).
- Recorded smoke fixtures checked on Linux, with a live stack nightly (R60, R62).
- Universal links from a platform setting (R51).
- APNs through kn-notify with `a2` (R52).
- A committed Xcode project with synchronized folders, not a generator (R1).
- The XCFramework built per commit and never committed (R4).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R5, R6 | `Apple` CI job builds every target from a clean checkout (`xcodebuild build -scheme Kelta -destination` iOS, iPadOS, macOS) | CI (macOS) |
| R3 | `scripts/test_apple_hygiene.py › a deployment target other than 26.0 fails` (reads `Config/*.xcconfig`, `Package.swift` and the project; the build fails on its own on an older SDK) | unit (CI, Linux), negative on purpose |
| R4 | `kn-apple/scripts/build-core.test.sh › framework has the four slices and the bindings match` (`lipo -info`, a symbol check of `uniffi_kn_ui_core_ffi_checksum_*` against the generated Swift) | CI (macOS) |
| R7, R55, R56 | `scripts/test_apple_hygiene.py › no bundle id, team id or tenant name in kn-apple` (scans `kn-apple/` for `PRODUCT_BUNDLE_IDENTIFIER =` with a literal, `DEVELOPMENT_TEAM =` with a literal, `.p8`, `.mobileprovision`), negative on purpose | unit (CI, Linux) |
| R8 | R63's lint, plus `KeltaKitTests/RendererTests.swift › a view's visible rule is applied by the core, not the renderer` (a fixture whose binding flips; the renderer receives `remove`) | unit |
| R10, R11 (typing) | `KeltaKitTests/Render/TypingTests.swift › aRedrawBetweenKeystrokesLosesNoCharacter`, `› aValueTheCoreChangesItselfIsShown`, `› keysIntoAHostedFieldAllArrive`, `› moneyKeepsEveryDigitTheCurrencyHas`; `KeltaUITests/SmokeTests › testOpenARecordEditAndSaveIt` (its loss shows only with a hardware keyboard connected to the simulator) | unit; UI |
| R9, R10, R11 | `KeltaKitTests/SessionTests.swift › open returns the first tree`, `› a change event returns props patches for the bound nodes only`, `› a stale generation's patch is dropped`, `› invalidated view replaces the root and clears the dialog` | unit (fixture HTTP port) |
| R12 | `SessionTests › closing a session cancels its pending reads` (the fixture port sees the cancellation) | unit |
| R13 | `RendererTests › an unknown key draws kn.unsupported with the key in its label`, `› a source error draws the node error with retry and the sibling renders`, `› a core panic shows the page error and Retry reopens` (a test-only core build with a panicking key) | unit |
| R14, R15 | `KeltaKitTests/ManifestTests.swift › renderer-apple.json equals the registry` (diff), and `swift run kn-apple-manifest --check` in the `Apple` job. Until the first claim the manifest is empty: R14 (c) applies to a renderer only once a key claims it (ops/ui-portability R14, `test_ui_portability.py › an unclaimed renderer's empty manifest passes`) | unit (CI diff) |
| R16, C7 | `scripts/test_ui_portability.py › an apple claim passes with renderer-apple.json`, `› an apple claim missing from renderer-apple.json fails`, `› an apple manifest key not claimed fails` | unit (CI, Linux), negative on purpose |
| R17 | `ManifestTests › every ui-menu-items action is implemented` (PR 1a implements `shell.theme-mode` only; the sign-in actions come with W7); XCUITest `MenuTests › api tokens opens the browser` | unit; XCUITest |
| R18, R19 | `scripts/test_ui_portability.py › current tree passes` after the claim PRs; `acceptance/ui-runtime/tests/portability.spec.ts` stays green (it already raises the setting to `[web, apple]`) | unit; black-box |
| R20 | `KeltaKitTests/HttpPortTests.swift › refuses another origin`, `› sends the core's timeout and fails at it`, `› sends bearer, accept and no cookie`; `› presigned upload carries only its headers and no Authorization` | unit (`URLProtocol` stub) |
| R21 | `AuthPortTests › a 401 after a refresh ends the session`, `› one refresh at a time under concurrent reads` (with the native-auth slice's test double) | unit |
| R22 | XCUITest `RecordPageTests › a collapsed section stays collapsed after relaunch` (through `/api/me/setting-values` in the fixture); `UserPrefsTests › no record data in UserDefaults` (a scan of the suite's keys after the smoke flows) | XCUITest; unit |
| R23, R24, R25 | `FilesPortTests › an oversized pick is refused before reading`, `› capture is not offered on macOS`, `› save of a presigned url sends no Authorization`, `› temporary files are removed after share`; XCUITest `FilesTests › pick and upload a file` | unit; XCUITest |
| R26 | `ClockPortTests › a zone change re-resolves an open session's date range` (the date-range fixture's DST case) | unit |
| R27, R28 | `NavigationTests › navigate pushes, replace replaces, another menu's route switches the tab`; `› openExternal refuses javascript:` (the block's check, through the core); `› copy link builds the manifest's path` | unit |
| R29 | `ToastTests › an error toast is announced at high priority and stays 8 s`; XCUITest `ApprovalTests › reject asks for confirmation` | unit; XCUITest |
| R30, R32, R33 | `ThemeTests › every token maps in both modes`, `› the scale's base size is body at the default content size`, `› accessibility sizes do not truncate a record header` (snapshot of `accessibilityFrame` vs. text bounds) | unit |
| R31 | `ScannerTests › not offered on macOS`; `LocationTests › gives up at timeoutMs` | unit |
| R34 | Render conformance (R60) asserts identifier, label, value and traits per node; `ChartTests › chart descriptor holds every series`; `TreeTests › row speaks level and position` | unit (shared fixtures) |
| R35 | XCUITest `AccessibilityTests › Reduce Motion has no transition`, `› every control is reachable with Full Keyboard Access on macOS`; `performAccessibilityAudit()` on every smoke screen (Xcode 15+ audit: contrast, hit region, Dynamic Type, labels) | XCUITest |
| R36 | `App/Localizable.xcstrings` keys the web's `shell.*` and adds `shell.native.*` for app-only copy; `CopyTests › server messages override the app's catalog`, `› an Arabic locale mirrors the record header`; `RendererCopyTests › theBundledCopyIsTheWebsMessages`, `› theAppsOwnKeysAreBundledToo`; kn-sdk-web `catalog.test.ts › the components’ messages`; `test_apple_hygiene.py › test_a_repeated_message_fails` | unit |
| R37 | `LayoutTests › a 599-point column is compact on iPad and macOS`, `› 840 is expanded` (driven through the core's size-class input) | unit |
| R38, R39, R41 | XCUITest `ChromeTests › compact shows tabs and expanded shows the sidebar`; macOS XCUITest `CommandTests › ⌘R rereads, ⌘F focuses search, ⇧⌘N opens a new record form`, `› a record opens in a new window and restores at relaunch` | XCUITest |
| R40, R42 | XCUITest `ListTests › scrolling past a page loads the next page once`, `› pull to refresh rereads`; `TableTests › expanded width draws a Table with sortable columns` | XCUITest; unit |
| R43 | `TreeTests` against `kn-protocol/ui/conformance/tree/*.json` through the binding (PR 2: in kn-ui-core's Rust tests, §7 → What PR 2 moved); `KeltaUITests/TreePerformanceTests.swift › the root level of the 10,000-node seed paints within 300 ms` (`XCTOSSignpostMetric` over `TreeSignpost.root`, recorded in `reports/p8-02-tree-performance.md`), `› expand makes at most two requests` (the fixture's `debug-requests`); `FixtureWorkspaceTests › every smoke route renders through the core` repeats the request count through the core | unit; XCUITest (nightly on a device-class simulator) |
| R44 | `ChartTests` against `kn-protocol/ui/conformance/chart/*.json` and `stat/delta.json`, `date-range/*.json` through the binding; `› select sends the raw key` | unit |
| R45 | `RichTextTests` against `kn-protocol/schemas/ui/rich-text-vectors.json` (draw each document; a `javascript:` link is not a link); `› the editor saves a canonical document` | unit |
| R46 | `HtmlDocumentTests › JavaScript is off, the store is non-persistent and a remote image is blocked` (a fixture page with a script and a remote `img`, the navigation delegate sees no load) | unit |
| R47 | XCUITest `OfflineTests › the list keeps its rows with the stale banner when the network drops`, `› a save offline keeps the form values and shows saveFailed`, `› nothing under the app container holds a record id after the flows` | XCUITest |
| R48 | `RealtimeTests › bearer in the header, never in the URL or subprotocol`, `› reconnect backs off to 30 s`, `› background closes and foreground refetches`; `acceptance/edge/tests/realtime.spec.ts › a token in the Authorization header opens the socket` (exists; stays green) | unit; black-box |
| R49 | `ManifestReadTests › manifest.changed re-reads`, `› foreground after 5 minutes re-reads` | unit |
| R50 | `DeepLinkTests › a record URL opens its route through the manifest table` (shared vectors with kn-shell's router: `kn-protocol/ui/conformance/routes/match.json`, new, also run by `kn-shell/src/router/match.test.ts`), `› an unknown path opens home with notFound` | unit (shared vectors) |
| R51, C5 | `acceptance/edge/tests/apple-app-site-association.spec.ts` (new) `› answers 404 with no app ids`, `› serves the app ids from native.apple.app-ids without sign-in`, `› is cached for an hour`; kn-edge `routes::tests` snapshot includes the path | black-box; kn-edge unit |
| R52, C4 | `acceptance/api/tests/push-devices.spec.ts` (new) `› register the caller's device`, `› a token re-registered moves to the new caller`, `› delete another user's device answers 404`, `› refuses a platform outside the catalog`; kn-notify `push::apns::tests::sends_with_token_auth_and_timeout` (wiremock HTTP/2), `::prunes_on_410_unregistered`, `::the_key_is_a_secret_never_logged` (an in-process HTTP/2 TLS stand-in); kn-core `vault::apns::tests` | black-box; kn-notify unit; kn-core unit |
| R53, R54 | kn-notify `push::payload::tests::carries_no_record_data_and_the_route`, `api::tests::tenant_setting_off_sends_nothing` (DB); KeltaKit `PushRegistrationTests`, `PushPayloadTests`; XCUITest `PushTests › testASimulatedPushOpensTheRoute` (the Debug hook `KN_UI_TEST_PUSH`), `› testPermissionIsAskedAfterSignInNotAtLaunch` | kn-notify unit; unit; XCUITest |
| R57 | `WorkspaceTests › refuses http, userinfo, a query and two segments`, `› reads shell config and refuses a non-HTTPS issuer`, `› two workspaces keep separate tokens` | unit |
| R58 | `apple-release.yml` dry run (`workflow_dispatch` with `dry-run: true`: archive and export, no upload) in nightly | CI (nightly) |
| R59 | `CompatibilityTests › a min-version above the app shows Update required only` | unit |
| R60 | `AccessibilitySnapshotTests` (macOS, in process: `AccessibilitySnapshot.of`) and `KeltaUITests/SnapshotTests.swift` (every platform, through XCUITest: iOS builds SwiftUI's elements only for an assistive client) read one `AccessibilityNode` shape; the three fixture kinds above; `acceptance/ui-runtime/tests/native-fixtures.spec.ts › committed smoke fixtures equal the stack's answers` | unit; black-box |
| R61, R62 | The `Apple` job itself (macOS UI tests after `automationmodetool enable-automationmode-without-authentication`; iPhone and iPad from the newest installed iOS runtime); the flows listed in R62 (`KeltaUITests/SmokeTests.swift`: PR 2b runs home, list past a page, search, edit and save, tree; the rest are under §7 → What PR 2b moved) on `KeltaKitTesting/FixtureWorkspace`, which `KeltaKitTests/Core/FixtureWorkspaceTests.swift` holds to kn-protocol | CI (macOS); nightly live stack |
| R63 | `scripts/apple_hygiene.py` in Guards enforces the rules (no SwiftLint on the runner); `kn-apple/.swiftlint.yml` repeats them for editors; `scripts/test_apple_hygiene.py › a KeltaKit file importing JavaScriptCore fails`, `› WebKit outside HtmlDocumentView fails` | lint; unit, negative on purpose |
| W1–W6 | `scripts/test_ui_portability.py › watch in required-renderers is refused`, `› a watch claim needs renderer-watch.json`; `acceptance/ui-runtime/tests/portability.spec.ts › a watch view naming a key without watch answers 422 VIEW_RENDERER_MISSING`; core-views `portability::tests::a_watch_view_checks_against_watch`; `ManifestTests.rendererWatchJsonEqualsTheWatchRegistry`, `ManifestReadTests.watchViewsAreReadAsViewTargets`; XCUITest `WatchSmokeTests` (sign in through the phone to the home, sign out). Approving from a notification moves with W6 (§7 → What PR 4 moved) | unit; black-box; XCUITest |
| C1, C3, C6 | Covered by R18, R47, R17 | — |

Every test runs on Kelta Next only.

## 7. Contracts touched

**New**
- `kn-apple/catalog/renderer-apple.json` (`renderer-manifest.v1`).
- `kn-protocol/ui/conformance/routes/match.json`: path to `{route, params}` vectors (R50).
- `kn-protocol/openapi/notify/push.yaml` → kn-notify's `push-devices` and `push-messages`
  resources (R52, `schemas/notify/push-device.v1`, `push-message.v1`), with `PUSH_APP_UNKNOWN`,
  `PUSH_DISABLED` and `PUSH_DEVICE_LIMIT` in `errors.yaml`. The credential type `apns` in
  kn-notify's `credential-types` package, the permission `SEND_PUSH`, the event
  `kn.notify.push.queued`; kn-notify module 2.12.0. Core's vault capability `notify.apns`
  (`POST /internal/vault/capabilities/notify.apns/reads`, body `{appId}`).
- kn-edge's route `apple-app-site-association` (`GET /.well-known/apple-app-site-association`,
  root base, public). This is a security path (kn-edge whole).
- Settings seeds: `native.apple.app-ids` (platform, `server`), `native.apple.min-version`
  (platform, `client`), `notify.push.enabled` (tenant, `server`), and the platform guards
  `notify.push.apns.production-url`, `.sandbox-url` and `.timeout-ms`.

**Changed**
- `kn-protocol/schemas/ui/component.v1.schema.json` descriptors: `apple` added to each claimed
  key's `renderers` (minor versions), in `kn-sdk-web/packages/{ui,blocks}/src/descriptors/`;
  regenerated `catalog.json`, `compiled.json`, `kn-shell/catalog/components.json`.
- `scripts/ui_portability.py`: R14 (d) reads `renderer-apple.json` (and `renderer-watch.json`
  under W5).
- For the watch (§5 Q1), at build time: the `renderers` enum of `component.v1` and `renderer-manifest.v1`
  gains `watch`; `view.v1`/`ui-views` gains `formFactor`; `ui-manifest.v1` gains `watchViews`;
  the `ui.portability.required-renderers` check refuses `watch`.

**Required from other slices** (§9): `render-tree.v1`, `render-patch.v1`,
`kn-protocol/ui/conformance/render/` and the `ViewSession` FFI (W3); the native client profile
and token API (W7).

**Security paths (rule 10).** `kn-apple/` gets an entry in `.github/security-paths.yaml` in its
first PR, for three reasons: it holds the bearer token, it decides which origins receive it (R20),
and it hosts the one WebView (R46). kn-edge (R51) and kn-notify (R52) are security paths whole. Every PR of this slice that
touches them waits for Craig.

**Suggested PR order** (Craig prefers fewer, larger PRs; each is green alone). PR 1 ships in two
parts because W3 and W7 have no spec yet: **1a** (built) is everything in PR 1 that needs neither
(no `scripts/build-core.sh`, `KeltaCore`, session, chrome, sign-in or claim yet; the package's
only test target is `KeltaKitTests`, and no extension target exists yet); **1b** adds the rest of
PR 1 once the core exists.
1. `kn-apple/` skeleton: the package, project, framework build, ports, chrome, workspace choice,
   the `Apple` CI job, and the first claim set of display keys with their fixtures (R1–R41 less
   push; security).
2. The rest of the claim set (inputs, trees, charts, rich text, files, html-document), the smoke
   flows and fixtures, the universal-link route (R42–R51, R60–R63; security).
3. Push: kn-notify's APNs channel and device registry, the app's registration and the service
   extension, plus `apple-release.yml` (R52–R59; security).
4. The watch (W1–W6; security).

**PR 1b's plan** (implementer, 2026-11-29). The core (p2/46) and native sign-in (p8/03 PR 1, 2)
are merged, so PR 1b joins them:
- **The binding (R4, R5).** `scripts/build-core.sh` builds `kn-ui-core-ffi` for the four slices
  (`--host` builds this Mac's only, for a quick `swift test`), generates the Swift with the FFI
  crate's own `uniffi-bindgen` binary (feature `bindgen`, so no other build gets the CLI) in
  library mode, and makes the framework. The Apple targets are added by the script, as the WASM
  build adds its own, not to `rust-toolchain.toml`: every Linux Rust job would download them for
  nothing. `KeltaCore` (the generated Swift) compiles in Swift 5 mode, because uniffi's async
  callbacks fail Swift 6's region checks; KeltaKit, which wraps every call, stays Swift 6.
- **The Swift runner** (R60, p2/46 R55): every render fixture through the binding, patches and
  effects compared; then the Swift tree store, fed the same patches, equals the core's `tree`.
- **The host locale (R11).** `AppleLocale` draws `format` with Foundation (`Decimal` format
  styles, so a long decimal stays exact; `DateFormatter` templates, the ICU skeletons `Intl`
  picks) and passes kn-protocol's `format/specs.json` like the web. Two ICU differences are
  undone to match `Intl`: a medium datetime uses the plain `{1}, {0}` glue, not newer ICUs'
  `atTime` ("at"), and the `time` style keeps a one-letter hour. Swift has no public CLDR
  plural API, so `plural` asks Foundation through a stringsdict whose categories map to their
  own names. Foundation reads the number, not the digits written, so a whole value written with
  fraction digits ("1.0") is asked as a value with a fraction; and the stringsdict has no `zero`
  key (Foundation reads it as the value 0 in every language), so the few languages with a CLDR
  `zero` category get `other` there. An exact `=0` message case still matches. ICU through
  `dlopen` was rejected: it is not public API on iOS.
- **The session (R9–R13).** One `UiCore` per signed-in workspace (the catalog is
  `@kn/blocks`' `compiled.json`, bundled by symlink; the manifest as read), driven by the FFI
  driver's `run` on its own task; the host answers `http` through `WorkspaceHttp`, `timer`,
  `confirm`, and carries out `navigate`, `openExternal`, `toast`, `focus`, `theme.apply`,
  `realtime.send` and `signedOut`. A `TreeStore` per session on the main actor applies the
  patches; each SwiftUI node view observes its own record.
- **The chrome (R38) and the manifest read (R49)**: the menus as tabs or a sidebar, the home
  route first, a route as a session; **realtime (R48)**, because an app view opens only after
  its watch's ack.
- **The first claim set**: the layout and display keys (`kn.page`, `kn.page-header`,
  `kn.section`, `kn.stack`, `kn.grid`, `kn.empty-state`, `kn.button`, the `kn.table` family,
  `kn.property-list`), each with its render fixtures' accessibility snapshot. Records, inputs,
  trees, charts, rich text, files and html-document are PR 2 with R39 (Mac commands) and R41
  (windows).
- **What PR 1b moved** (implementer, 2026-11-29). `kn.stat` moves to PR 2: its fixtures carry a
  trend and a sparkline that need the chart views. The route pages `shell.view` and
  `shell.app-home` are not claimed: the chrome opens a route straight as a core view session, and
  a claimed route page would add nothing a test could see until PR 2's records. Once apple claims
  a key, ops/ui-portability R14c needs every ui-menus action, so PR 1b also builds
  `shell.density` (the roaming setting `ui.density`, written as the caller's own value: create,
  or change the stored one on a `409`) and `shell.api-tokens` (the `core.account.tokens` web
  page, opened in the browser). `kn.property-list` goes to 1.1.0 (a new renderer is a minor
  version, K8).
- **What PR 2 built** (implementer, 2026-11-29). Every `@kn/blocks` runtime key whose model
  the core holds claims `apple` (23 descriptors, each a minor version, K8): the inputs, rich
  text, the record family, `kn.record-list` and its views (table, kanban, gallery, calendar, the
  filter builder and the column chooser), `kn.data-table`, `kn.stat`, `kn.tree`, `kn.menu-tree`,
  `kn.interval-tree`, `kn.chart`, `kn.date-range-input`, the four action buttons and
  `kn.html-document` (`Views/HtmlDocumentView.swift`, the one file that may import WebKit). The
  menu bar has View → Refresh and the Go menu (R39); a model's link opens in its own window, which
  the system restores (R41, `RouteWindow`). A universal link or `onContinueUserActivity` maps its
  path through the core's `matchRoute` (R50; `DeepLinkTests` runs `routes/match.json` through the
  binding); an unknown path opens home with `shell.notFound.page`. kn-edge serves the association
  file from `native.apple.app-ids` (R51, handler `apple-app-site-association`; `.well-known` is a
  reserved top-level segment). The Associated Domains entitlement needs a signed build with the
  operator's team and host, so it lands with PR 3's `apple-release.yml`, from build settings,
  never a committed host (rule 0). `RendererCopy.plural` picks a plural message's form by the
  host locale's category.
- **What PR 2 moved** (implementer, 2026-11-29).
  - **Keys whose logic is not in the core yet** stay web-only: the shell route pages
    (`shell.search-results`, `shell.app-home`, `shell.view`, `shell.access-denied`,
    `shell.change-password`, `shell.device-approval`, `shell.device-sessions`; `shell.api-tokens`
    and `shell.app-consents` open the web), `kn.documents`, `kn.file-input` and
    `core.approvals.*`. Their models live in kn-shell or `@kn/blocks` TS; each is claimed when
    the core models it (R8 forbids a Swift copy).
  - **The logic fixtures (R60, first kind) run in the core.** The binding exports the render
    session, not the pure models (tree rows, chart series, stat delta, date ranges), so their
    vectors run in `kn-ui-core`'s Rust tests, and the render fixtures carry each model through the
    binding to the Swift views. Separate Swift `TreeTests` and `ChartTests` wait for an FFI export
    of those functions, if one is ever needed.
  - **R47's core part** ("reads keep the last answer" in memory, with the stale banner) needs a
    core cache; the app's offline start is p8/03's. `OfflineTests` moves with it.
  - **The smoke flows (R62) and the performance tests** (`TreePerformanceTests`) need a fixture
    workspace behind the fixture HTTP port (a manifest, views and records), which the fixture
    issuer does not serve. They move to a PR of their own before PR 3, with the fixture workspace.
- **What PR 2b built** (implementer, 2026-11-29). The fixture workspace and the first smoke flows:
  - **`KeltaKitTesting/FixtureWorkspace`** (Debug only, like `FixtureIssuer`) answers
    `/{slug}/api/**` behind the same `URLProtocol` when the issuer's `workspace` is set: the
    manifest (`ui-manifest.v1`: five routes, one app menu, `home`), `/api/me/settings`,
    `/api/ui/messages`, two view renders (`view-render.v1`: a home page and a `kn.tree`), the
    `items` definition, the field types (`kn.record-form.json`'s answer, held equal by a test) and
    a small JSON:API store: 60 `items` in pages of 25, `filter[f][op]` (`eq`, `in`, `isnull`,
    `icontains`), `sort`, `fields[type]`, paged `links` and `meta.page`, `_aggregate` counts, and a
    `PATCH` that answers `428` without `If-Match` and `409 STALE_WRITE` with another. The tree
    reads the hierarchy `work`: 100 sections of 100 topics, the 10,000-node seed of p2/42 R27.
    `FixtureRealtime` acknowledges each `view.subscribe` with `view.subscribed`, so a view route
    reads its render. The list, the record and the form are component routes.
  - **A route opens as its row's target.** The fixture showed that the chrome handed the core
    `{route, params}`, which kn-ui-core does not read (p2/46 R37 names it; `UiCore::open` reads
    `view`, `component` and `definition` only, and no fixture covers it), so every route showed
    not found. `WorkspaceManifest.coreTarget` now builds the target from the manifest's
    `ui-routes` row as kn-shell's router does: a `component` row is `{component: {key, props},
    params}` (the row's `params` as props; `$route` stays the core's), a `view` row `{view,
    params}`, a `redirect` its target's. When the core reads `{route}`, the chrome can pass the
    name again.
  - **The app** serves it under `KN_UI_TEST_AUTH=fixture` with `KN_UI_TEST_WORKSPACE=1`
    (`App/DebugFixture.swift`; the socket's transport is an `AuthEnvironment` member). Without the
    second variable the sign-in tests keep the signed-in panel: with a manifest, the signed-in
    screen is the chrome. A Debug-only `debug-requests` line under the chrome shows the
    fixture's request count.
  - **Tests.** `KeltaKitTests/Core/FixtureWorkspaceTests` holds the documents to kn-protocol and
    drives every smoke route through `WorkspaceSession` and the real core over `WorkspaceHttp`.
    `UITests/SmokeTests.swift` runs R62's first five flows: open the home route; open a menu's
    record list and scroll past a page; search; open a record, edit and save it (the `PATCH` with
    `If-Match`); open a tree and expand a node. `UITests/TreePerformanceTests.swift` measures the
    root level's paint with `XCTOSSignpostMetric` over `TreeSignpost.root` (from the tree's loading
    state to its first rows, so it holds the reads too) and counts an expand's requests (two at
    most). XCTest keeps no budget for a metric, so the 300 ms bound is read off
    `reports/p8-02-tree-performance.md`.
- **What PR 2b moved** (implementer, 2026-11-29).
  - **R62's other flows** (approve a pending record, a dashboard with a chart and a stat, pick and
    upload a file, open a notification from a push payload, dark mode with the largest Dynamic
    Type, the Mac shortcuts) and the nightly live stack: approvals and files wait for their keys
    (`core.approvals.*`, `kn.file-input`, §7 → What PR 2 moved), push is PR 3, and the rest join
    the fixture with them.
  - **R47's offline part** (`OfflineTests`' stale list and offline save): kn-ui-core keeps no last
    answer in memory yet. `SignInTests`' `OfflineTests` covers the offline start (p8/03 R38).
- **What PR 3 built** (implementer, 2026-11-30). kn-notify's push channel (`src/push/`,
  migration `0009_push.sql`; `kn-notify/CLAUDE.md` → Push): the device registry, the send, the
  durable `kn-notify-push` worker on mail's lease, fence and backoff, the APNs client and the
  payload. Core's `notify.apns` capability chooses the one active `apns` platform credential
  bound to the app id. The app registers per workspace (`PushRegistration.swift`: re-sent on a new
  token or after a day, deleted at sign-out), asks once after the first sign-in, opens a tapped
  push's `{route, params}` in its workspace, and embeds a Notification Service Extension per
  platform. `apple-release.yml` archives, exports and uploads through `kn-apple/scripts/archive.sh`;
  the nightly runs it unsigned. `native.apple.min-version` (kn-edge 1.10.0) shows Update required.
  Design calls:
  - **No `a2`.** reqwest's HTTP/2 client with ALPN `h2` and kn-jose's ES256 sign the request, so
    the send shares kn-notify's TLS roots and timeouts and adds no APNs-only dependency.
  - **The credential is chosen by binding.** The request names the app id, never a credential;
    the `apns` type binds on `appId`, one per app (p3/05 C13's rule).
  - **The APNs endpoints are platform guard settings**, never a tenant's: the send needs no
    egress policy.
  - **A push renders a stored template**: title the subject, body the text part (the subject
    without one); the recipient renders empty, since a push names no address.
  - **A token moves to its new caller** (one device, signed in as someone else), and a user has at
    most 20 devices.
- **What PR 3 moved** (implementer, 2026-11-30).
  - **Mark read on tap** (R53) waits for the in-app notification list
    (`notify.in-app-notifications`): Kelta Next has no `/api/me/notifications` yet. A tap opens the
    route only.
  - **The simulated push** runs through the Debug hook `KN_UI_TEST_PUSH` on the same path a tap
    takes; `simctl push` with a banner tap needs a signed build with the push entitlement.
  - **Not run here:** a signed archive, export and TestFlight upload (they need the
    `apple-release` secrets), and the DB and NATS tests of kn-notify (CI runs them).
- **What PR 4 built** (implementer, 2026-11-29; with p8/03 PR 3).
  - **W1, W3 (kn-core and the contracts).** `watch` joins `component.v1`'s and
    `renderer-manifest.v1`'s renderer enum; `ui.portability.required-renderers`' schema never
    admits it, and `scripts/ui_portability.py` fails if it ever does. `ui-views` gains
    `formFactor` (`standard`, `watch`); a watch view is checked against `["watch"]` alone, and the
    UI manifest lists the caller's readable watch views as `watchViews`.
  - **W2, W5 (the registry).** `WatchRegistry` claims `kn.stack`, `kn.stat` and
    `kn.action-button` (view; `kn.action-button` in slots too), each descriptor a minor version
    (K8). `swift run kn-apple-manifest --renderer watch` writes `catalog/renderer-watch.json`, and
    the portability check holds claims to it like `apple`'s. The watch draws no `ui-menus`, so
    R14 (c) does not apply to it: its menu actions are `shell.sign-out` and
    `shell.switch-workspace`, on its home.
  - **W4 (the target).** `KeltaWatch`, a watchOS 26 app in `Kelta.xcodeproj`, embedded in the iOS
    app, links KeltaKit and the core; on watchOS the phone-only views are compiled out and every
    core session passes `renderer: "watch"`, so a key the watch does not claim draws as
    unsupported. Its home lists the manifest's `watchViews`, each a core view session. The
    `aarch64` watch targets are tier 2 in the pinned toolchain; only `arm64_32-apple-watchos` is
    tier 3 and builds with `-Zbuild-std` on the nightly `kn-apple/rust-watch-nightly` pins.
    Sign-in is p8/03 §2.H (its PR 3). watchOS ignores a `URLSession`'s `protocolClasses`, so the
    Debug fixture mode passes the ports an `HttpLoader` (`FixtureLoader`) instead.
- **What PR 4 moved** (implementer, 2026-11-29).
  - **W2's other keys wait for their models.** `kn.alert` is p2/44's (still a draft),
    `kn.record-summary` has no core model, and `core.approvals.approve` and `.reject` are not in
    the core (PR 2 moved them). Each claims `watch` when its model and Swift view exist (R8, R16).
  - **W4's approvals and notifications lists** wait for the core's approvals model and a core
    model over `notify.in-app-notifications`. The home lists the watch views only.
  - **W6** (the mirrored push and its approve and reject actions) needs PR 3's push and the
    approvals record actions in the core; it lands after both, with the notification part of
    `WatchSmokeTests`.
  - **The watch has no logic fixtures of its own**: they run in the core, as PR 2 moved them.

- **The black-box run** (2026-11-30, after kelta-io/kn-dev#899). No stack runs at `KN_PHASE=8`,
  so the slice's cases had never run. They ran once on a fresh local test stack (`compose.yaml` and
  `compose/overlays/test.yaml`, images built from the branch) through the gate's runner image and
  `acceptance/gate/fixtures.sh` at `KN_PHASE=1`, then each case file with `KN_PHASE=8`, the
  platform settings `native.apple.app-ids` and `native.android.app-ids` set to test ids. They
  found two faults, fixed in the same PR:
  - **kn-notify stored a device's locale lower-cased** (`en-US` became `en-us`), against
    `push-device.v1` and `locale::normalize`'s own rule (comparison only). The registration now
    stores the spelling sent and refuses one the contract does not admit (`en_US`, `EN-us`);
    `push::api::tests::a_registration_keeps_the_locale_as_sent`.
  - **The push contracts named `VALIDATION_FAILED` for a bad attribute.** kn-notify answers the
    field's code at its pointer (`enum`, `type`, `format`, …; kn-protocol `errors.yaml`), as core
    and the email API do; `push.yaml`, `push-device.v1` and `push-message.v1` (`inactive` for the
    recipient) and the case now say so.

- **The record page's blocks** (follow-up of ops/ui-ledger R23, 2026-12-06). The app drew
  `kn.record-header` and the tab counts but not the default record page's other blocks, and it
  opened a record route as the generated `kn.record-detail`.
  - **Four blocks, drawn from the core's models** (R8): `kn.tabs` and `kn.tab` (p2/44 R10–R14:
    underline tabs, one menu past five tabs at compact, only the selected panel in the tree),
    `kn.accordion` and `kn.accordion-item` (R15–R18: a `DisclosureGroup` the core opens with
    `toggle`), `kn.card` (R19, R20) in `Render/LayoutViews.swift`; `kn.stage-path` (p3/12 D4,
    p8/18: the steps in a row, at compact the step-of line and a chooser, `choose` and `move`, the
    confirm, the errors and the announcement) and `kn.timeline` (p2/44 R30–R33: the day groups,
    the entries, `more`, `select`) in `Render/ProgressViews.swift`. Each descriptor's `renderers`
    adds `apple`; `catalog/renderer-apple.json` lists the seven keys.
  - **A record route opens the record page, as kn-shell's `RecordDetailPage`.** A `kn.record-detail`
    route row (`WorkspaceManifest.routeOpens`) tries, in order: the `detail.page` slot row of the
    route's area and collection when the route has `slots: true` (falling back on the core's
    `VIEW_NOT_FOUND` only), the default record page, then the generated detail (both falling back
    on any error). The default page is built by the core (p2/46 R51: a renderer reads no
    definition), so `defaultRecordView` moved from `@kn/blocks` into kn-ui-core
    (`record_view.rs`) behind a new open target `{recordPage: {collection}, params}`; the web's
    `DefaultRecordView` and the page builder's start use the same copy (`defaultRecordView` in
    `@kn/ui-core`'s WASM). `CoreScreen` steps along the list (`CoreScreen.fallsBack`).
  - **The record's activity waits.** `kn.timeline` `activity` reads the record's versions and
    merges its sources in `@kn/blocks` (`activity.ts`, `RecordActivity.tsx`), web-only TS; the
    app draws `blocks.native.activityUnavailable` there until that model moves into the core.
  - Tests: `LayoutViewTests` (each model as the core wrote it; on macOS each view's accessibility
    snapshot and its events), `RenderSnapshotTests` over the seven keys' render fixtures,
    `FixtureWorkspaceTests` (`aRecordRouteOpensItsPageThenTheDefaultThenTheGenerated`,
    `theScreenFallsBackOnTheRootsError`, `anAssignedRecordPageDrawsTabsAndAStagePath`,
    `aRecordWithNoPageOpensTheDefaultRecordPage`) and the smoke flow
    `SmokeTests.testOpenARecordPageWithTabsAndAStagePath` (an item's default page, its Tasks tab,
    a task's assigned page with `kn.tabs` over a stage path, its Schedule tab's timeline). The
    fixture workspace adds a `tasks` collection, its `/tasks/:id` route with `slots: true` and a
    `detail.page` slot row.
  - Run locally (2026-12-06): `swift test` 188 of 188; the `Kelta` UI tests on an iPhone 17
    simulator (all), the smoke flows on an iPad Pro 11-inch and the new flow on macOS; KeltaKit on
    the iPhone simulator; the watch build. A closed `kn.accordion-item` is one element on macOS,
    its trigger, so `RenderSnapshotTests` finds it by `-trigger`.

## 8. Docs to update

- `kn-apple/CLAUDE.md` (new): the package map, the registry, the ports, how to build the framework,
  the commands, the fixtures, the release.
- Root `CLAUDE.md` → Repository layout: the `kn-apple/` row. `.claude/docs/ci.md`: the `Apple`
  job and its `affects.toml` entry.
- `kn-notify/CLAUDE.md`: the push channel and the `apns` credential.
- `kn-edge/CLAUDE.md`: the association route.
- `specs/ops/ui-portability.md`: R14 (d) (C7); R1's `watch` note (this PR, §5 Q1).
- `specs/p2/43`, `p2/44`, `p2/45` → Renderers: the apple notes are now built by this slice.
- `ROADMAP.md` → Frontend tooling: Capacitor/Tauri replaced (this PR).
- Inventory: `shell.native-apple` (new, this PR), `shell.pwa-native`'s decision (this PR),
  `notify.push` and `shell.offline-sync` notes (this PR); each row's tests when §6 is green.
- This status line.

## 9. Dependencies

**`p2/xx-ui-core` (W3, kn-ui-core).** This slice cannot start until the core exists. It needs:
- `ViewSession` over uniffi: `open`, `dispatch`, `close`, source completion, async functions, and
  foreign traits for every port of §2.D;
- `render-tree.v1` and `render-patch.v1`: stable node ids, catalog key, typed resolved props,
  slots and children, accessibility label, value, hint and traits built from the descriptor's
  `a11y`, the test id, and a `generation`;
- every pure model the web runs today (tree rows, chart series and ticks, stat delta, date
  ranges, value formats, rich text via `kn-rich-text`, section content, route matching), each on
  its shared vectors;
- the size class as an input, with control layouts resolved in the core;
- the render fixtures in `kn-protocol/ui/conformance/render/`;
- a build for the four Apple targets of R4 (and the watch's two under W4) with no system
  dependency beyond libc. In particular, no `ring` or `openssl`: the core does no I/O (C2).

**[`p8/03-native-auth`](03-native-auth.md) (W7, security, kn-identity).** This slice designs none of it; p8/03 covers each bullet below (its §2 → Map to p8/02 §9). It needs:
- **a native public client profile** in kn-identity: authorization code with PKCE (S256), a
  claimed `https` redirect (universal link) or the app's scheme on the issuer host, refresh tokens
  in the token response body (like `kelta-cli`, p5/19 C11), and rotation;
- **sign-in in the system browser** (`ASWebAuthenticationSession`), so SSO, MFA and passkeys work
  as on the web;
- **storage:** the refresh token in the keychain (`kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`,
  one item per workspace), and the access token in memory only;
- **the `Auth` port** of R21: `accessToken()`, single-flight refresh, `unauthorized()`, sign-out
  revoking the refresh token;
- **multi-workspace:** independent sessions per workspace (R57);
- the watch hand-over (W4, §5 Q1);
- a test double for `KeltaKitTests` and XCUITest.
