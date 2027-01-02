# kn-shell — agent guide

Shared rules: the root [`CLAUDE.md`](../CLAUDE.md) of kn-dev, the monorepo this directory lives
in (spec ops/monorepo). Read it first: git, CI and releases are there. This file adds what is
specific to `kn-shell/`. Specs: kn-dev
`specs/p1/11-catalog-shell.md` (the shell, its serving, boot and sign-in) and
`specs/p2/09a-setup-mfe.md` (the setup bundle, the loader, the import map). The bundles in
depth: [`.claude/docs/bundles.md`](.claude/docs/bundles.md).

**Security paths** (rule 10; the list is kn-dev's `.github/security-paths.yaml`): `src/auth/**`
(tokens, sign-in, sign-out, the issuer client), `src/boot/**` (the boot state machine, the
Trusted Types policy), `src/realtime/**` (the realtime socket, which carries the access token:
spec p2/02), `index.html`, `docker/entrypoint.sh`, `nginx.conf`, `package.json`, every workspace
package's `package.json` (`mfe/*/`), `src/pages/viewBlocks.ts` and `src/router/recordActions.tsx`
(which code a view's keys and a page's record actions reach), `src/views/CoreRuntimeProvider.tsx` (the
shared core's host: which requests, URLs and file saves its effects reach, kn-dev spec p2/46), `src/account/ApiTokens.tsx`, `src/account/useWith.ts`, `src/account/DeviceSessions.tsx` (kn-dev spec p8/03: it ends grants and approves devices) and the catalog
symlink `src/account/mcp-clients.json` (a minted token in a copyable MCP snippet, kn-dev spec p5/22),
and the root `pnpm-lock.yaml`. `@kn/mfe-vite`, which decides what a
bundle loads, is kn-sdk-web's now (a security path there). A PR touching one says so at the top
of its body, needs Craig's review and never auto-merges. Adding or bumping a dependency touches a
manifest: its own small PR.

## Map

| Path | Owns |
|---|---|
| `index.html` | The page: one module script, the static stylesheet, the start-up notice. The build adds the one inline script, the import map, before the module script; no other inline script or style |
| `src/main.tsx` | The entry module: imports `boot/policy.ts` first, applies the cached theme mode and the workspace's stored theme (`theme/firstPaint.ts`) as its first statement, then mounts `App` with `browserDeps()` |
| `src/app/` | `App.tsx` (the `I18nProvider` with every message, `Toaster`, the boot announcer, one view per `BootState`, removes `#kn-start-notice`); `Workspace.tsx` (Ready: `useSignedInSession`, the `@kn/sdk` client on the `ApiSession`, one `QueryClient` per workspace, the `ShellValue`, the data router with basename `/{slug}`); `deps.ts` (the browser's ports); `queryClient.ts` (no retry: the client retries) |
| `src/boot/` | `trustedTypes.ts` (the `default` policy, equal to kn-sdk-web's `harness/trustedTypes.ts`: its list of known style strings, and `isNoScriptSrcdoc`, kn-dev spec p6/06 C16: an `HTMLIFrameElement srcdoc` document that begins exactly `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="…">` with a passive policy, `default-src 'none'` plus only `img-src`, `style-src`, `font-src`, `media-src`, `form-action`, `base-uri` with `'none'`, `data:`, `https:` and `style-src`'s `'unsafe-inline'`; its cases are equal to the harness's `trustedTypes.test.ts`); `machine.ts` (`runBoot`, the `BootState` of steps 1–7; a boot `403 ORG_NODE_NOT_ENFORCED` is `access-denied` with `chooseWhere`) and `useBoot.ts`; `config.ts` (`/ui/shell/config.json`, the secure-context check); `host.ts` and `mount.ts` (`/ui/shell/host.json` and the custom-host mount, kn-dev spec p9/10 R26: below); `tenant.ts` (`parseLocation`, `isSlug`, `shellPaths`: the only fixed shell paths); `workspace.ts` (the anonymous tenant view); `loads.ts` (the signed-in loads: `GET /api/me?include=permissions`, the caller's `principals` resource with its `principal-permissions` from `included`; `/api/me/settings`, `links.next` followed; the principal's `orgAssignmentId` from `/api/me`'s `orgAssignment`, kn-dev spec p9/02 R27, and `orgNodeId` from its `orgNode`, null at the root, kn-dev spec p9/08 R13; `/api/ui/manifest`, with its to-one `theme`, kn-dev spec p2/23, and its `moduleRoutes` attribute, kn-dev spec p4/12 C34: `moduleRoutesOf` keeps only well-formed entries); `ports.ts` (the API client port boot takes instead of `@kn/sdk`); `safeMode.ts` (kn-dev spec p2/41 → Safe mode: `?safe-mode=1`, the entry `POST`, `kelta_safe_mode` = `<slug>:<user id>` in `sessionStorage`, `uiPaths` for the safe re-reads); `chunk.ts` (`lazyWithReload`); `bundles.ts` (the bundle loader: manifest pinned by hash, shared ranges, files preloaded with SRI, one reload then `BundleUnavailableError`; it takes first-party refs only, kn-dev spec p4/16 C15: module code UI is retired) and `bundleMap.ts` (`virtual:kn-bundle-map`); `messages.ts` |
| `src/auth/` | oauth4webapi sign-in (`login.ts`, `useLoginPage.ts`; the stored node `orgNode.ts`, kn-dev spec p9/08 R13: below) and callback (`callback.ts`), token storage (`storage.ts`, `kelta_auth_tokens:<slug>`), refresh (`refresh.ts`, Web Lock `kelta-auth-token-refresh:<slug>`, `refreshTokenCookie`; `refreshGrant` is the one token request of both the refresh and the switch), the assignment switch (`switch.ts`, kn-dev spec p9/02 C16: below), the `ApiSession` port (`session.ts`), the loop guard (`loopGuard.ts`), the return-path rule (`returnPath.ts`), sign-out (`logout.ts`, POST form), cross-tab sign-out and cross-tab assignment switch (`watch.ts`), all started at Ready by `useSignedInSession.ts`, the access token's change feed for the realtime socket (`tokenChanges.ts`: this tab's refresh timer and other tabs' `storage` events; no token in it), the issuer client (`issuerClient.ts`: explicit commands only; `Authorization` goes to the exact `BEARER_ISSUER_PATHS` and to kn-dev spec p5/08's `BEARER_ISSUER_RESOURCES`, `connected-app-secrets` and `connected-app-grants`, kn-dev spec p5/05's `mfa-factors` (only `filter[user]`) and kn-dev spec p5/09's `app-consents` (the caller's own: `listAppConsents`, `withdrawAppConsent`) and kn-dev spec p8/03's `device-sessions` (`listDeviceSessions` with `filter[user]`, `page[after]`, `page[size]`; `deleteDeviceSession`; `/user-sign-outs` and `/device-approvals` are `BEARER_ISSUER_PATHS`), as a collection with only the `RESOURCE_QUERY` parameters or one member by id); every storage key in `keys.ts`; `messages.ts` |
| `src/realtime/` | The realtime socket (spec p2/02 → Shell, S1–S6; a security path: it handles the access token). `client.ts`: `RealtimeClient`, one socket per tab to `/{slug}/ws/realtime` offering `kn.realtime.v1` and `kn.bearer.<token>` (the token read from the `ApiSession` when a socket opens: never in the URL, logged or kept); the held collections, full-jitter backoff 1 s → 30 s, `1012` at once with 0–5 s jitter, resubscribe and resync on each `subscribed` after a reconnect, `resync`, `4001` (refresh, then reconnect; a second in a row backs off), make-before-break on `tokenChanges`, `FORBIDDEN`/`NOT_FOUND`/`SUBSCRIPTION_LIMIT` drop the collection. `provider.tsx`: `RealtimeProvider` (in `Workspace`, off without `API_ACCESS`), the reference-counted `Registry`, `useRealtimeCollection(name)` and the `Invalidator` (the collection's list keys and the record's key, `refetchType: 'active'`, coalesced per collection within 100 ms; a gap or `resync` invalidates the whole collection). The invalidator also hands each flushed window to the collection's frame listeners (`useCollectionFrames`: the changes, or `stale` after a gap or `resync`; listening holds the collection), which the menu counts and the record page's approval events use (kn-dev spec p3/12). `RealtimeRegistryProvider` is the registry's contexts, for a test that drives `Registry.dispatch`. Holders: the record list and detail pages, `useCollections` (`collections`). Messages are `@kn/sdk`'s vendored `RealtimeClientMessage` / `RealtimeServerMessage`. `viewFrames.ts` checks the view-watch frames. `coreBridge.ts` (kn-dev spec p2/46 R40): the shared core's `realtime.send` frames (view watches and collection holds) go through the registry, and what the registry reports goes back to the core as frames under the core's own subscription ids (an ack is `view.subscribed`, a closing event its frame, a lost socket or token `disconnected` / `credentialsLost`); the socket's ids never reach the core; with no registry (no `API_ACCESS`) every watch is refused as unavailable |
| `src/workspaces/` | Remembered workspaces (`recent.ts`, `kelta_recent_tenants`, no token), the slug check (`slugCheck.ts`, `useWorkspaceGo.ts`: only a found workspace loads) and the parts the chooser and the switcher share (`parts.tsx`). Not a security path: it stores no credential |
| `src/router/` | The route tree from `/api/ui/manifest` (`build.tsx`: a route per enabled row under its chrome's layout, a bundle's chrome or page through the loader, permission gate (a route the caller may not open is not-found), shell paths first, `*` not-found); `table.ts` (name and params to path: pages never spell one); `targets.ts` and `params.ts` (a row's `target`, `$route` bindings; `resolveBindings` copies only what holds a binding, so a value with none under it, such as a view row's bundle loader that keys the setup registry, keeps its identity across renders and its blocks stay mounted); `registry.ts` (`PAGE_REGISTRY`: component key to lazy chunk); `navigation.ts` (`href`/`navigate` by name; `recordRouteFor`: a record's page is a `view` route whose literal `collection` param names its collection and whose path takes `:id`, else a `kn.record-detail` route, kn-dev spec p6/06 C17); `effects.ts` (title, focus to `h1`, announcement, preserving focus in an open dialog when a delayed heading arrives; a query-only replace on the same path, such as a list's sort, filter, page or mode, is not a navigation: no focus move, no announcement); `ShellRoot.tsx` (blocks provider, record actions, `RouteError`); `manifest.ts` and `rebuild.ts` (the running shell's re-read and route swap, below); `shellActions.ts` (`SHELL_RECORD_ACTIONS`: the shell's own record actions, `core.approvals.*`, `core.bulk-jobs.*` and `shell.org.work-here`, a literal table `scripts/catalog.mjs` reads for S1; `ShellRoot` binds "Work here" to the caller's assignments through `useWorkHere`) |
| `src/approvals/` | The approval record actions and the record page's approval events (kn-dev spec p3/12 C2, C4; below): `kinds.ts` (the five kinds, their copy keys, `visible` from `meta.approval`), `writes.ts` (each write's document, each refusal's message), `actions.tsx` (`approvalAction`: the `RecordAction`; the dialog is a lazy chunk), `ApprovalDialog.tsx`, `events.tsx` (`ApprovalEvents`) |
| `src/org/` | The provider console's shell part (kn-dev spec p9/13 R19): `workHere.tsx`, the record action `shell.org.work-here` on `org-nodes`, shown only when the caller holds a live assignment at that node (`GET /api/me/org-assignments`, by `orgNode`) other than the active one; one switches at once, several open `AssignmentDialog` to choose the profile; the switch sends only an id from that list (R23). `visible` is synchronous, so `ShellRoot`'s `useWorkHere` binds it to the list (the user menu's cached query); the table's own entry shows nowhere. Descriptor `src/descriptors/work-here.ts`, test `workHere.test.tsx` |
| `src/bulkJobs/` | The bulk-job record actions on the seeded page `core.bulk-jobs.detail` (kn-dev spec p6/09 C12, C14, C17), web-only like the approval ones: `actions.ts` (`core.bulk-jobs.cancel`, shown while `status` is not final, and `core.bulk-jobs.download`, shown once it left `QUEUED`; copy keys `BULK_JOB_COPY`, kn-core's `ui-messages` rows of area `app`), `BulkJobDialogs.tsx` (a lazy chunk: Cancel confirms, then one `PATCH /api/bulk-jobs/{id}` of `{status: "CANCELLED"}`; `409 BULK_JOB_FINAL` shows `core.bulkJobs.error.final` in the dialog and reloads the record; Download is one `GET …/results` through the client's `download` with `Accept: text/csv`, saved through `Files.save` under the answer's file name, else `bulk-job-<id>-results.csv`, a failure with Retry); descriptors `src/descriptors/bulk-jobs.ts`, test `actions.test.tsx` |
| `src/views/` | `CoreRuntimeProvider.tsx` (kn-dev spec p2/46 R16, R36, R57: the workspace's one `CoreRuntime`, mounted in `ShellRoot`; it loads `@kn/ui-core` with the catalog (`@kn/blocks`' `compiled.json`, the shell's `compiled.json` and `setup-compiled.json`), the manifest document as read (`SignedInLoads.document`), the context (zone, locale, `calendar.week-start`, `renderer: web`, slug, `safeMode`) and `intlLocale`; the locale is `runtimeLocale(principal)`: `/api/me`'s `locale` (the user's, else `users.locale.default`, kn-dev spec p8/14 R29, C3), the browser's only when it is null (`CoreRuntimeProvider.test.tsx`), as the zone is the principal's `timeZone`, else the device's; it sends the catalog's messages as a `messages` input at start and after each `add` or `replace` (`createMessageCatalog`'s `subscribe`), and a changed manifest as a `manifest` input; its `Host` is the workspace's client (`clientHttp`, whose `onRead` puts each definition the core read into React Query's schema cache through `primeCollectionSchemas`, so the page's host blocks read none again), the router, the toaster, one confirm dialog at a time, the realtime bridge, `pickFiles` (files an upload block's own input chose, through `UploadPickContext`, else a detached file input), `saveFile` (a module route `GET` through `client.moduleRoute`, saved by an object URL; an `/api/<collection>/_export` or `/api/bulk-jobs/<id>/results` path with `query` and `accept` is `saveApiFile`, a `client.download` named by `Content-Disposition`, kn-dev spec p8/26 R26; an error answer is the JSON:API errors as a request's), `focus` (`@kn/blocks`' `focusNode`), and kn-dev spec p2/45's device ports, each offered in the context's `capabilities` only where the browser has it: `ink` always (`renderInk`), `scanner` where `scannerAvailable()` (`webScan`), `location` where geolocation exists and the page's Permissions-Policy allows it (`geolocationLocate`; the seeded `shell` profile says `geolocation=()`); `theme.apply` is a no-op, the shell's `ThemeProvider` draws the look). `coreWasm.ts`: the WASM bytes when a host has them (a test reads the committed file); else `@kn/ui-core` fetches its module. `setup-compiled.json`: a copy of the setup bundle's compiled contracts, written and checked by `scripts/catalog.mjs` (S2), since `src/**` never imports `mfe/**` (B7); a setup view is admitted against it, and its code loads only on a setup row. The provider reads it as its own lazy chunk (`loadSetupContracts`) with no `type: 'json'` import attribute: Vite's dev server answers a JSON import as JavaScript, which the browser refuses under that attribute (`setupContracts.test.ts`); a failed load reloads once, then is `NewVersionError`, and any failure to load the core is the route's error page, never a skeleton for good. `shellBlocks.tsx`: the shell's own view blocks (`SHELL_BLOCKS`, a literal table `scripts/catalog.mjs` reads for S1; no bundle), each joined to its contract in the generated `compiled.json`; `withShellBlocks(base)` adds them to the registry `ViewPage` gives every route view, setup row and builder preview. A key in no table, a module's included (kn-dev spec p4/16 C15: a module's UI is catalog views), is the core's `unsupported` node (`unknown-key.test.tsx`). `fileInput.tsx`: `kn.file-input` (kn-dev spec p6/09 C18), inside a `kn.record-form` the `field` prop's control as a file picker (`accept`): drawn by the core, its `model` is the form's control of `field` (`kn.record-control`'s; kn-ui-core counts `kn.file-input` among the form's field controls) and a chosen file is the node's `change {field, value}`; inside the standalone `RecordForm` it is the form's control through `useRecordForm`; the chosen file is read in the browser into the JSON text of `{name, mediaType, content}` (`content` standard base64 with padding; `mediaType` the file's `type`, else from `.csv`, `.json`, `.xlsx`, else `''`); a file over the smaller of `maxBytes` and the effective `client` setting `maxBytesSetting` names is refused before it is read (`shell.fileInput.tooLarge`, the server's `BULK_FILE_TOO_LARGE` words); descriptor `src/descriptors/file-input.ts`, test `file-input.test.tsx`. `documents.tsx`: `kn.documents` (kn-dev spec p6/12 C30), a record's generated PDFs (props `collection` and `record`, bound from the route): the list newest first with author emails when `users` is readable, Generate PDF only when `GET /api/document-template-options` answers a template (read only with `GENERATE_DOCUMENTS`; several open a picker; a fresh idempotency key per click), a viewer of `…/pages/{n}` images (`data:image/png` only), Download through `@kn/sdk`'s `download` saved by a revoked object URL, Delete after a confirm only with `DELETE_DOCUMENTS`; descriptor `src/descriptors/documents.ts`, test `documents.test.tsx`. `favorites.tsx`: `kn.favorites` (kn-dev spec p2/22 → Favorites; root `favorites-block`, `favorites-empty`), the caller's favorites in stored order, titles read once per collection (`filter[id][in]`), a record that read does not return hidden. `recentItems.tsx`: `kn.recent-items` (spec p1/11 → Home; root `recent-items-block`, `recent-empty`), the last records this browser opened (`src/home/recent.ts`), an entry answering `404` or `403` dropped. Both take no props; descriptors `src/descriptors/favorites.ts` and `recent-items.ts`, tests in `src/pages/AppHome.test.tsx` |
| `src/palette/` | The command palette (kn-dev spec p2/22): `CommandPalette.tsx` (Ctrl/Cmd+K and the header button, in both chromes; the combobox and listbox pattern) and `results.ts` (the manifest's routes, the active menu's links and favorites, grouped by source; slice 32 adds record results) |
| `src/chrome/` | `ImpersonationBanner.tsx` (kn-dev spec p10/14 R50: `role="status"` on every page while `/api/me`'s `meta.impersonation` names a staff user: "Acting as {user}, for {minutes} min, by {actor}", the mode, and the end action when this tab opened the impersonation; `auth/impersonation.ts` holds that token in tab memory only, never in storage), `safeMode.tsx` (`safe-mode-banner`, `open-safe-mode`; kn-dev spec p2/41), `SetupFallbackFrame.tsx` (the setup host's fallback frame), `setupOutlet.tsx` (`SetupOutlet`: the setup chrome's `main` and overlay rows, counted by the host; the manifest's `managedByGit` (kn-dev spec p2/37 R18) adds `managed-by-git-banner`, and under `block` the page sits in a disabled fieldset: presentation, the server's hook refuses the writes), `menus.ts` and `MenuItems.tsx` (kn-dev spec p2/22: a region's items, the area filter, the last resort, the one renderer), `AppChrome.tsx` (`chrome: app`: mark, workspace, the active `app` menu, the switcher (a choice writes the user's own `ui.nav.menu`; a user value naming no visible menu is removed), the palette, user menu), `Frame.tsx` (the one frame of the app, the portal and setup, kn-dev spec p8/36 R1–R6: sidebar, rail, or below 1024 px a bar whose menu button opens the same sidebar as a panel, `data-nav` `sidebar|rail|bar|none`; lent to the setup bundle through `@kn/shell-api/setup` as `Frame`, `FrameMenu` and `useFullPage`, which hides the sidebar for a page that needs the whole width; rules in `@kn/ui`'s `styles/frame.css`), `framePlace.ts` (`useFrame`: a part reads where it is drawn, and draws nothing where the bar already shows it), `frameState.tsx` (the own setting `ui.nav.collapsed`, group choices for the page session, the compact window), `Banners.tsx` (above the frame, sticky, its height in `--kn-banner-height`), `UserMenu.tsx` (Setup when the table has `core.setup`, else the first offered setup route (`setupEntry.ts`, kn-dev spec p9/13 R1: by category, then `sortOrder`; the setup menu's last resort and the fallback frame use it too); API tokens when it has `core.account.tokens` and `pat.self-service-enabled`, or self-service is off and the caller still holds a token; the row-driven radio groups `shell.theme-mode` (`theme-mode-<mode>`) and `shell.density` (`density-<value>`), each written to `/api/me/setting-values`, and `shell.switch-assignment` (`assignment-<id>`, kn-dev spec p9/02 C16, bounded by kn-dev spec p9/13 R18: below)), `assignments.ts` (the caller's live assignments, the bound, `fold`, `useSwitchTo`), `AssignmentDialog.tsx` ("All places…" and "Work here"'s profile choice), `WorkspaceSwitcher.tsx`, `parts.tsx` (skip links, `Brand` (shared with the setup chrome: the theme's logo for the resolved mode, `brand-logo`, `alt` and the name beside it `ui.brand.name`, else the workspace name; with no logo or on a load error the product mark, `brand-mark`), `main`, `BareChromeFrame`), `MenuCount.tsx` (a link's count badge, kn-dev spec p3/12 C10: below); kn-dev spec p8/27: `NewMenu.tsx` (the header's New menu: collections with `inNewMenu` the caller may create, each to `core.app.record-new`), `BarMenu.tsx` (the `bar` region, at most 5 icon links with a `MenuCount` badge read on its own, so `ui.menus.max-counts` never crowds it out; a count filter `op: isnull` takes a boolean), `ProfileDialog.tsx` (the `shell.profile` action: `GET /api/me`, one `PATCH /api/me` of the changed members the answer's `meta.editable` allows, then `ShellValue.refreshMe()`, which re-reads `/api/me` so `CoreRuntimeProvider` sends the core a new `context` for the zone and locale) |
| `src/slots/` | Slot assignments (kn-dev spec p2/34): `slots.tsx` holds the static `SLOT_COMPONENTS` table, `SlotItem` (one row in its own error boundary), `useRouteSlots` (the rows of a route that asks, by area and collection) and `ChromeSlots` (`shell.header`, `shell.overlay`; bundles reach it through `@kn/shell-api`) |
| `src/pages/` | `SetupHost.tsx` (kn-dev spec p2/41: the setup host, a lazy chunk reached through `@kn/shell-api`'s `SetupHost`; the copy catalog, the chrome view `core.chrome.setup` as a setup session of the core, the fallback frame), `ViewPage.tsx` (`shell.view`, below; `DraftViewBlocks` is `@kn/shell-api`'s `ViewBlocks`, `{area, base?, children}`: a setup draft in the builder's preview gets the setup registry), `viewBlocks.ts` (a security path: `setupRegistry`, the compiled table, the shell's blocks and every block the setup bundle exposes, each a lazy chunk loaded through the bundle loader the first time a node of its key is drawn, its messages added as defaults; `useSetupActions`, the record actions a drawn node's props name, loaded the same way); the shell's pages: `Chooser.tsx`, `LoginPage.tsx`, `AppHome.tsx` (the default home: nothing below the chrome but a visually hidden `h1`; a tenant's home is a view, spec p1/11 → Home), `AccessDenied.tsx`, `blocks.tsx` (`kn.record-*` route pages; a list route's deprecated `hierarchy` prop, read by `hierarchyMode.ts`, maps onto `@kn/blocks`' `kn.tree` (kn-dev spec p2/42 C5): `tree` makes it `HierarchyPage.tsx`'s tree beside the selected record, `scoped` a list filtered by `scopeFilter` over the tree's levels (`eq` on a later level's tie, `descendantOf` on a recursive one), and the home route's `hierarchy: tree` makes `AppChrome` keep `HierarchyFrame` (the tree of the route's `tree`, else the first `ui-hierarchies` row whose root level reads `collection`, its state under `<tree>:app`) beside every app page; `hierarchySelection.ts` is the frame's selection context; never a route or view name), `status.tsx` (loading, errors, not-found, unknown component, `BundleUnavailable`) |
| `mfe/setup/` | The setup bundle (`@kn/mfe-setup`, built to `dist/ui/setup/`): `exposes.json` (key → kind `chrome`, `action` or `block`, entry, export; never `page`, B10: a setup screen is a view of blocks; a block's catalog entry gets `bundle: setup`, and `ViewPage` loads the blocks a setup view's tree names, through the loader, only on a setup row), `messages/en.json` (every `shell.setup.*`, `core.*` and `setup.modules.*` message: a flat map, sorted keys, two-space indent, a final newline, plurals as `{one, other}`; `src/i18n.ts` exports it as `SETUP_MESSAGES`), `src/SetupChrome.tsx` (the `setup` chrome: a host around `@kn/shell-api`'s `SetupHost`, hub visits; no layout of its own), `src/chrome/` (the chrome view's blocks `kn.setup-frame`, `kn.brand`, `kn.setup-breadcrumb`, `kn.command-palette`, `kn.shell-slot`, `kn.user-menu`, `kn.setup-menu`, `kn.outlet`; kn-dev spec p2/41; the frame and menu are the app's own, `kn.setup-menu`'s `openGroups: current` opens only the current page's group, kn-dev spec p8/36 R11–R13), `shortcuts.ts` (pinned and recent entries), `api.ts` (the system resource types the blocks' own API calls name: the one file B12 lets name one), `parts.tsx`, `blocks/pages/collections/FieldListEditor.tsx` (kn-dev spec p8/36 R16–R20: `FieldsTable.tsx` beside the form from 1024 px (`core/useWide.ts`), a dialog below it and in the wizard; `?field=<name>`; `useDiscard.tsx` asks before leaving a changed field; `reorder.ts` sends one `PATCH` per moved field and writes the earlier ones back on a refusal, since `/api/operations` refuses `fields`), `core/` (`FieldDialog` (its `FieldForm` is the panel's form too; shared formula metadata editor and explicit sample values; prospective wizard checks wait for a saved collection; its Display section is `@kn/blocks`' `FieldDisplayEditor` for the chosen type, kn-dev spec p8/14 R27: `fields.ts` `displayFor` sends it cut to what the type takes, the collection page `PATCH`es it only when it changed (a cleared one is `null`), the wizard's definition carries it per field), `PicklistEditor.tsx` (a field's own values with an icon picker per row, R11, and `@kn/blocks`' Add countries, R28, merged by value), `fieldDisplay.tsx` (`core.fields.display`: the same editor as a `FieldEditor` over a `fields` item's JSON `display`, in `blocks/config/fieldEditors.ts`), `globalPicklistValues.tsx` (`core.global-picklists.values`, R28: a global picklist's JSON `values` as `PicklistEditor.tsx`'s `PicklistRows`, Add countries included; the seeded `core.config-editor` view names both in its `fieldEditors`), `FormulaSamples.tsx`, `fields.ts` (catalog storage-based formula input schema), `ValidationRules.tsx`, `profiles/grants.ts` (each grant tab's Save as record writes: spec p2/04), `signInLink.tsx` (`core.users.sign-in-link`: minted only on the admin's Create click, R17), `userApiTokens.tsx` (`core.users.api-tokens` and the `kn.user-tokens` block: a user's personal access tokens, kn-dev spec p2/01; the block takes `expiryChoices` as a prop), `userDelivery.tsx` (invite, reset and kn-dev spec p5/03's email verification, one confirmed issuer command each), `connectedApps.tsx` (kn-dev spec p5/08 C26: `core.connected-apps.secrets`, an app's secrets through `useIssuer()`, a new secret shown once in the dialog's own state with Copy, delete after a confirm, `SECRET_LIMIT_REACHED`, `PUBLIC_CLIENT` and `CONSENT_EXCEEDS_CALLER` as their own messages, hidden on a public app; `core.connected-apps.grants`, an app's grants newest first, `links.next`'s `page[after]` cursor, an active-only switch, revoke after a confirm; both need `MANAGE_CONNECTED_APPS`), `credentialTest.tsx` and `credentials.ts` (the vault, kn-dev spec p3/05: a test shows only its closed status and code; a credential type's schemas become field controls, its secret members p2/21's write-only control), `mfa.tsx` (kn-dev spec p5/05 C13: `core.users.mfa`, a user's factor through `useIssuer()`'s `listMfaFactors`, a confirmed `resetMfaFactor`, `403 REAUTHENTICATION_REQUIRED` offering `reauthenticate()` (a `prompt=login` sign-in back to the page), then "Also reset the password"), `deviceSessions.tsx` (kn-dev spec p8/03 R50: `core.users.sessions`, a user's device sessions through `useIssuer()`'s `listDeviceSessions` and a confirmed `deleteDeviceSession`; `core.users.sign-out-everywhere`, one confirmed `signOutEverywhere`; both need `MANAGE_USERS`), `mfaRule.tsx` (C14: `core.auth-methods.mfa-rule`, the `mfa` rule as a choice, a `FieldEditor` for `kn.config-editor`'s `fieldEditors` and a view block inside `kn.record-form`; its `ACCEPT_AMR` equals `auth-method-mfa.v1`'s enum, tested), `actions.ts` (every record action: `core.users.*`, `core.collections.delete`, `core.profiles.edit`, `core.profiles.copy`, `core.credentials.test`, `core.connectors.test`, `core.connected-apps.*`), `connectorTest.tsx` (kn-dev spec p10/16 R38: `core.connectors.test`, one confirmed `POST /api/connector-tests` naming the connector, its credential, operation and inbound parts shown as closed words only; needs `MANAGE_CONNECTORS`; the seeded `core.connectors.edit` view names it in `kn.config-editor`'s `actions`)), `blocks/config/ConfigEditor.tsx` (`kn.config-editor` 1.3.0: `fieldEditors` maps a field to a component key with code in `blocks/config/fieldEditors.ts`, passed to `RecordForm` as its field's `editor`; `startValues`, a new item's starting field values; `columnLayout`, `filters` and `defaultSort`, passed to the list as `kn.record-list`'s; every list a Provenance column and every item a provenance line with the "Modified" badge, from the config items API joined by `recordId` (`blocks/config/provenance.tsx`, kn-dev spec p2/33 R32, R33; a refused read leaves the column empty); on an item, `readOnlyFields` shown as text above the form (a system-maintained id the form never holds) and the record actions `actions` names as buttons, each hidden by its own `visible`; kn-core's `core.connected-apps.edit` view uses both; kn-dev spec p2/19 R14: while `RecordForm`'s `onDirtyChange` says the form is dirty, the shell's `Leaving` (`src/router/editing.tsx`, kn-dev spec p8/45 R4, R5) asks Keep editing or Discard before another path and the browser asks before unload; a save or a query-only change never asks; it keeps no draft, since a form may hold a secret), `blocks/config/CredentialEditor.tsx` (`kn.credential-editor`: one tenant or platform credential by `resource` and `id`, from the type's schemas; the page's one `h1` is the create title or the credential's label, the form's title an `h2`; a blank secret keeps the stored one, Clear sends `secret: null`; Test and Delete) and `blocks/config/PlatformCredentials.tsx` (`kn.platform-credentials`: the platform list, embedding the editor's `CredentialForm`), `blocks/config/ConfigGit.tsx` and `configGit.ts` (`kn.config-git`, kn-dev spec p3/15 C15: the six local `config.git.*` settings saved as tenant values, the credential first, picked from the credentials of its definition's `x-kn-ref` `credentialTypes`; Save to git after a confirm showing the repository, base branch and save branch, one `POST /api/config-git-pushes`; the push list polled every `PUSH_POLL_MS` while a row is live; the drift job's latest run for `MANAGE_WORKFLOWS` readers only, linked through the `scheduledJobRoute` prop), `blocks/notify/EmailTestSend.tsx` (`kn.email-test-send`, kn-dev spec p5/12 C14: one `POST /api/notify/email-messages` of the `templateKey` prop (default `notify.relay_test`) to a recipient that defaults to `/api/me`'s email, then the message read every `POLL_MS` for at most `POLL_LIMIT_MS` until `SENT` or `FAILED`, its status, `relay` and only the code that starts `lastError` in a `role="status"` region; no Send without `SEND_EMAIL`, "queued" and no read without `VIEW_EMAIL_LOG`), `blocks/sandboxes/Sandboxes.tsx` and `sandboxes.ts` (`kn.sandboxes`, kn-dev spec p6/03 → The setup page: `GET /api/admin/sandboxes` newest first, polled every `POLL_MS` while a row is `PROVISIONING` or `ARCHIVING`, `failure.code` with its `setup.sandboxes.code.*` message; New sandbox (`name`, `description`, `copyConfig`) with each refusal at its pointer, `409 unique`'s `meta.conflicting` named; Refresh only for the owner (`requestedBy` is `/api/me`'s id): `refresh-plans`, the plan through the packages page's `PlanView` plus access, `touchesAdministrators`, `rebound` and the exclusions, Apply with the digest behind the destructive tick, `PLAN_STALE` plans again; Archive after `PrivilegedConfirm` naming the slug; writes hidden without `MANAGE_SANDBOXES`), `blocks/reporting/Reporting.tsx` (`kn.reporting-setup`, kn-dev spec p11/07 R24, R25: the profiles against the five report permissions, `reports.ai.*`, the limits, the outside domains, and `SlowestReports.tsx` over `GET /api/admin/report-usage`; a screen over rows that exist: Save writes each changed grant or tenant setting value on its own and goes on after a refusal, which shows at its control; what is left is what differs from the rows read again after a Save; `reporting.ts` holds the keys and the checks, a limit's most being its inherited value, read from the setting's `chain` only where the tenant has its own), `testing.tsx` (`renderSetup`: the shell harness with the bundle's source; `renderBlock`: one block as a view node; `renderScreen`: a seeded setup view's blocks as a route's page, so a test sees navigation) |
| `mfe/setup/src/blocks/` | The setup bundle's view blocks (`block` exposes, one lazy chunk). `pages/collections/CollectionPages.tsx` is `kn.collection-pages` (kn-dev spec p8/38): a collection's slot assignments as they resolve, with add, change (`AssignmentForm.tsx`, which offers only what the slot takes), turn off and remove. **A setup screen is a view of blocks** (kn-dev spec p2/41): kn-core seeds each setup route as a `view` target over blocks, so a tenant rearranges a setup screen as data. The view builder of spec p2/35 under `builder/` (`recordPage.ts`: a record page (`kn.record-detail`) or record form (`kn.record-form`, spec p2/34 R11) read from its definition as kn-core's `is_record_page` reads it, its fields in the palette (`kn.record-field`, or `kn.record-control` for the fields a form can hold) and on the canvas, a record to preview, and Assign (`AssignOffer.tsx`, kn-dev spec p8/38 R9-R15), there whenever the view is published: the bar says who sees the view, and Assign writes the collection's `detail.page` or `form.page` row of `ui-slot-assignments` for everyone or for each chosen profile, one after another, in the view's area, R16 (every lookup is by slot, collection, area and profile; a new setup row's name adds `.setup`, a profile's `.<profile>`, and a taken name gets `-2`); `formFromDetail` is "start from the detail page": sections and fields become a form's sections and controls, and every field the form must supply is added; `RecordPageStart.tsx` is `kn.record-page-start`, the collection page's "Record page" and "Record form" steps by `slot`, always of area `app`: the assigned view, else the collection's own `tenant.record-page.<collection>` or `tenant.record-form.<collection>`, else a new page from the workspace core's default record page (`CoreRuntime.defaultRecordView(schema, 'fields')` through `CoreRuntimeContext`, `corePage`; kn-dev spec ops/ui-ledger R23) or a new form from the detail page (its assigned view, else the generated one); the builder's "Start from the detail page" redoes that on a form as one undoable edit; `kn.view-new` and the record-page step offer the active view templates (kn-dev spec p8/33 R12–R14: `templates.ts`, `TemplatePicker.tsx`; the core fills, `CoreRuntime.fillViewTemplate`); `store.ts` holds the draft outside React, in `@kn/blocks/design`'s `EditSession` (kn-dev spec p8/45: undo, the tab's draft, the leave question and the conflict dialog, the edited words included), so a selection repaints two nodes; `config/ConfigHistory.tsx` is its history, as every config item's; `Preview.tsx`'s stage is never blank (spec p2/35 R26): a `$route` value or a record the author has not given stays missing, as the runtime treats it, and the page draws, and the values the author gives are kept in the tab's `sessionStorage` by workspace and view (R27); `@kn/blocks/design`'s `StageSurface` is the stage's editing layer (R29–R31, R33): a hover outline with the node's name, the selection's toolbar (the inspector's moves, duplicate, delete and a drag handle), the drop line while a drag is over the stage (`stageDrop.ts`: the target from the nodes' boxes alone; `edits.ts`'s `dragging` says what a drag carries, since a browser hides it until the drop) and an in-place text field for a prop its descriptor marks `x-kn-inline`; it takes no pointer except on its own controls and never moves a node; `model.ts` is the tree; `edits.ts`'s `slotAccepts` reads a slot's `accepts` (kn-dev spec p2/44 R3): the palette offers only the keys the click place takes, a click adds to the selection's first slot with room that takes the key, and a drop or move into a slot that refuses the key toasts `core.builder.slotRefuses` and changes nothing; every view opens on the live design surface (R4, R25: `Preview.tsx`'s stage is the core's own drawing, `builder-stage`, and `Canvas.tsx`'s `Outline`, `@kn/blocks/design`'s with a node's problem and its upgrade as the builder's own extras, the node tree by name; the builder holds no renderer of its own); `kn.tabs` and `kn.accordion` draw every child on the stage (the slots marked `x-kn-design: expand-all`, R8); A `$message` prop's text is edited in place in the inspector (kn-dev spec p2/41 → Copy): a save writes each edited `ui-messages` row of the author's locale (`PATCH` the row, or `POST` a locale variant) first, then the view's `PATCH`; a refused copy write shows at its field and stops the save; what was written before it stays written, and a save of words alone writes no version of the view, kn-dev spec p8/45 R8a); `config/` and `routes/` (spec p2/19, p2/33); `pages/`, the blocks the setup pages became (spec p2/41): `hub/` (`kn.setup-stats`, `kn.setup-directory`), `wizard/` (`kn.collection-wizard` holds the draft in block context and the host's draft port, `kn.collection-wizard-step`, `kn.collection-basics`, `kn.collection-review`, and the submit action `core.collections.create`), `collections/` (`kn.collection-header`, `kn.field-list-editor` in record or draft mode, `core.collections.delete`), `profiles/` (`kn.grant-matrix` by `scope`, or in the wizard's draft; `kn.profile-header`; `core.profiles.edit`, `core.profiles.copy`), `components/` (`kn.component-spec` by `section`, `kn.dependants-list` from the config graph), `resources/` (`kn.collection-cards`), `search/` (`kn.search-settings`: kn-dev spec p2/32 → §9.7), `recovery/` (`kn.admin-changes`: the admin set's changed package rows, each diffed against `…/packaged` and reset through `config-item-resets`), `themes/` (`kn.theme-editor`: spec p2/23's editor over `ui-themes` and `ui.theme.active`), `packages/` (`kn.packages`, kn-dev spec p2/36 R23, R24; `PlanView.tsx` is its plan rendering, shared with `kn.sandboxes`: a picked bundle read by `@kn/sdk`'s `readBundle`, planned with destructive steps and kept changes apart, applied only from a fresh unblocked plan with the destructive tick; a plan or apply answered `503` with `Retry-After` is sent again in the client's read-retry window, `retryBusy`, R28; export packs a sealed bundle with no seeds; history from `config-applies`; `model.ts` holds the rules). `modules/` (kn-dev spec p4/09: the modules pages, placed by kn-core's seeded views `core.modules*` and `core.module-registry*`; `model.ts` narrows the server's answers and holds version order, `version.ts` is the one read of a version's opt-in `manifest` and `package`): `kn.module-versions` (a store's versions by `scope`, grouped by module, newest first; fetch or register by URL with each refusal at its field; Install, Upgrade or the installed badge from the tenant's installs; Delete, Withdraw and Restore after a confirm, none on a distribution version), `kn.module-plan` (one `POST /api/tenant-module-plans` per input, every section as the server stated it, never a reworded disclosure; the consent dialog names the module as text, its checkbox starts unchecked and resets with the plan, one apply per confirm with the plan's digest; `PLAN_STALE` plans again and shows the notice), `kn.module-header` (status, last error, Disable, Enable or Retry, Check health, Upgrade to a higher version, Uninstall; `useInstall` is the page's shared install read, polled every `SETTLE_POLL_MS` for at most `SETTLE_POLL_LIMIT_MS` while a notice is undelivered), `kn.module-contents` (one `section` of what the version declares; a route's public URL `/{slug}/modules/{moduleId}{path}` as text; ports among the tenant's installs, at most `PORT_INSTALL_LIMIT`), `kn.module-settings` (the package's `module-settings.json` through `JsonSchemaForm`; Save sends the whole object), `kn.module-resources` (one config-items read per packaged type, `filter[provenance]=module:<id>`, with `ownership`), and `deadLetters.tsx` (the record actions `core.modules.dead-letter-replay` and `-discard`, in `core/actions.ts`; both return to the route two segments up). None holds a token (`tokens.test.tsx`), and every control for a write is hidden without `MANAGE_MODULES` (`MANAGE_TENANTS` on the platform scope) while the server decides. Their copy is the `setup.modules.*` keys of `messages/en.json`; `pages/confirm.tsx` takes a block's own `testIds` and `renderError`. `flows/` (kn-dev spec p3/13): its own entry `flows/index.ts`, so the canvas libraries load only with it; `kn.flow-designer` (a new flow by `mode: new`, else the editor: Design, Settings, JSON, Runs and History tabs over one `@kn/blocks/design` `EditSession`, kn-dev spec p8/45; Save is one `PATCH` of the changed attributes and the layout with `If-Match`; Test runs a test run only on a saved, clean flow), `kn.flow-run` (one run polled until final, its steps on the pinned version's read-only canvas, cancel and the two retries) and `kn.job-runs` (a scheduled job's runs and Run now). The pure rules are `document.ts` (the definition: machines, paths, rename, delete with its predecessors, copy and paste), `layout.ts` (positions and the dagre layout), `parameters.ts` (a tool's parameters as values or paths), `paths.ts` (the JSONPath suggestions), `problems.ts` (a refusal's errors on their states) and `draft.ts` (what is edited of a flow and the session's port), each with its tests; `test/fixtures/flow-corpus.v1.json` is kn-protocol's corpus, read by `document.test.ts`. `documents/` (kn-dev spec p6/12 C32, C33): its own entry `documents/index.ts`; `kn.document-template-editor` edits one `document-templates` item (seeded on kn-core's `core.document-templates.edit`): the page setup, the header, body and footer on a page-sized canvas with the margins drawn, a palette of C4's blocks and of the static `grid` (kn-dev spec p6/18 R23: `GridInspector.tsx`, a keyboard map of the cells and the tools for the selected ones, over the pure `grid.ts`), each block's form with inline runs (no Lexical: the stored inline list is edited directly), a field picker of the readable fields one hop through references (`fields.tsx`), the table editor (sources from the root's related lists), C4's condition builder, an image picker that uploads a PNG or JPEG as a `document-assets` item, Settings and History tabs; Save is one `PATCH` of the changed members with `If-Match`; the preview posts the working copy to `/api/document-previews`, one page a request, through `@kn/blocks/design`'s `PagePreview`; a `400` from either marks its blocks by pointer (`model.ts` `itemPointer`, `within`); test `document-template-editor.test.tsx`; `kn.document-template-new` (`NewTemplate.tsx`, kn-dev spec p6/17 R36, on `core.document-templates.new`) asks what to make (Design a document, the default, Design a form (kn-dev spec p6/18 R22) or Use a PDF form; not asked without the prop `formEditRoute`), a name, a collection (`useCollections('app')`) and a key that follows the name until typed (`model.ts` `deriveKey`), posts an inactive template whose body is one paragraph holding the name (`newTemplate`), or for a form `form-templates/NewFormTemplate.tsx`'s signer and its PDF (`createFormTemplate`) or first layout (`createDesignedForm`), and opens that kind's editor, each refusal at its field; Cancel opens that kind's list (`listRoute`, `formListRoute`); test `document-template-new.test.tsx`. The canvas, palette and inspectors are one block editor with a profile (kn-dev spec p8/45 R26: `profiles.ts` says which blocks, inlines and members a document, a form or a mail takes, and a test holds it to kn-protocol's `profiles.json`; `useBlockEditing.ts` is the selection and its edits; an editor gives the forms of its own blocks through the context's `forms`). Its edit session (`useTemplateDraft.ts`: undo, the tab's draft, the leave question and the conflict dialog of kn-dev spec p8/45), condition builder, path pickers and `SamplePicker` are shared with the form editor. `form-templates/` (kn-dev spec p6/17 R37–R39): its own entry `form-templates/index.ts`; `kn.form-template-editor` edits one `form-templates` item (seeded on `core.form-templates.edit`). The shell never opens or draws the PDF: `inspection.ts` posts it to `/api/form-template-inspections` and shows the page images core answers, one page per request, kept under the PDF's fingerprint. `PageCanvas.tsx` draws a box per field in percent of the page (a place is PDF points from the top left, 1-based page): drag to move, resize or draw, arrows and Shift+arrows on the page's one tab stop, or numbers. `FieldList.tsx` lists the PDF's fields that are not on the form yet first. `model.ts` holds the pure rules: radio boxes of one PDF field become one `choice`, checkboxes that differ in the last index with distinct on values are offered as one, a rename follows into rules and writes, and `newEdition` moves boxes by PDF field name; its marks are the draft's own `place` objects, so an edited box is no longer marked. The preview is asked for with a button, since each request carries the PDF. A form designed as a layout (kn-dev spec p6/18 R24–R26) has the block canvas in place of the page image and no upload: `LayoutDesign.tsx` (the fields with no box first, each placed by a drag or its Place button; the forms of the answer blocks), `layout.ts` (pure: which boxes a layout has and lacks, and the boxes that follow a field's rename, type, options and removal), and `FormPreview.tsx`'s `LayoutPreview`, which follows the edits and, for the saved form, offers to draw it again when an image or theme changed. `NewFormTemplate.tsx` is the form half of the New page (R36), drawn by `documents/NewTemplate.tsx`. Tests `form-template-editor.test.tsx`, `form-layout-editor.test.tsx`, `layout.test.ts`, `model.test.ts`, `new-form-template.test.tsx`. `mail/` (kn-dev spec p8/45 R37–R39): its own entry `mail/index.ts`; `kn.message-template-editor` edits one `message-templates` item (seeded on `core.message-templates.edit`): the subject, the blocks on the shared canvas with the forms of a mail's own ones (`forms.tsx`: a name is picked from the template's variables) or the HTML, the variables (`Variables.tsx`: a rename follows into the blocks, `mail.ts` `renameVariable`), the settings (`Settings.tsx`: the categories and channels are the workspace's rows) and a test send (`notify/EmailTestSend.tsx`'s `TestSend`, of the saved version with the sample values). `MailPreview.tsx` is the only file that takes a preview's HTML, which passed no sanitizer: it goes into `HtmlDocument`'s frame alone, and `mail.test.ts` scans for another. Write HTML instead takes the `source` a preview answers; back to blocks starts empty. `kn.message-template-new` is its New page. Tests `mail.test.ts`, `message-template-editor.test.tsx`. `mfe/setup/src/esm/with-selector.ts` replaces the CommonJS `use-sync-external-store/shim/with-selector` (zustand's, under `@xyflow/react`) in the setup build, through an alias in `mfe/setup/vite.config.ts`: its `require` of React would throw in the browser (B13). A block takes route names, collection names and choices from props (`pages/props.ts`), never from a constant (B12). Every privileged confirmation goes through `pages/confirm.tsx`, which names its target as the server returned it (R19). `define.ts` joins a block's code to its contract in the generated `compiled.json` (`pnpm run catalog`), since runtime code never reads a descriptor. |
| `src/router/recordActions.tsx` | `WithRecordActions`: a page's first-party record actions, merged into its `BlocksProvider` (a security path) |
| `@kn/shell-api`, `@kn/mfe-vite` | kn-sdk-web's packages (kn-dev spec p4/08 C19), `workspace:*` like the other `@kn/*`. `@kn/shell-api`'s root is the shell's hooks (workspace, permissions, route table, navigation, collections; no module contract since kn-dev spec p4/16 C16); first-party members (messages, issuer, chrome parts, `SetupHost`, `ShellApiProvider`) are `@kn/shell-api/setup`. `@kn/mfe-vite`: `knMfe`, `knShellHost` (facades, the import map with no scopes, `Kn-Script-Hashes`, `virtual:kn-bundle-map`), the shared list and `packModule` |
| `catalog/renderer-web.json` | The web renderer's manifest (kn-protocol `renderer-manifest.v1`, kn-dev spec ops/ui-portability R13), generated by `pnpm run catalog` with the catalog: the keys this build draws per placement, from `@kn/blocks`' compiled view table, `SHELL_BLOCKS`, the setup bundle's `exposes.json`, `PAGE_REGISTRY`, `SHELL_RECORD_ACTIONS`, `SLOT_COMPONENTS`, and the `ui-menus` actions `UserMenu.tsx` handles. `catalog.mjs --check` fails when it is stale (S5); kn-dev's `scripts/ui_portability.py` fails CI unless the catalog's claims equal it (R14) |
| `src/account/` | `ChangePassword.tsx` (`shell.change-password`, through the issuer client; above the form the email row), `VerifyEmail.tsx` (the account page's email row, kn-dev spec p5/03: the address and "Verified" or "Not verified" from `GET /api/me`'s `emailVerifiedAt`; while not verified, "Send verification email" calls the issuer client's `requestEmailVerification` (`POST {issuer}/email-verifications` with the caller's own `userId`, a `BEARER_ISSUER_PATHS` entry), then shows "Check your inbox", or the refusal's `detail` (`429`, `409`; a `409` re-reads `/api/me`); copy `shell.account.email.*`; test `verifyEmail.test.tsx`), `ApiTokens.tsx` (`shell.api-tokens`: the caller's personal access tokens through `/api/me/tokens`, kn-dev spec p2/01; a minted token lives only in the page's state; its messages, `API_TOKEN_MESSAGES`, sit in the lazy chunk and join the catalog when it renders; with `KN_MCP__USE` or `KN_MCP__ADMIN` the created-token dialog adds `api-token-use-with`, kn-dev spec p5/22 C16; with both, `api-token-use-with-address` chooses kn-mcp's user address (the default) or its admin one, kn-dev spec p8/41 R29), `useWith.ts` (that section's snippet: an HTTP MCP client's configuration with the chosen kn-mcp endpoint and the minted token, rendered as JSON from `mcp-clients.json`, a symlink to kn-protocol `cli/mcp-clients.json`; computed from the dialog's state, never stored), `AppConsents.tsx` (`shell.app-consents` on the route `core.account.apps`, kn-dev spec p5/09 C14: the caller's consents through the issuer client's `listAppConsents` (`GET {issuer}/app-consents`, every `links.next` page, at most 20), each app's name, its scopes as text (`shell.appConsents.scope.*`; an unknown scope as itself) and the approval date, Withdraw after a confirm (`withdrawAppConsent`; a `404` re-reads); `APP_CONSENT_MESSAGES` in the lazy chunk; test `appConsents.test.tsx`), `DeviceSessions.tsx` (kn-dev spec p8/03 R48, R49: `shell.device-sessions` on `core.account.devices`, the caller's device sessions through `listDeviceSessions` (every `links.next` page), the platform read from `userAgent` by `describePlatform` (the raw string as the title), "This device" for `current`, Sign out after a confirm (`deleteDeviceSession`; the `current` row's signs the shell out), Sign out everywhere else (`signOutEverywhere(self, false)`); `shell.device-approval` on `core.account.devices.approve`, the RFC 8628 verification page: the code from `?code=` or typed, normalized, Approve or Deny through `decideDevice`, the client's name in the outcome; copy `shell.account.devices.*`, `DEVICE_SESSION_MESSAGES`; test `deviceSessions.test.tsx`). `ApiTokens.tsx`, `useWith.ts`, `DeviceSessions.tsx` and the symlink are security paths |
| `src/search/` | Record search (kn-dev spec p2/32 → §9.10): `search.ts` (`useRecordSearch` over `@kn/sdk`'s `search`, `useDebounced` (300 ms), `groupHits` by collection in rank order, `hitRoute` through `navigation.recordRoute`, `SEARCH_ROUTE` = `core.app.search`); `SearchResults.tsx` (`shell.search-results`: the `q` query parameter, `SearchBox`, one region per collection named by its display name, an alert on failure, never "no results"). `src/palette/CommandPalette.tsx` adds one record group per collection after the manifest's groups, mounted only while the dialog is open, an "All results" link to `core.app.search` and an error line on failure. The client holds no copy of the minimum query length |
| `src/home/` | Gone (kn-dev spec p8/27 R1, R8): Home is the seeded view `core.home` the core draws; recents are the own setting `ui.recent`, written by the core. `shell.app-home` stays for a route override and draws nothing. `kn.recent-items`, `kn.favorites` and `kn.inbox` are `@kn/blocks` nodes |
| `src/shell/` | `context.tsx` (`ShellValue`, `useShell`, `hasSystemPermission`), `shellApi.tsx` (`@kn/shell-api`'s value), `collections.ts` (the shell's collection lists, read by their unique `name` with `@kn/sdk`'s `fetchAllByKey`: each collection once while others are defined or deleted), `permissions.ts` (boot's permissions in `@kn/sdk`'s shape) |
| `src/theme/` | Themes and user settings (kn-dev spec p2/23 → Shell). `apply.ts` (`toTheme`: the manifest's `ui-themes` row checked whole, complete `#rrggbb` maps or no theme, an absent optional token (`info`, kn-dev spec ops/ui-ledger R3) being the mode's built-in value; `applyTheme`/`applyThemeFor`: the resolved mode's map, and the row's `tokens.scale` (kn-dev spec ops/ui-portability R35, R36; `@kn/ui`'s `toScale`, a malformed scale is the built-in one), and its `tokens.chart` palette (kn-dev spec p2/43 R34; `@kn/ui`'s `toChartPalette`, an incomplete one is the built-in palette, applied with `applyThemeChart`), through CSSOM, never a style element; `storeTheme`/`readStoredTheme`: `kelta_theme:<slug>` in the row's shape, the scale under `tokens`, cleared by sign-out), `mode.ts` (`data-theme` on `<html>`; effective mode = `ui.theme.mode`, else the theme's `defaultMode`, else system; `kelta_theme_mode` is only a warm cache, rewritten after boot, never pushed up), `density.ts` (`data-density` on `<html>`: `ui.density`, else the theme's, else `normal`, kn-dev spec ops/ui-ledger R20), `settings.ts` (`writeOwnSetting`: `POST /api/me/setting-values`, on `409 CONFLICT` `PATCH` its `meta.id`; `removeOwnSetting`: `GET ?filter[key]=`, then `DELETE` a value the predicate calls stale), `firstPaint.ts` (the entry module's first statement: cached mode plus the URL workspace's stored theme), `provider.tsx` (`ThemeProvider` in `Workspace` and the test harness, `useTheme`: applies on every change of mode, theme, density or `prefers-color-scheme`; a choice applies at once and is written, a failed write is silent) |
| `src/i18n/` | `messages.ts`: the shell's English messages, `MESSAGES` (ui, blocks, auth, boot, shell) and `createMessageCatalog` (bundles `add` theirs; the setup host's data catalog `replace`s, kn-dev spec p2/41), `messageResolver` (a view's `$message`); `messages.test.ts` checks every key the code uses has one (the approval copy, `APPROVAL_COPY_KEYS`, is kn-core's data: allowed by name); `catalog.ts` (`readMessageCatalog`: a `ui-message-catalogs` document's messages, for boot's app copy and the setup host) |
| `src/testing/` | Test fakes (storage, fetch, ID tokens, navigation; `realtime.ts`: a scripted socket and a manual clock) and `shell.tsx` (`renderShell` on the seed routes with a fake API, `renderWithShell`); excluded from coverage |
| `test/fixtures/` | Copies of kn-core's seed `ui-routes`, `ui-setup-categories`, `ui-menus` rows and the chrome view `core.chrome.setup`, and kn-protocol's `component-contract-vectors.json` (`check-catalog.test.mjs`); `README.md` says how to refresh them |
| `src/static.css` | First paint in the system theme; reveals the start-up notice after 15 s |
| `src/styles.css` | Tailwind, `@kn/ui`'s theme tokens and `@kn/blocks`' sources |
| `docker/entrypoint.sh` | Validates `KELTA_AUTH_ISSUER_URI` and `KN_SHELL_CLIENT_ID`, writes `/tmp/kn-shell/config.json`, starts nginx; `docker/entrypoint.test.sh` checks it |
| `scripts/check-bundles.mjs` | The build checks B1–B6, B8, B9 (B9: no chunk holds a descriptor, kn-dev spec p2/09 S3; B7 is Biome's `noRestrictedImports`), B13 (bundle code reads no `process.env` and holds no bundler `require` shim: the browser has neither, kn-dev spec p3/13 D26), and the end-user JavaScript budget; B5 also refuses, in a walked chunk, any lucide-react per-icon module outside `@kn/ui`'s static chrome set (read from `Icon.tsx`'s `lucide-react` import, `chromeIconModules`) and Lucide's `dynamicIconImports` (kn-dev spec p8/14 R7: every other icon is a lazy chunk); B4 refuses any `scopes` in the import map (kn-dev spec p4/16 C15: the `/ui/modules/` scope, B15 and B16 are gone with module code UI); `check-bundles.test.mjs` gives each a failing fixture |
| `src/descriptors/`, `mfe/setup/src/descriptors/` | The component descriptors (kn-protocol `component.v1`, kn-dev spec p2/09) of the shell's own pages (`shell.*`), record actions and view blocks (`kn.file-input`) and of the setup bundle's blocks and record actions (`kn.*`, `core.*`): a new block or record action key gets its descriptor in the same PR (S1). `authorPermission` (kn-dev spec p2/41 R16) is what an author must hold to place the entry, and `x-kn-writes` marks a prop whose literal value names what the block writes; `mfe/setup/src/descriptors/types.ts` spells both until @kn/sdk's generated types do. No runtime code imports them (Biome `noRestrictedImports`, B9) |
| `catalog/components.json` | The component catalog of this build, generated by `pnpm run catalog` (`scripts/catalog.mjs`) from `@kn/ui/catalog.json`, `@kn/blocks/catalog.json` and the two descriptor directories: core's `components` record file, sorted by key, canonical pretty form. Committed; the one copy: kn-core's `metadata/system/records/components.json` and kn-protocol's `packages/core/records/components.json` are symlinks to it (kn-dev spec ops/monorepo D6). `pnpm run build` runs `catalog.mjs --check` first: S1 (every registry key, shell view block and exposed page, action or block has a descriptor with the right placement, no orphan, no key in two sources), S2 (fresh, component.v1's rules, `surface`/`renderers` per kn-dev spec ops/ui-portability R1–R3: a setup expose's entry is generated `surface: authoring`, `renderers: ["web"]` beside `bundle`, every other placed descriptor writes `runtime` and `["web"]`; both `compiled.json` files fresh), S4 (every seeded component route names a `route` entry) and S5 (`renderer-web.json` fresh); `check-catalog.test.mjs` gives each a failing fixture |
| `nginx.conf` | `/ui/shell/assets/` and `/ui/setup/assets/` immutable (missing: 404), `/ui/shell/flags/` (the icon set's flags, kn-dev spec p8/14 R7: one SVG per code of kn-protocol `ui/icons/icon-set.json`, which `vite.config.ts`'s `shellFlags()` copies from `flag-icons`; not hashed, missing: 404), `/ui/setup/ui-manifest.json`, `/ui/shell/config.json` and every page `no-cache`, nothing else under `/ui/`; pages send the build's `Kn-Script-Hashes` include |
| `Dockerfile` | The image: build on Node, serve on unprivileged nginx, both pinned by digest. The build stage lays out `/etc/kn-shell` with its modes (no `COPY --chmod` into a directory the base image lacks); the last step checks, as the runtime user, that every added path is readable, so a bad image fails its build, not its start |

The edge serves the shell on the Kelta origin (routes `shell.root`, `shell.assets`,
`shell.setup`, `shell.pages`; upstream `kn-shell` = `KN_SHELL_URL`) and sets the security
headers (the `shell` profile: CSP with Trusted Types, `script-src 'self' {scriptHashes}`). This
image sets none of them; it sends only `Kn-Script-Hashes`, which the edge reads and strips.

## Idioms

- Shared UI refresh (`kn-dev/specs/ops/ui-refresh.md`): setup's desktop sidebar reads the same permitted route/category metadata as the hub. Shared tokens and primitives own colors, controls and tables. The `@kn/*` packages are `workspace:*`, so an edit in `kn-sdk-web/` shows in the next build here.

- `kn.record-list` route pages draw the shared core's list (kn-dev spec p8/34): `pages/blocks.tsx` opens `{component: {key: 'kn.record-list', props}, params, query}` with the row's `params` as props (scoped: the branch's filter appended to `fixedFilters`), keyed by route and props, not the query; the list writes its state with `routeQuery`, which replaces the history entry's query and keeps other parameters. A param the catalog schema refuses (a malformed `fixedFilters` entry, `defaultSort`) shows `view-node-page-error` and reads nothing. Without `title` the `h1` stays the collection's name; the row's own `title` is not used, since generic rows such as `core.app.records` have one.

- The form routes the core draws: `RecordFormPage` reads the definition when no `form.page` view is assigned, and opens the core's `kn.record-form` component target (`pages/blocks.tsx` `CoreRecordForm`: the row's `params`, the path's parameters, the address's query) in place of the React `RecordForm` for a create whose `relatedLists` has an `onCreate` entry (kn-dev spec p8/32 R4c), and for a create or an edit of a collection with a served `derive.expression` (p8/16 R19: only the core previews derived values). Every other form is the React one. `CoreRuntimeProvider` gives the core a random `context.seed` (32 hex digits, R17), so idempotency keys differ between page loads.

- Drawers and the address (kn-dev spec p8/28 R13, R14a): `router/address.ts` `useAddressWriter` is every page session's `CoreView` `onQuery`. A list's write replaces the entry's list parameters and keeps the rest; a drawer's effect (the core sends `history`) changes only `panel` and `panelValue`: `push` navigates to a new entry marked `knPanel` in its location state, `pop` goes back when the current entry is marked, else replaces, `replace` replaces. Only the page's own session has an address and gets the query at `open`: the route's view (`ViewPage`), its assigned `detail.page`/`form.page` view (`AssignedView addressed`) and the default record page (`DefaultRecordView`, the `recordPage` target's `query`); a view in a slot item has none. `router/effects.ts` `withoutPanel`: a change of only `panel`/`panelValue` on one path is the same page (no announcement, no heading focus; `effects.test.tsx › a panel change is the same page`). The split view's compact Back entry is the renderer's own `pushState`; a drawer opened over it sits on top and Back closes the drawer first.

- A report's page (kn-dev spec p11/02): `pages/ReportPage.tsx` (route component `kn.report-page`, a lazy chunk) opens the core's `reportPage` target with the path's `id` and the address's query; the route `core.app.report-draft` (`/app/report-drafts/:id`, kn-dev spec p11/03 R41) is the same component with the prop `draft`. The core's `routeQuery` with history `parameters` replaces every `p.` parameter of the address and keeps the rest (`router/address.ts`), as a new entry, so Back returns to the values before. Tests `router/address.test.ts`, `pages/ReportPage.test.tsx`. The shell names the core's capability `save-files`, so the page has a Download menu (kn-dev spec p11/05 R27); `?file=<id>`, from a mail's link, offers that file.
- The report builder (kn-dev spec p11/04): `/app/reports/new` and `/app/reports/:id/edit` are seeded views over `kn.report-builder` (`@kn/blocks`, a lazy chunk; B5 keeps it out of the end-user walk). The shell names the core's capability `report-builder`, asks before an address change or a closed tab drops unsaved work (`src/router/editing.tsx`, `shellEditing`, which every `EditSession` uses), and sign-out clears the drafts kept in `sessionStorage` (`auth/keys.ts`, `auth/logout.ts`). The stage both builders use is `@kn/blocks/design`; `mfe/setup/src/blocks/builder/` holds only the view builder's side of it.

- A report on a schedule (kn-dev spec p11/06): `/app/reports/:id/schedule`, `/app/reports/schedules/:id`, its `/edit` and, for
  Manage Reports, `/app/reports/schedules` are seeded views over three lazy blocks of `@kn/blocks`; the library has a tab
  Scheduled. The shell names the core's capability `report-schedules`. The page a mail's Stop link opens is kn-notify's own.

- Nothing hardcoded (rule 1): pages come from `/api/ui-routes` and menus from the manifest's `ui-menus` rows; pages
  link by route name, never by path (`route-literal-dirs` in CI refuses a `/…` literal passed to
  `navigate()`, `to=` or `href=` in page code).
- Strings are message keys (C15); colors come from tokens. Biome refuses a hex color or raw
  JSX text in `src/**/*.tsx` (tests excepted).
- The split (B7, Biome): `src/**` never imports `mfe/**`; bundle code imports only
  `@kn/shell-api`, the shared packages and its own files. A bundle's tests may use the shell's
  harness in `src/testing/`. A shared specifier a bundle needs goes on the shared list in
  kn-sdk-web's `@kn/mfe-vite` (`packages/mfe-vite/src/shared.ts` there), never into the bundle.
  A first-party bundle imports first-party shell members from `@kn/shell-api/setup`.
  The setup bundle also imports `@xyflow/react` and `@dagrejs/dagre`, the flow designer's canvas
  and layout (kn-dev spec p3/13 D1); only `blocks/flows/` uses them, so they load with its chunk.
- No `eval`, no `new Function`, no `innerHTML`, no inline script or style element, no request to
  a third-party origin. A new library HTML sink goes on the Trusted Types list here and in
  kn-sdk-web in the same PR. Untrusted HTML (a mail body) goes only into an iframe `srcdoc`
  whose document starts with the passive CSP meta `isNoScriptSrcdoc` accepts, with an empty
  `sandbox`; no module is named in the policy (rule 0).
- The API is JSON:API 1.1 (kn-dev spec p2/40), through `@kn/sdk`: a reference field is a
  relationship (read with `fieldValue`, write with `recordWrite` + `resourceBody`), paging is
  `meta.page`, a destructive change is confirmed with `confirmDestructive`, a `fields` record's
  type is `fieldType`. `src/testing/shell.tsx`'s fake API answers the same way
  (`application/vnd.api+json`, `jsonapi.version`, `list`'s `meta.page` and `/{slug}/api/…`
  links): `@kn/sdk` refuses a success in another type and a link without the slug.
- Tokens: the access and ID tokens in `localStorage` per workspace (spec Q11); the refresh
  token only in the issuer's HttpOnly cookie. Nothing else that is a credential is stored.

## Commands

`/verify` runs everything. Node 24 (`.node-version`) and pnpm 10 (`packageManager`) come from the
kn-dev root. There is one pnpm workspace and one `pnpm-lock.yaml`, at the root: install there. The
`pnpm` lines run in `kn-shell/`, or from the root as `pnpm --filter kn-shell run <script>`. The
image builds from the root, with the root as context (spec ops/monorepo D10;
`Dockerfile.dockerignore` admits its inputs). The shell declares `@kn/mfe-setup` as a workspace
development dependency because its build emits both bundles. This makes edits to the setup
package select the shell's tests and image through the affected-package dependency graph.

```bash
pnpm install --frozen-lockfile   # at the kn-dev root
pnpm run test            # Vitest (jsdom) with coverage, check-bundles.test.mjs, docker/entrypoint.test.sh
pnpm run typecheck
pnpm exec biome check --write .
pnpm dev                 # builds the setup bundle once, then Vite on :5173; the API and the realtime socket go to the dev stack's edge (KN_SHELL_DEV_EDGE)
pnpm run build           # dist/ui/{shell,setup}/ and dist/nginx/, the checks, .gz files
docker build -f kn-shell/Dockerfile -t kn-shell .   # at the kn-dev root
```

## Density

The built-in look is Ledger's (kn-dev spec ops/ui-ledger): 13px working text and `normal` density
by default (40px rows); `compact` (32px) and `comfortable` (48px) stay each user's choice. CSS
dimension tokens in @kn/ui own density; coarse-pointer devices receive larger controls. Preserve
labels, visible focus, keyboard access and metadata-driven navigation.

## Phase 2 SDK entries

Since the monorepo move (kn-dev spec ops/monorepo D5) every `@kn/*` dependency is `workspace:*`:
the pins and candidate workflows below are history.

All four shared SDK subdirectory packages (ui, blocks, sdk and formula) use exact source
`66c0c812d1340e8af2d2c97344103503ab353faa` (kn-sdk-web PR #60 and #61: `kn.record-list` 1.4.0 with saved
views and list modes, and its parts `kn.filter-builder`, `kn.column-chooser` and
`kn.list-mode-picker`, kn-dev spec p2/28; PR #62: `@kn/sdk`'s bundle reader and packer, kn-dev spec p2/36), including the formula peer, shared FormulaEditor and
computed-value display/readonly/diagnostics. Its shipped WASM is verified against Core
`36e6a72b2c2933542c0752cceaf589193c197de2`. Each candidate needs a new clean installed Node
archive for this exact SDK source; an older archive cannot qualify the current cohort.
The current69-component repair cohort is separate from the unfinished71-component
invitation/reset cohort.
The frozen lock's importer, package and nested peer identities all use the same SDK commit.

The main-only manual `source-candidate.yml` caller pins the shared publisher workflow and
selects TypeScript CI plus frozen pnpm evidence. It builds both shell and setup through the
normal Dockerfile and retains source/lock/OCI evidence under a unique candidate transport tag.
It passes only the existing read-only SDK deploy-key pack and uses this repository's package
token. Hosted candidate publication, final source alignment and the full Phase 2 gate remain
separate milestones; no Git tag, release or version image alias is created.

Import client/types/helpers from `@kn/sdk`; context/hooks and `recordKeys` from `@kn/sdk/react`.
`useCollectionDefinition` replaces `useCollectionSchema`. Both SDK entries have host facades;
the setup MFE takes the React entry from the import map so its context matches the host.
kn-shell has no tags or releases of its own: the platform release (kn-dev `release.yml`) pins
its image by digest in `distribution.yaml`.

React record hooks take structured `CollectionQuery` inputs and preserve generated record/write
types. Setup stats use structured filters/paging; record variants retain separate cache entries.


## Formula field setup (Phase 2 slice16)

The field dialog uses the shared `FormulaEditor` for catalog renderer `formula`. New wizard
fields edit only a prospective definition; they cannot mint hidden collections or call the
collection-bound check endpoint before save. Existing collection fields pass the real collection
and field IDs. Existing return types stay immutable. Computed metadata sends required:false,
the whole typed formula definition, and no computed output. The wizard sends all source and
formula definitions together for the server's prospective graph validation.

Preview samples are explicit JSON, never fetched business records. Numeric field samples must
be quoted decimal strings to avoid JavaScript rounding. Opaque JSON/array numbers must also round-trip exactly; source-token checks reject silent
rounding, overflow and underflow before a sample reaches the API. Invalid or stale source samples retain
the draft and disable checks/preview. Computed sample keys are refused. Browser field types
come from catalog storage semantics and multiplicity, independent of display renderer/formatter.
Backend checks and save-time validation remain authoritative. Source-preview verification is
separate from frozen dependency, deployed acceptance and final source-candidate gate evidence.

P2/17 setup user delivery actions (`core.users.invite`, `core.users.reset-password`, and kn-dev spec
p5/03's `core.users.verify-email`, shown while the user's `emailVerifiedAt` is empty) use explicit
issuer commands and confirmation, never a mount effect or automatic retry. Reset explains
session revocation and unchanged personal access tokens. Only a valid202 pending receipt is
shown as queued; it never proves delivery. Arbitrary service error details and attributes are
not displayed. The original manual sign-in-link action remains separate. Core's catalog/routes
and Identity runtime must be integrated before deployed acceptance can establish this slice.

## Record pages and slots (Phase 2 slice 34)

Boot reads the manifest's `slotAssignments` (`src/boot/loads.ts`) into `ShellValue.slotAssignments`:
rows core already resolved for this caller. A record route with `target.params.slots: true`
(`src/pages/blocks.tsx`) gives its blocks route names and slot items through `RecordPageProvider`,
and renders a `detail.page` or `form.page` view through `AssignedView`; a view that answers
`not-found` falls back to the default page. Only rows of the route's area apply. Without a `detail.page` view the page is the collection's default view through the core (ui-ledger R23, above); `ApprovalEvents` and the approval dialog follow the record its block publishes (`useRecordPage().current`). A slot row names
a view or a `SLOT_COMPONENTS` key: anything else shows `slot-unknown`, and each item fails alone
(`slot-failed`). Views stay in `shell.view`'s lazy chunk. An open shell picks up an assignment
change through the manifest watcher (below).

## Assignments and the switch (kn-dev spec p9/02 C16)

A sign-in is bound to one of the user's assignments (a node plus a profile); kn-identity picks it
at sign-in, and the shell only moves it.

- `src/auth/switch.ts` `switchAssignment(config, slug, id, deps)`: under the refresh Web Lock, the
  refresh grant with the extra form field `org_assignment=<id>` (`refreshGrant`; the cookie is the
  refresh credential, no DPoP: the SPA's grant is not bound). A `200` is `writeSession`, the token
  change feed's `notify` (the realtime socket), `kelta_auth_assignment_switched:<slug>` (a time, so
  the other tabs' `watchAssignmentSwitch` reload their page: the tabs of one browser move together,
  §5 Q2), then a full load of `/{slug}/app`, which reboots: `/api/me` and the manifest are the new
  assignment's. `400 insufficient_user_authentication`, or a session with no live refresh, is
  `selectAssignment` (`login.ts`: a manual sign-in with `prompt=select_account`, back to the page);
  `400 invalid_target` and any other failure change nothing; `invalid_grant` or `401` ends the
  session. `ShellValue.switchAssignment` is it, with the workspace's deps.
- The user menu's row `shell.switch-assignment` is a radio group of `GET
  /api/me/org-assignments?include=orgNode,profile` (read only when the row exists), "node · profile"
  per row, the active one (`principal.orgAssignmentId`) checked; shown only with more than one.
  `invalid-target` and `failed` toast. Kn-dev spec p9/13 R18 bounds it: at most
  `ui.org-switcher.menu-items` (client setting, 1–20, default 7) in the served order, the active
  one always among them in place of the last; with more, its last option is "All places…"
  (`assignment-all`), opening `AssignmentDialog` (`assignment-dialog`): every live assignment,
  "node — type — profile" (`assignment-row-<id>`), filtered by `assignment-filter` case- and
  accent-insensitively. Every switch (the menu's, the dialog's, "Work here"'s) sends only an id
  read from that list (R23). `@kn/sdk`'s generated `UiMenuItems` does not name the action
  until kn-protocol's `ui-menu-items.v1` does, so `UserMenu.tsx` reads `action` as a string.
- The callback maps `error=access_denied` with `error_description` exactly "No active assignment"
  to `no_active_assignment` (`callbackErrorCode`); the login page shows §5 Q1's message and Sign
  out, no Sign in.
- A boot `403 ORG_NODE_NOT_ENFORCED` (the edge's interim allow-list, R28) is the access-denied page
  with "Choose where to work" (`choose-where-to-work`), `selectAssignment` back to the page.

## The node's brand (kn-dev spec p9/08 R13, C9)

- `Brand` (`src/chrome/parts.tsx`) names the logo (`alt`) and shows beside it the effective
  `ui.brand.name` from `/api/me/settings` (the node's, R10), else the workspace name.
- Boot step 7 stores the bound node (`src/auth/orgNode.ts` `storeBoundNode`): `/api/me`'s
  `orgNode` as `principal.orgNodeId`, null when its id is the tenant's (the root), written to
  `localStorage` `kelta_org_node:<slug>` (`orgNodeKey`), removed at the root.
- `authorizationUrl` adds `kn_org_node=<id>` when `storedNode` holds a UUID for the slug: sign-in,
  `reauthenticate` and `selectAssignment` all go through `startSignIn`. kn-identity brands its
  pages by it, for looks only. Sign-out keeps the key (`clearWorkspaceKeys` never removes it); a
  switch reboots and rewrites it.

## Custom-host mode (kn-dev spec p9/10 R26)

A provider's customer may open the workspace on its own host (`portal.customer.example`); the edge
then serves the shell there with the slug implied (spec p9/10 R21).

- Boot step 1b (`src/boot/host.ts`, after `config.json`): `GET /ui/shell/host.json`. `200
  {"slug"}` is custom-host mode; `404` keeps the path mode (every platform host, and the dev
  server, whose `vite.config.ts` answers it `404`); any other answer, or a slug that fails
  `SLUG_PATTERN`, is `bootstrap-error` `config`.
- `src/boot/mount.ts` holds the mount (`currentMount`), set once by boot and read by
  `tenant.ts`: in host mode `workspaceRoot` is `''`, so `parseLocation` has no chooser, `login`,
  `auth/callback`, `auth/home`, `app` and every route row sit at the host's root, the router's
  basename is `/`, `resolveReturnPath` keeps paths under `/`, and the user menu drops
  `shell.switch-workspace`. Tests reset it after each case (`vitest.setup.ts`).
- The API base and the realtime socket keep the slug (`{origin}/{slug}/api`,
  `{origin}/{slug}/ws/realtime`, the edge's explicit slug, R21 step 2, C19), so JSON:API links,
  `@kn/sdk` and module UIs need nothing.
- Sign-in: the redirect URI is `https://<host>/auth/callback`; `discover` (`src/auth/oidc.ts`
  `onHost`) replaces the token and revocation endpoints with the host's `/oauth2/token` and
  `/oauth2/revoke`, so the refresh cookie is first-party on the host (C8); authorization and
  end-session stay the issuer's. Sign-out (`logout.ts` `revokeOnHost`) first posts the host's
  revocation (`client_id` only, credentials included: it clears the host's cookie), then
  end-session with a post-logout URI on the host.
- The origin remembers the slug it booted with (`localStorage` `kelta_custom_host_slug`,
  `customHostSlugKey`; sign-out keeps it; first paint reads the stored theme by it). When
  `host.json` names another slug (the host changed tenant, spec R12), boot clears both storages,
  every IndexedDB database and every service worker before it reads any of them.

## The home and the portal area (kn-dev spec p5/10)

Boot reads the manifest's `home` (`src/boot/loads.ts`, a route name or null) into
`ShellValue.home`. After sign-in with no return path, the callback lands on
`shellPaths.home(slug)` = `/{slug}/auth/home` (`src/auth/returnPath.ts`); the route `#home` there
(`HomePage` in `src/router/build.tsx`) replaces itself with the home route's path, or shows
not-found when the manifest names none. Kn-core picks the home by user type (`core.app` for
`INTERNAL`, `core.portal` for `PORTAL`), so a portal user never lands on an app route. Every other
way home uses the same route (kn-dev spec p8/35 R2, R3): `homeRoute` in `src/router/table.ts` follows
`home` through its redirects, else `core.app.home`, else null. `useHomeRoute` gives it to `Brand`,
`NotFound` and `BundleUnavailable`; `RootPage` opens it at `/{slug}/`, before the `/` row's own
redirect. A page never links to `core.app.home` as "home" by name. On a row
of area `portal`, `AppChrome` shows the items whose `areas` holds `portal` (`appChromeArea` in
`src/chrome/menus.ts`); `MenuArea` (`@kn/shell-api`) takes `portal`.

## Runtime routes (Phase 2 slice 33)

Routes are rows the shell re-reads while it runs. `src/router/manifest.ts` is the watcher, one per
`Workspace`: it re-reads `GET /api/ui/manifest` on `manifest.changed`, on a reconnect or `resync`,
when the tab becomes visible, every `ui.manifest.recheck-seconds` while the socket is down or the
setup host is mounted, and once before not-found (`UnmatchedPage` in `src/router/build.tsx`). Reads
are single-flight; an unchanged `version` does nothing; a changed one also re-reads `/api/me`, since
`RowPage` checks permissions. A failed read keeps the table and retries by `backoffDelay`; a 401 is
the API client's and is not retried.

The `manifest` sink of `RealtimeClient` keeps the socket open with nothing subscribed, since members
cannot subscribe to `ui-routes` and the frame reaches every socket. `client.ts` reads the frame
before `typed()`, so `@kn/sdk` needs no new message type.

`Workspace` creates the router once. `swapRoutes` (`src/router/rebuild.ts`) hands it the new tree
with the private `_internalSetRoutes` and replaces the current URL: same element at the same place
stays mounted, a renamed path moves the URL by row name, and a lost row falls to `*`. Location state
marks that replace, so `useRouteEffects` neither moves focus nor announces, and `UnmatchedPage` skips
its re-read. The target is read after the swap's last await: a navigation made meanwhile (the collection
wizard opening the record it created, whose write changed the manifest) is kept, and one still
loading goes on in the new tree (`rebuild.test.tsx`). `rebuild.test.tsx › rebuild_keeps_mounted_page` guards the private API on upgrades.

`external` targets (`isSafeExternalUrl` repeats core's rule) replace the entry when opened by path;
links open the URL directly, in a new tab with `noopener` when `newTab`. The routes screen is
`kn.config-editor` over `ui-routes` (kn-dev spec p2/33 R32, R33): its one custom block,
`kn.route-target` (`mfe/setup/src/blocks/routes/RouteTarget.tsx`, model `target.ts`), edits a
route's `target` (kind, then a picker or a URL) as the editor's `fieldEditors` entry, and
`kn.setup-tabs` gives a setup view up to five tabs, one slot each; the open tab is `?tab=<value>`
(kn-dev spec p8/43 R22). A setup entry is a route row with a `setupCategory` and no path parameter: a
config type with no screen of its own gets one by a row that targets `core.config-editor` with
`collection` in its `params` (`core.message-templates`). A `kn.record-form`'s `routes` are literals
(only `collection` and `id` bind), so each calendar type has a form view of its own (`core.calendar-rules.form`).

## Declarative views (Phase 2 slice 29, p2/46)

`shell.view` (`src/pages/ViewPage.tsx`, a lazy chunk) renders a view through the shared core:
`@kn/blocks/view-runtime`'s `CoreView` opens a `{view: name, params}` session on the workspace's
`CoreRuntime` (`src/views/CoreRuntimeProvider.tsx`). A row reaches it two ways: `/app/views/:view`
(`component` target, `name` bound to the path) or a `view` target, which `pageTarget` in
`src/router/build.tsx` turns into the same page with `name` from `ref` and its literal `params`.
Route permissions are checked first (`RowPage`); the render read is the view's own check, so the
two intersect.

- The core reads, admits, watches and re-admits the view (kn-dev spec p2/46 R37, R40): an app
  view waits for the ack, then reads its render. An access change (`view.invalidated` with
  `access`), `view.denied` and `resync` clear the tree before any repaint. A lost socket or token,
  `refresh`, `resync` as a reason and `view.unavailable` keep the drawn tree while a fresh watch and
  render decide, for at most 10 s. What the user typed comes back when a view is rebuilt (R40a). A setup
  view reads beside its watch and is re-read every `ui.manifest.recheck-seconds` (default 60,
  ceiling 300) with its tree in place; it keeps the tree through `view.unavailable`, `refresh` and
  `resync` (kn-dev spec p2/41 R28). The provider gives the core the effective `client` settings as
  the manifest's `settings` and the caller's `principal-permissions` as `principal.permissions`
  (`coreManifest`, kn-dev spec p2/44 R29: what a block may offer, such as an edit or a stage
  move), and the binding node as `principal.orgNode` (`Principal.bindingNodeId`: `/api/me`'s
  `orgNode`, the root's included, omitted when absent; kn-dev spec p9/13 R5): the served manifest
  has none of them. A root `view-error`
  offers Retry, which opens the view again. The page only forwards frames
  (`src/realtime/coreBridge.ts`) and draws the tree. A `404` (`VIEW_NOT_FOUND`) shows not-found;
  any other root error (`VIEW_UNAVAILABLE`: a refused render, no ack in time) shows `view-error`.
- `RealtimeClient.watchView` runs each watch on one socket, under a fresh id; every outcome but
  the ack retires it. A token change retires every watch, and the old socket takes no new one.
- `/app/views/:view` opens with `area: 'app'`, so a render of area `setup` is refused and shows
  not-found.
- `ViewHost`'s key is the tenant, principal, route, its parameters and the view, so any change of
  those is a new session. A setup row's drafts live in the host's `memoryDrafts` port
  (`ViewDraftContext`): they survive the view's close and end with the host. One workspace mount
  is one sign-in session: a new sign-in loads the page.
- Safe mode (kn-dev spec p2/41) is the core's context `safeMode`: the render is
  `/api/ui/safe/views/{name}`, with no watch, re-read each recheck interval within a 10 s bound.
  `not-found` and `view-error` carry `open-safe-mode` (`refused`) when the manifest says
  `safeModeAvailable`. `$message` copy is the core's, from the catalog the provider sends as a
  `messages` input.
- `invoke`'s `flow` and `module` adapters are the core's (kn-dev spec p2/46 R19); the host turns
  them on with the manifest's `adapters` member (`coreManifest`: `module` and `flow.launch`), and
  without it every `invoke` is `VIEW_ADAPTER_UNAVAILABLE`. A setup row's
  registry is `setupRegistry` (`src/pages/viewBlocks.ts`): each setup block loads lazily per key
  through the bundle loader; a key no bundle exposes is an unsupported node and loads nothing.
- The setup chrome (`SetupHost.tsx`) opens `core.chrome.setup` as a setup session; the core
  re-admits it each recheck tick. A failure the core cannot draw mounts the fallback frame,
  which opens the view again after the interval; a 404 after the view was open shows not-found.
- The builder's preview (`mfe/setup` `Preview.tsx`) opens a `{definition}` target with
  `preview: true`; a preview's `navigate`, `submitForm` or `invoke` is an `inert` effect.
  `CoreView` reads its target once, on mount: the preview's `key` holds the draft's revision and the
  route values, and a record page waits for its record's choice before it opens.
- The shell's route pages (`src/pages/blocks.tsx`: detail and form; the list is the core's, p8/34, and `HierarchyPage.tsx`) still
  mount the standalone `@kn/blocks` blocks, outside the core (spec p2/46 → What PR 3 recorded),
  except the record page with no `detail.page` view: it opens the core's `recordPage` target
  (`{recordPage: {collection}, params: {collection, id}}`: the core reads the definition and builds
  the default page, one copy for the web and Apple; `ViewPage.tsx` `DefaultRecordView`, loaded by
  `slots.tsx` `DefaultRecordPage`; kn-dev spec ops/ui-ledger R23), the standalone page its fallback
  on not-found or a failure.
  `ShellRoot` gives the blocks the `density` port (`useTheme`'s density and `chooseDensity`, R25).

## Approvals in the app (Phase 3 slice 12)

The four SDK packages pinned kn-sdk-web `98957023032ac15b0c6bfac3b1a22fcc7ee3349b` (PR #71:
`kn.record-list` 1.5.0, `kn.record-detail` 1.4.0, `approvalState`, `$user` filters, the flow
adapter). Spec `kn-dev/specs/p3/12-approvals-ui.md`.

- **Record actions** (C2): `core.approvals.submit`, `approve`, `reject`, `recall`, `cancel` are the
  shell's own (`SHELL_RECORD_ACTIONS`, the default `recordActions` of `ShellRoot`), placement
  `record-action`, no bundle (`src/descriptors/approvals.ts`). Each shows from the record's
  `meta.approval` alone. The dialog (`approval-dialog`, a lazy chunk) has `approval-comment` (at most
  `approvals.comment-max-length` when the settings carry it, else 2000) and `approval-confirm`;
  recall and cancel ask in an alert dialog. Submit is `POST /api/approval-requests` (relationship
  `record`, no `process`); approve and reject `PATCH /api/approval-assignments/{id}` (`status`,
  `comment`); recall and cancel `PATCH /api/approval-requests/{id}` (`status`, `completionComment`).
  A blank comment is not sent. Success reloads the record and the approval lists, then a toast. A
  refusal shows in `approval-error` with the comment kept: `APPROVAL_NOT_APPLICABLE`,
  `APPROVER_UNAVAILABLE` (`errors[0].meta.step`), `APPROVAL_PENDING` / `APPROVAL_NOT_PENDING`
  (reloads the record) and `APPROVAL_OUTCOME_REFUSED` have their own copy, anything else the generic
  error.
- **Copy is data** (kn-core's `ui-messages`, area `app`): `core.approvals.<kind>`,
  `core.approvals.done.<kind>`, `core.approvals.recallQuestion`, `cancelQuestion`, `comment` and
  `error.*`. Boot's step 6 reads the app catalog (`GET /api/ui/messages`, or safe mode's) beside the
  manifest; a failed read is not fatal, and `Workspace` replaces the catalog once per mount. The
  setup host still re-reads it on its own.
- **The strip** (kn-dev spec p8/36 R31–R33): a pending record's page draws the core's approval strip, whose
  buttons run these same actions; an action it holds is not in the menu too. A split list's pane has it as well,
  so `ApprovalEvents` also follows the record the pane publishes.
- **Approval events** (C4, `ApprovalEvents` in the record page): while the record carries
  `meta.approval`, a frame naming the pending request or assignment reloads it at once; with
  nothing pending, a `CREATED` request (or a `resync`) reloads through the refetch bound.
- **Menu counts** (C10): a link's `count` (`{collection, filters}`, 1–3 `eq` filters, `{"$user":
  "id"}` for the signed-in user) shows `nav-count-<key>` from `GET /api/{collection}/_aggregate`:
  "99+" above 99, nothing at 0; `403` and `404` hide it quietly, a `401` is the client's session
  handling, another failure logs once. No user, no request. `MenuCountSlots` (in `ShellRoot`) lets
  at most `ui.menus.max-counts` badges show, menus in document order, then item order. In the rail
  the badge is a dot, its number in the link's name (kn-dev spec p8/36 R4).
- **The refetch bound** (`src/shell/refetch.ts`, `RefetchThrottle`): at most one read per
  `ui.realtime.min-refetch-ms`, none while hidden (one on becoming visible), a random delay after a
  `resync`, window focus through the same bound, never a timer of its own.
- `BlocksProvider` takes `userId` and the tab's realtime registry (also in `recordActions.tsx`);
  `params.ts` accepts `{"$user": "id"}` in `fixedFilters` and parses `rowParams`, which
  `RecordListPage` forwards.
- The end-user budget (B5) rose to 919,753 plus 4% (`scripts/check-bundles.mjs`); kn-dev
  `acceptance/ui/support/setup-mfe.ts` must hold the same number.
- Kn-dev spec p8/34 raised it to 1,293,566 plus 4%: the list route page brings the view runtime
  into the end-user walk.

## Module code UI retired (Phase 4 slice 16)

Spec `kn-dev/specs/p4/16-retire-module-code-ui.md` C15. A module's UI is catalog views: ship
ui-views, ui-routes, ui-slot-assignments and ui-messages in its package, with no UI code. The
module loader, isolated frames, the module scope and facades, module record actions,
`IsolatedBindingNotice`, the `component-source` part and the plan's UI disclosure (Phases 4/08
and 4/14) are deleted, and their history is in git. A key whose owner is not first-party is an
unknown key (`src/views/unknown-key.test.tsx`); the loader takes first-party refs only
(`boot/bundles.test.ts`). `kn.module-contents`' `ui` section lists the package's `ui-views` and
`ui-routes` rows.

## Module route buttons (Phase 4 slice 12)

Spec `kn-dev/specs/p4/12-billing.md` C20, C34. Every `@kn/*` package pinned kn-sdk-web v0.11.2
(`07c59cbbeca07c1cd04519c39c41a2ecab177349`). v0.11.1 added the catalog block
`kn.module-route-button` (`@kn/blocks` `ModuleRouteButton`; `catalog/components.json` has its
entry).

- `src/boot/loads.ts` reads the manifest's `moduleRoutes` attribute (the module routes the caller
  may call) with `moduleRoutesOf`: a module id, a route key, a path, methods and an optional
  `answer` of kind `redirect` with 1–8 lower-case DNS hosts. A malformed entry, or one with an
  answer kind the shell does not know, is dropped, so its button does not show. A document
  without the member is no routes (safe mode's package manifest has none).
- The list is `ShellValue.moduleRoutes`, re-read with every manifest change, and `ShellRoot`
  passes it to `BlocksProvider`. The block does the rest: the call through the client's
  `moduleRoute`, and the host check before it leaves the shell.
- The block leaves through `BlocksNavigation.openExternal` (kn-dev spec ops/ui-portability R23):
  `src/router/navigation.ts` opens a tab with `noopener` for `newTab`, else assigns or (for an
  `external` route) replaces the location. An `external` route target goes the same way.
- `ShellRoot` passes `files={webFiles}` (R33): `kn.file-input` picks through `Files.pick` and
  refuses a file over its limit from `size`, before a read; `kn.documents` saves the PDF through
  `Files.save`. `renderWithShell` takes `files` (default `NO_FILES`).
- The theme (R21): `src/theme/provider.tsx` resolves with `@kn/ui`'s pure `resolveTheme` and
  hands the result to `webTheme(root)`; `mode.ts`, `density.ts` and `apply.ts` delegate to
  `@kn/ui`.

