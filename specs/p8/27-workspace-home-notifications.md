# P8.27 — Workspace: a default home, recents, global create, in-app notifications and the member's own profile

> **Status:** ⚪ Draft (2026-12-20). Written by an extractor session from a read of the code (§0) and a
> staging walkthrough on 2026-12-20; nothing reviewed. Q1–Q7 (§5) carry recommendations.
> Touches listed security paths: `kn-notify/` whole, kn-core's authz (the self-profile write, R23–R26) and
> kn-shell's `src/realtime/`. The implementing PR waits for Craig's review (rule 10).
> **Repos:** `kn-core/` (seeded view and route, `collections.inNewMenu`, the `users` self-edit flag,
> settings), `kn-notify/` (the inbox's realtime event), `kn-shell/` (the bell, New menu, recents writer,
> profile dialog), `kn-sdk-web/` (blocks), `kn-ui-core/` (own-setting steps), `kn-apple/` (draws the
> core's model; the bell and push tap), `kn-protocol/`, `acceptance/` · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session.
> **Reference:** today's Kelta had a bell (polled), "Recent Items", "Quick Actions" and a profile
> dialog; this slice copies none of their shapes (rule 2, "same jobs, best design").
> **Source checked:** kn-dev `main` at `b4af91a6f`.

## 0. Why, and what is already there

After sign-in a user lands on `/app/home`. On staging (2026-12-20) it drew an empty page. That is
deliberate today, not a defect: `AppHome.tsx` "nothing but the chrome", spec p1/11 R28 ("draws nothing
below the chrome", 2026-12-03), and `acceptance/ui/tests/end-user/home-nav.spec.ts › draws nothing below
the chrome` asserts it. The product goal changed: Home is where a member sees what needs them. Most of
the parts exist; the glue and three jobs do not.

| # | Part | State | Evidence |
|---|---|---|---|
| E1 | Home is retargetable per workspace, profile or node | **Built.** `ui.home.route` (a `ui-routes` key; scopes tenant, org-node, profile) and the route row `core.app.home` (`target: component shell.app-home`). | `kn-core/metadata/system/platform/setting-definitions.json` (`ui.home.route`); `ui-routes.json:49` |
| E2 | `kn.favorites` block (personal menu, `/api/me/ui-menus`) | Built, unplaced by default. | `kn-shell/src/descriptors/favorites.ts`; `kn-sdk-web/.../favorites.ts` |
| E3 | `kn.recent-items` block | Built, but reads **browser** `localStorage` `kelta:recent-records:<slug>` (10 entries). p2/22 §4 kept recents off the server on purpose. Not on Apple. | `kn-shell/src/home/recent.ts`, `views/recentItems.tsx` |
| E4 | Waiting on me | Built as a view: `core.approvals.inbox`, a `kn.record-list` of `approval-assignments` (`approver = $user`, `PENDING`), and the menu link's `count`. | `ui-views.json` (`core.approvals.inbox`); `ui-menus.json` (`approvals`) |
| E5 | A count that does not poll | **Built.** A menu link's `count` is one `_aggregate`, re-asked on a realtime frame of its collection (at most once per `ui.realtime.min-refetch-ms`, visible tab only), after `resync`, on focus; "Never on a timer". | `kn-shell/src/chrome/MenuCount.tsx:1-10` |
| E6 | The inbox, server side | **Built, unverified end to end** (p10/13 status 🟡): `notifications` system collection (owner scope on `recipient`, `readAt`, `archivedAt`, collapse, retention), `POST /api/notify/inbox-reads`, the `kn-notify.notify` flow action and port, the push `notificationId`, and a seeded **view** and **route** `kn-notify.inbox` (`/m/kn-notify/inbox`, icon `bell`, an unread `kn.stat` and a list). | `kn-core/metadata/system/collections/notifications.json`; `kn-protocol/openapi/notify/{notifications,inbox}.yaml`; `kn-protocol/modules/kn-notify/package/records/{ui-views,ui-routes}.json`; spec p10/13 R25–R38 |
| E7 | **Gap:** the inbox write emits no realtime frame. | p10/13 D12: "written directly to `public.notification`; the `kelta.record.changed` event is not emitted for it yet" (R33 open). | `specs/p10/13-notification-channels.md` D12 |
| E8 | **Gap:** no bell. The route exists and nothing in the chrome links to it or shows a count; the app chrome has the mark, workspace name, menu, switcher, palette and user menu only. | `kn-shell/src/chrome/AppChrome.tsx:1-5` header comment; `ui-menus.json` has regions `app`, `setup`, `user` only. | read |
| E9 | **Gap:** no global create. A user reaches "new" only from a collection's list. | `core.app.record-new` exists (`ui-routes.json:183`); no menu or chrome entry lists the collections a caller may create. | read |
| E10 | A member edits their own name, locale and time zone | **Gap:** a member cannot. `/api/me` is read-only and serves `locale` and `timeZone` (the user's, else `users.locale.default` / `users.timezone.default`); the columns are `platform_user.timezone` and `.locale`. Writing `users` needs `MANAGE_USERS` or `MODIFY_ALL_DATA`. `/api/me/profile` was not built (p1/06: "Later"). | `kn-protocol/openapi/core/me.yaml`; `kn-protocol/schemas/core/principal.v1.schema.json` (`timeZone`, `locale`); `kn-core/crates/core-authz/src/api.rs:704-725`; spec p1/06 "Users contract" |
| E11 | "My tasks" | Not built. Defined by p8/25 (a read). This slice places it and designs nothing of it. | p8/23 §9 |

So the slice is: a seeded default Home from existing blocks (E1–E5); `ui.recent` for cross-device
recents; one realtime event (E7) and a bell (E8) on the inbox E6 built; a New menu (E9); and an own-profile
write (E10). No new inbox storage, endpoint or polling timer.

## 1. Scope

Inventory rows: `notify.in-app-notifications` (`later` → `port`; p10/13 already sets this, this slice
builds its shell half), `core.identity-data.self-profile` (`later` → `change`: a data-defined self-edit
set in place of `/api/me/profile`), `shell.end-user-shell` (Home), `notify.push` (mark read on tap, p8/02
R53's open half).

One PR (memory: land a slice as one PR). Five parts: **A** the default Home, **B** recents, **C** the New
menu, **D** the bell and the inbox's realtime event, **E** the member's own profile. Gate suites moved:
`ui` `end-user/home-nav` (changed), new `end-user/workspace-home`, `end-user/notification-bell`,
`end-user/profile`; `api` `me-profile`.

## 2. Behavior to keep

Kept: `ui.home.route` and the route-override rules of p9/08 R12; the favorites row (p2/22 P1–P8); p3/12's
inbox and menu count; p10/13 R31–R38 for the inbox; `/api/me` as a read; p2/23's own-setting rules.

### A. A default Home

| # | Rule |
|---|---|
| R1 | A system `ui-views` row `core.home` (area `app`, seeded like `core.approvals.inbox`) is the target of the route row `core.app.home`: `target {kind: view, ref: core.home}` in place of `component shell.app-home`. The component `shell.app-home` stays registered so a tenant's route override may name it. |
| R2 | `core.home` is built of existing blocks only: `kn.page-header` (the greeting, an `app` message), then sections **Waiting on me** (a `kn.record-list` of `approval-assignments` as in `core.approvals.inbox`, `pageSize` 5, "View all" to `core.app.approvals`), **Notifications** (R19), **Recently opened** (`kn.recent-items`), **Favorites** (`kn.favorites`). **My tasks** is added by p8/25 as one more section when its read lands (dependency D1); this slice leaves no placeholder. |
| R3 | A section whose source the caller may not read, or whose collection is missing in this workspace (a module not installed), is not drawn and shows no error (the node rule of p2/29; the same fail-quiet as p8/23 R23). An empty section shows its empty state with one line of copy; a workspace with every section empty shows the page header and the empty states, never a blank page. |
| R4 | A tenant replaces Home with its own view in either of the existing ways: `ui.home.route` naming another route, or a route override of `core.app.home` (p2/33). `core.home` is a seeded row: a tenant edit survives an upgrade (p1/03 C20). Nothing in `core.home` names a tenant, a collection of a tenant or a brand (rule 0). |
| R5 | `core.home` draws the same on web, Apple and watch from one render model (p2/46); no section has per-renderer code. The watch gets its own `formFactor: watch` row only if p8/02 W3 needs one (not decided here). |

### B. Recents

| # | Rule |
|---|---|
| R6 | New own setting `ui.recent` (scope `user`, `client`, `userEditable`, like `ui.icons.recent`): an array of at most `ui.recent.max` (platform/tenant setting, default 10, 1–50) objects `{collection, id}`, newest first, no duplicates. Titles are never stored; a title is read through the API and an entry that answers `404` or `403` is dropped on read (as E3 does today). |
| R7 | A record page open **records** the record: the entry moves to the front (or is added), and the array is cut to the cap. The write is one `PATCH` of `/api/me/setting-values` through the own-setting steps (`own-setting.ts` in `@kn/blocks`, its port `own_setting.rs` in kn-ui-core: read, patch or create, `409` re-read), **debounced**: at most one write per 10 s per tab and one on `pagehide`; a navigation inside the window changes only the in-memory list. A failed write is dropped silently and logged once. |
| R8 | `kn.recent-items` (version 1.1.0) reads `ui.recent` from `/api/me/settings` (already in the shell's boot read) and no longer reads `localStorage`. The browser key `kelta:recent-records:<slug>` and `src/home/recent.ts` are removed in the same PR; sign-out no longer needs to clear it. |
| R9 | Recents follow the user to every device and to the Apple app, which writes the same setting. A user value is owner-only (p2/23); no admin route reads it. |

### C. A global New menu

| # | Rule |
|---|---|
| R10 | `collections` gains `inNewMenu` (boolean, default false). A collection created through the setup editor is seeded `true` (as p8/23 Q3's one-time default); system collections are `false`. It is served on `collection-definitions` like the other presentation attributes and edited by the generated collection editor (p2/19) with no bespoke page. |
| R11 | The chrome shows a **New** button (host mechanism, beside search) whose menu lists the collections that have `inNewMenu`, whose `GET /api/me/permissions` `canCreate` is true for the caller, and whose `core.app.record-new` route the caller may open, ordered by `displayName`. A choice opens `core.app.record-new` for that collection. No entry means no button. At most `ui.new.max-items` (setting, default 12, 1–50) show; the rest are reached from the palette. |
| R12 | The same list is a render model of the core (a `kn.new-menu` block, so a tenant view can place it and Apple draws it from the model); the chrome button is that block. The list is computed from the manifest and the permission read the shell already has: **no request of its own**. |

### D. The bell and the inbox's realtime event

| # | Rule |
|---|---|
| R13 | kn-notify's inbox write emits `record.changed` for `notifications` through the outbox, in the same `TenantTx` as the row (rule 8; closes p10/13 D12, R33). The per-event read check is owner scope: only the recipient's socket receives it. A collapse (p10/13 R36), a `readAt` change by the user, an `inbox-reads` bulk change and retention's delete each emit one frame per commit (a bulk marks `stale` for the collection). No text travels on the socket. |
| R14 | A seeded menu region **`bar`** (new value of `ui-menus.region`, rendered as icon buttons in the app header, before the user menu) holds one seeded `ui-menus` row `bar` with one item: `{key: bell, route: kn-notify.inbox, icon: bell, count: {collection: notifications, filters: [{field: readAt, op: isnull}]}}`. The bell is therefore the existing menu-count mechanism, not new code: one `_aggregate`, re-asked on a frame, never on a timer (E5). `count` gains the `isnull` operator (an item's `filters` allow `eq` today, `MenuCount.tsx` `countFilter`). |
| R15 | The badge shows "99+" above 99 and nothing at 0, and a `403` or `404` hides it (E5). The bell counts against `ui.menus.max-counts` after the `app` region's links. The seeded bell exists only while `kn-notify` is installed: the row belongs to kn-notify's package, not to core's. |
| R16 | The bell opens `kn-notify.inbox`. Opening it marks nothing read. A row click opens its `route` and `params` and sets `readAt` (one `PATCH`); **Mark all read** is one `POST /api/notify/inbox-reads` (p10/13 R32). The seeded inbox view (E6) gains a row action and that header action; its list shows unread rows bold. |
| R17 | A tap on a push opens the same route and sets `readAt` through the same `PATCH` on web and Apple (p8/02 R53's open half; p10/13 R35). |
| R18 | Idle cost: a signed-in tab with nothing arriving makes **no** inbox request after its first `_aggregate`. Test: the request log of a 10-minute idle page holds one `notifications` read (the reference polled 1,937 times for 0 rows). |
| R19 | Home's Notifications section is the inbox's list, `pageSize` 5, `readAt isnull`, newest first, "View all" to `kn-notify.inbox`, with the same row action. It is part of `core.home` (R2) only when kn-notify is installed (R3). |

### E. The member's own profile

| # | Rule |
|---|---|
| R20 | The user menu gains **My profile** (a seeded item of the `user` menu, action `shell.profile`) opening a dialog with: name (`firstName`, `lastName`), `locale` (a list of the workspace's UI languages, p2/23 `ui.messages.choices`' set, plus the tenant default), `timezone` (an IANA name, the `time-zone` check of `users.timezone.default`), and the read-only `email`. Save sends one `PATCH` and the shell re-reads `/api/me`. |
| R21 | The write is **`PATCH /api/me`** on the `principals` resource (JSON:API; `If-Match`), attributes limited to the caller's `selfEditable` fields of `users`. `GET /api/me` already serves `displayName`, `locale`, `timeZone`; it gains `firstName`, `lastName` and `timezone` (the raw own value, `null` meaning "the workspace default"). Any other attribute answers `400` at its pointer, `403` only for R24's refusals (the caller is the subject, so there is no other-user case). |
| R22 | The allow-list is data: a field flag `selfEditable` on `field-definitions` of the system collection `users`, seeded `true` on `firstName`, `lastName`, `locale`, `timezone` only. A tenant cannot add `email`, `status`, `userType` or `profileId`: the flag is refused on those, and on a field a user cannot read (`selfEditableForbidden`). The reference kept this list as a code constant (inventory row). |
| R23 | The write runs the `users` field rules (the pattern, the `time-zone` check, max lengths) and the pipeline, history and outbox, as the `users` write does; the users **permission stage** (`MANAGE_USERS` or `MODIFY_ALL_DATA`) is replaced, for this route only, by "the target is the caller and every attribute is `selfEditable`". The platform-admin guard (p1/06 C23) is unaffected: none of its fields is self-editable. |
| R24 | A write while impersonating (p9) or with a read-only credential (the MCP view app, a PAT without `API_ACCESS`) is refused `403`. |
| R25 | A change of `locale` or `timezone` reaches the open shell without a reload: the shell re-reads `/api/me`, and the core runtime context (zone, `intlLocale`, week start) updates (`CoreRuntimeProvider`). The audit log records `user.updated` with the changed attribute names and never the values of name fields. |
| R26 | A user's `displayName` after a name change is recomputed by the same rule that makes it today (unverified: where; see §10). The ID token's `name` claim is not re-issued until the next sign-in; the UI reads `/api/me`, never the token. |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Home draws a page; spec p1/11 R28's "draws nothing" and its acceptance case are replaced. | yes | The product goal: Home is where work starts. |
| C2 | Recents move from `localStorage` to the server's own setting `ui.recent`, reversing p2/22 §4 ("recents stay in the browser"). A debounce (R7) answers that spec's cost objection. | yes | Apple and a second browser need them; the setting store exists. Nothing is in production (memory), so no migration of old keys. |
| C3 | The bell is a menu link in a new region `bar`, not a hand-coded component with a poll. | yes | One count mechanism, realtime (E5); the reference polled 1,937 times for 0 rows. |
| C4 | `/api/me/profile` is not built. `PATCH /api/me` with a data-defined allow-list replaces it, and the reference's code-constant allow-list becomes a field flag. | yes | Rule 1; one resource for the caller (p2/40). |
| C5 | A collection opts into the New menu (`inNewMenu`), not "every collection the caller can create". | yes | Same call as p8/23 C1: a page of every collection is the schema, not a work surface. |
| C6 | `ui-menus.region` gains `bar`; `count` filters gain `isnull`. | yes | R14. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Home "Quick Actions" tiles | The New menu (C) and record actions (p8/23) do the job. | p1/11 R28 removed them 2026-12-03 |
| `GET /api/me/notifications` and `/read-all`, `/{id}/read` | The inbox is a collection; read state is a `PATCH`, bulk read is `inbox-reads` (p10/13). | `notify.in-app-notifications` owns list |
| A bell with its own timer | R18. | inventory `why`: 1,937 polls, 0 rows |
| Web Push and FCM | Waits for the web and Android renderers (inventory `notify.push`); only the tap's mark-read is here. | p8/02 status |
| Notification preferences UI, quiet hours UI | p10/13 owns the data; a settings page is a separate slice. | p10/13 R20–R22 |
| Avatar, password, MFA in My profile | Password and devices have their own pages (`user` menu); no avatar field exists. | `ui-menus.json` `user` |

## 5. Decisions needed

- **Q1. Home as a view or a block-built page?** Recommend the seeded view `core.home` (R1): data, replaceable, same on every renderer.
- **Q2. Recents storage.** Recommend `ui.recent` (R6) with a 10 s debounce; keep `localStorage` only if Craig prefers zero writes. Unresolved cost: one `setting-values` write per 10 s of navigation, per tab.
- **Q3. Where the bell lives.** Recommend the new `bar` region (R14): a tenant can add or remove icon buttons by data. Alternative: a hand-placed chrome component, rejected as code for a tenant choice.
- **Q4. `inNewMenu` default for existing collections.** Recommend `false` for system ones and `true` for setup-created ones (R10); existing tenant collections are set by one seed step, since nothing is in production.
- **Q5. Self-edit shape.** Recommend `PATCH /api/me` plus `selfEditable` (C4). Alternative: a `users` permission-stage exception for "own record", which also lets a member edit their own row through `/api/users/{id}` and widens the surface. Security review decides.
- **Q6. Locale choices.** Recommend the languages that have an active `ui-messages` set plus the tenant default; a free-form locale is refused.
- **Q7. Does opening the inbox mark read?** Recommend no (R16): the user decides; matches the push tap rule (R17).

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1–R4 | `acceptance/ui/tests/end-user/workspace-home.spec.ts › seeded home draws sections; retarget by ui.home.route; empty sections never blank; unreadable source hidden`; `home-nav.spec.ts` rewritten (C1) | Kelta Next suite |
| R5 | `kn-ui-core` render fixture `conformance/render/views/core.home.json` | conformance |
| R6, R9 | `acceptance/api/tests/settings/ui-recent.spec.ts › cap, dedupe, owner only, schema` | Kelta Next suite |
| R7 | `kn-ui-core models::own_setting::tests::recent_write_is_debounced`; `kn-shell src/home/recent.test.ts › one write per window, pagehide flush` | unit |
| R8 | `kn-shell src/views/recentItems.test.tsx › reads ui.recent, drops a gone record` | unit |
| R10 | `acceptance/api/tests/metadata/in-new-menu.spec.ts › default, editor, served` | Kelta Next suite |
| R11, R12 | `acceptance/ui/tests/end-user/new-menu.spec.ts › lists creatable opted-in collections, none means no button, no extra request`; `kn-ui-core models::new_menu::tests` | suite, unit |
| R13 | `kn_notify::notifications::tests::inbox_write_emits_record_changed_once`; `acceptance/platform/tests/notify-inbox-realtime.spec.ts › only the owner's socket receives a frame` (p10/13's R33 case, written here) | unit (DB), black-box |
| R14, R15 | `acceptance/ui/tests/end-user/notification-bell.spec.ts › badge counts unread, 99+, hidden at 0, region bar`; `kn-shell src/chrome/MenuCount.test.tsx › isnull filter` | suite, unit |
| R16, R17 | `notification-bell.spec.ts › row click marks read; mark all read; opening marks nothing`; `kn-apple` `KeltaKitTests` `PushTapMarksRead` | suite, unit |
| R18 | `notification-bell.spec.ts › an idle tab makes one notifications read in 10 minutes` | Kelta Next suite |
| R19 | `workspace-home.spec.ts › notifications section only with kn-notify installed` | Kelta Next suite |
| R20, R25 | `acceptance/ui/tests/end-user/profile.spec.ts › edit name, locale, zone; the shell re-reads; zone applies to a view` | Kelta Next suite |
| R21–R24 | `acceptance/api/tests/me/me-profile.spec.ts › self-editable only; email, status, profile refused; other user's id has no route; impersonation 403`; `core-authz::me::tests::self_edit_bypasses_users_stage_for_self_editable_only` | suite, unit |
| R22 | `acceptance/api/tests/metadata/self-editable.spec.ts › flag refused on email, status, userType, profileId` | Kelta Next suite |
| R26 | `acceptance/api/tests/me/me-profile.spec.ts › displayName follows the name` (after the rule is located, §10) | Kelta Next suite |
| C1–C6 | covered by the rows above | |

## 7. Contracts touched

`kn-protocol`: `openapi/core/me.yaml` (`PATCH /api/me`; `principal.v1` `firstName`, `lastName`,
`timezone`), the `collection-definition` and `ui-menu` schemas (`inNewMenu`; region `bar`;
`count.filters` op `isnull`), `field-definition` (`selfEditable`), setting definitions `ui.recent`,
`ui.recent.max`, `ui.new.max-items`, a `kn.new-menu` descriptor and render model, `kn.recent-items`
1.1.0, the `record.changed` producer note of `notifications` (AsyncAPI `realtime.v1` unchanged),
`modules/kn-notify/package` (`ui-menus` row `bar`, inbox view actions, `kn-module.json` bump), fixtures
under `ui/conformance/render/`. `kn-core` seeds: `ui-views` `core.home`, `ui-routes` `core.app.home`,
`ui-menus` `user` item `profile`, `ui-messages` copy.

## 8. Docs to update

`kn-shell/CLAUDE.md` (the bell, New button, recents, profile dialog; `src/home/recent.ts` removed),
`kn-sdk-web/CLAUDE.md` (`kn.recent-items` 1.1.0, `kn.new-menu`), `kn-notify/CLAUDE.md` (realtime emit),
`kn-ui-core/CLAUDE.md` (own-setting use by recents), `specs/p1/11` R28 (Home draws a page),
`specs/p2/22` §4 (recents on the server), `specs/p10/13` (D12 closed, R33 built, R37 gains the bell),
`specs/p8/README.md` (row 27), `inventory/features.yaml` (`notify.in-app-notifications`,
`core.identity-data.self-profile`, `notify.push` note), this status line.

## 9. Dependencies and order

D1: p8/25 defines the "My tasks" read; Home adds its section then (R2). D2: p10/13's inbox must pass its
five acceptance specs, never run yet (its status); this slice's R13 is the one missing piece it names.
D3: p8/23's record actions give the inbox row its action. Build order inside the one PR: R13, R14–R19,
R6–R9, R10–R12, R1–R5, R20–R26.

## 10. Not verified

- Where `displayName` is derived and whether a name change recomputes it (R26): not traced.
- Whether `ui.messages.choices` is the right source of locale choices (R20, Q6): the key exists
  (`setting-definitions.json:2198`), its value shape was not read.
- That `GET /api/me/permissions` serves per-collection `canCreate` for every collection in the manifest
  (R11): the schema names `canCreate` (`principal-permissions.v1`); the shell's use was not read.
- That the chrome can render a region of icon buttons beside the user menu without new layout code (R14):
  `AppChrome.tsx` was read only to its header comment and imports.
- That kn-notify's `notifications` write can join the outbox in its existing `TenantTx` (R13): p10/13 R26
  says the row and outbox go in one transaction; the emit site was not read.
- The live staging page was not re-opened by this session; the blank Home is read from the code and the
  2026-12-20 observation in p8/23 O7.
