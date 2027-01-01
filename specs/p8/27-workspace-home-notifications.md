# P8.27 — Workspace: a default home, recents, global create, in-app notifications and the member's own profile

> **Status:** 🟡 Built, PR open for Craig's review (2026-12-22). Q1–Q14 decided on Craig's delegation (§5). Deviations: the PR description. Not run end to end: the Playwright acceptance specs and the Swift build and tests (PR description).
> **Security slice:** the PR waits for Craig's review (rule 10); paths in §9.
> **Repos:** `kn-core/`, `kn-notify/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/`,
> `kn-protocol/`, `acceptance/`. One PR · **Implementer session:** a different session.
> **Reference:** today's Kelta had a bell (polled), "Recent Items", "Quick Actions" and a profile
> dialog; this slice copies none of their shapes (rule 2, "same jobs, best design").
> **Source checked:** kn-dev `main` at `a19c5e04b` (read only; nothing was run).

## 0. Why, and what is already there

After sign-in a user lands on `/app/home`, which draws nothing. That is deliberate today (`AppHome.tsx`,
p1/11 R28, `home-nav.spec.ts › draws nothing below the chrome`). The goal changed: Home is where a
member sees what needs them.

| # | Part | State | Evidence |
|---|---|---|---|
| E1 | Home is retargetable | Built: `ui.home.route` (tenant, org-node, profile) and the route row `core.app.home` (`component shell.app-home`). | `setting-definitions.json`; `ui-routes.json` |
| E2 | `kn.favorites`, `kn.recent-items` | Built as **React blocks in the shell, renderers `web` only**. Apple cannot draw them. | `kn-shell/src/views/shellBlocks.tsx`, `compiled.json` |
| E3 | Recents | Browser `localStorage` `kelta:recent-records:<slug>`, written by the web record route page. | `kn-shell/src/home/recent.ts`; `pages/blocks.tsx` |
| E4 | Waiting on me | A view over `approval-assignments` and a menu link's `count`. `kn.record-list` has no row limit and no "View all". | `ui-views.json` `core.approvals.inbox`; `record-list` 1.11.0 |
| E5 | A count that does not poll | Built: one `_aggregate`, re-asked on a realtime frame, `resync` and focus. Filters allow `eq` only, in the shell, `core-metadata/menus.rs` and `core-authz/menu_counts.rs`. Apple draws no counts. | `MenuCount.tsx` |
| E6 | The inbox, server side | Built in kn-notify (p10/13 🟡, never run end to end): the `notifications` collection, `inbox-reads`, the `kn-notify.notify` action, a seeded view and route `kn-notify.inbox`. | p10/13 R25–R38 |
| E7 | **Broken:** no user can read their inbox. `personalField: recipient` makes every generic read add `recipient IS NULL`, so lists are empty and `PATCH readAt` is `404`. | | `core-authz/src/read_scope.rs` `personal_rows`; `notifications.json` |
| E8 | **Gap:** p10/13 R31's write limits are not built. Once reads work, a member could create rows for themself and edit or create them as an exempt admin, any field. | No hook, `writePermission` or `readOnly` on the collection. | `notifications.json` |
| E9 | **Gap:** inbox and push writes hard-code `params: {}`, so a notification cannot open a record. | | `kn-notify/src/notifications/mod.rs` |
| E10 | **Gap:** kn-notify's direct writes emit no record event (p10/13 D12). A user's own `PATCH` through core already would. | | p10/13 D12; `core-metadata/pipeline.rs` |
| E11 | **Gap:** no bell, no global create. `ui-menus.region` is `app`, `setup`, `user`. A module cannot seed `ui-menus` (no `moduleWrite`). | | `AppChrome.tsx`; `ui-menus.json` |
| E12 | **Gap:** a member cannot edit their name, locale or time zone. `/api/me` is read-only; `users` writes need `MANAGE_USERS` or `MODIFY_ALL_DATA`. | `users` is a kernel collection; it has no version history, no `ETag` on `/api/me`, no time-zone check and no cleaning of names. Federation may re-apply mapped values at sign-in. `displayName` is derived at read (`core-identity-data/src/me.rs`). | `kernel.rs` `users`; `core-authz/src/api.rs` |
| E13 | "My tasks" | Not built; p8/25 R17, R18 define the read. | p8/25 |

## 1. Scope

Inventory rows: `notify.in-app-notifications` (`port`, its shell half), `core.identity-data.self-profile`
(`port` → `change`: `PATCH /api/me` in place of `/api/me/profile`), `shell.end-user-shell` (Home),
`notify.push` (mark read on tap, p8/02 R53's open half).

One PR. Six parts: **0** the inbox repair, **A** the default Home, **B** recents, **C** the New menu,
**D** the bell and the inbox, **E** the member's own profile.

Renderers: Home, its blocks, recents and the inbox are core models drawn on web **and** Apple. The New
button and the profile dialog are web only. Apple draws the bell as a toolbar button without a badge.
No watch work. No portal work: the `bar` region is the `app` area's.

## 2. Behavior to keep

Kept: `ui.home.route` and p9/08 R12; the favorites row (p2/22 P1–P8); p3/12's approvals inbox and menu
count; p10/13 R31–R38 except as C7 says; `/api/me` as a read; p2/23's own-setting rules.

### 0. The inbox repair (build first)

| # | Rule |
|---|---|
| R27 | A system collection with `personalField` may also declare `personalRead: "self"` (new platform-only attribute; refused without `personalField`). Its generic reads then serve exactly the rows whose personal field is the caller, to **every** caller, `VIEW_ALL_DATA` and `MODIFY_ALL_DATA` included; a caller that is no user reads none. Without it, `recipient IS NULL` stays as today. `notifications` declares it. `personalField` stays, because user anonymization deletes by it (`core-identity-data/src/users.rs`) and history and config audit read it. The condition covers list, get, `_aggregate`, `include`, the pre-read of a write and the realtime scope. |
| R28 | Through the record pipeline, `notifications` takes **no create** (`403`, every actor) and an update changes only `readAt` and `archivedAt` (`403` naming the attribute); a `readAt` in the future is `400`. A new hook file `core-metadata/src/inbox.rs`, listed in `security-paths.yaml`. A user may delete their own row. kn-notify and retention write by SQL and are unaffected. |
| R29 | `POST /api/notify/notifications`, the port operation `notify` and the action `kn-notify.notify` gain optional `params`: at most 20 members, keys `^[a-zA-Z][a-zA-Z0-9_]{0,63}$`, values strings of at most 200 characters (`400` at the pointer). It is stored on the inbox row and put in the push payload in place of `{}`. The route stays the template's `route` part. No record data beyond ids belongs in it (p10/13 R42). The port and package versions bump as p4/07 requires. Craig approved the bounded shared p1/04 Q11 validator amendment on 2026-12-26: `maxProperties` and pattern-only `propertyNames`, with exact object/member pointers and fail-closed regex limits. |

### A. A default Home

| # | Rule |
|---|---|
| R1 | A seeded `ui-views` row `core.home` (area `app`) is the target of `core.app.home`: `{kind: view, ref: core.home}`. `shell.app-home` stays registered for a tenant's route override. |
| R2 | `core.home`: one `kn.page` (p8/35 R4: each block draws its own title, no `kn.section` around it) with `kn.page-header` (title message `core.home.title`), then the parts **Waiting on me** (`kn.record-list` of `approval-assignments` with the fixed filters and row params of `core.approvals.inbox`, `limit` 5, "View all" to `core.app.approvals`), **Notifications** (`kn.inbox`, `limit` 5, `unreadOnly`), **Recently opened** (`kn.recent-items`), **Favorites** (`kn.favorites`). **My tasks** (p8/25 R17: `record-entries`, `assignee = $user`, `status = open`, sort `dueDate`, `limit` 5) is added by whichever of p8/25 and this slice merges second; no placeholder. Spec p11/07 R9 adds **Your reports** (`kn.home-reports`) above these parts: the reports a person put on their Home; with none it draws only the button. |
| R3 | `kn.record-list` 1.12.0 gains `limit` (1–20): the first `limit` rows, no toolbar, filters, pager or favorite toggle, and a "View all" link to `routes.list`. **With `limit` set**, a `403` or `404` on its definition or rows draws nothing and shows no error (new: a list without `limit` still shows its error). `kn.inbox`, `kn.recent-items` and `kn.favorites` are quiet the same way; a `kn.section` whose only child draws nothing is not drawn. An empty block shows one line of empty-state copy. |
| R4 | A tenant replaces Home with `ui.home.route`, or retargets the row `core.app.home` (p2/33). A second route on `/app/home` is refused (`400`). A tenant edit of `core.home` survives an upgrade (p1/03 C20). Nothing in it names a tenant or brand (rule 0). |
| R5 | `core.home` draws on web and Apple from one render model. Therefore `kn.recent-items` and `kn.favorites` move into the core: one model file `kn-ui-core/src/models/record_links.rs`, contracts 1.1.0 (renderers `web`, `apple`) with their descriptors in `@kn/blocks`; the React shell blocks, their shell descriptors and `src/home/recent.ts` are deleted. Titles are one read per collection (`filter[id][in]`); an entry that read does not return is hidden and stays stored. A link uses the collection's record route as `recordRoute` does today. |

### B. Recents

| # | Rule |
|---|---|
| R6 | New own setting `ui.recent` (scope `user`, exposure `client`, `userEditable`): an array of `{collection, id}`, newest first, no duplicates, schema `maxItems` 50. The writer cuts it to `ui.recent.max` (platform, tier, tenant; default 10, 1–50). No titles are stored. `kn.recent-items` reads the value fresh (`GET /api/me/setting-values?filter[key]=ui.recent`) when drawn, not from the boot settings snapshot. |
| R7 | **The core records.** When `kn.record-detail` or `kn.record-header` has read a record whose collection and id are the page's route params `collection` and `id`, the entry moves to the front through `own_setting.rs` (read, patch or create, `409` re-read). No `PATCH` when it is already first. One write per opening, at once: no debounce and no `pagehide` flush, since a two-request write there does not finish and `setting-values` writes keep no history and broadcast nothing. A failure is dropped and logged once. A drawer, peek or card (another id) and a read-only session record nothing. |
| R8 | The `localStorage` key, `recentRecordsKey` in `auth/keys.ts`, its sign-out removal and `recordVisit` go in the same PR. No migration of old entries. |
| R9 | Recents follow the user to every device, Apple included (R7 is the core). A user value is owner-only (p2/23). |

### C. A global New menu (web)

| # | Rule |
|---|---|
| R10 | `collections` gains `inNewMenu` (boolean, default `false`; a column and a kernel field), served on `collection-definitions` and edited by the generated collection editor. The collection wizard (`kn.collection-basics`) shows it ticked and sends the value; the server default stays `false`, so API, package and existing collections are off. System collections cannot set it (`400`). |
| R11 | The app chrome shows a **New** button beside search. Its accessible name comes from the same localized label, including when the label is visually hidden at phone width (WCAG 2.5.3). Entries: collections with `inNewMenu`, `permissions` `canCreate` true for the caller, `core.app.record-new` openable; ordered by `displayName`; all shown, the menu scrolls. A choice opens `core.app.record-new` for it. No entry, no button. |
| R12 | The list is shell mechanism, not a block: it reads `useCollections('app')` (the existing cached read of `/api/collections`, live on `collections` frames) with the boot permissions. No other request. Apple has no New button in this slice. |

### D. The bell and the inbox

| # | Rule |
|---|---|
| R13 | kn-notify emits `record.changed` for `notifications` through core's `core_outbox::Emitter`, in the writing `TenantTx` (rule 8; closes p10/13 D12, R33): one event per row for an insert, a collapse (`UPDATED`) and each row `inbox-reads` changes (`UPDATE … RETURNING id`). The event's record is the row as core serves it (read back through `core-metadata`'s store, same field names, `recipient` included: the realtime check needs it). Retention's delete emits nothing: it removes old rows, and clients re-read on focus. There is no "stale" frame. Only the recipient's sockets receive it (R27), in the split and the combined stacks. |
| R14 | `ui-menus.region` gains `bar`: rows rendered as icon buttons in the app header before the user menu (all enabled rows, links only, at most 5 items in total drawn). **Core** seeds one row `bar` with `{key: bell, route: core.app.inbox, icon: bell, count: {collection: notifications, filters: [{field: readAt, op: isnull, value: true}]}}`. `count` filters gain `isnull` (`value` a boolean) in the schema, `menus.rs`, `menu_counts.rs` and `MenuCount.tsx`. A tenant edits or disables the row like any menu. The menu editor offers the region. |
| R15 | The badge shows "99+" above 99, nothing at 0; `403` or `404` hides it (E5). `bar` counts are outside the `ui.menus.max-counts` slot registry, so the Views menu cannot crowd the bell out; the per-menu write check still applies. Apple draws `bar` links as toolbar buttons with no badge. |
| R16 | **The inbox page moves to core**, with its collection: route `core.app.inbox` (`/app/inbox`), view `core.inbox` (one `kn.page` holding the header and `kn.inbox`, p8/35 R6). kn-notify's package drops the `kn-notify.inbox` view and route (delete the seeded rows by migration if `kn migrate` leaves them), and its default push route (`INBOX_ROUTE`) becomes `core.app.inbox`. |
| R30 | New block `kn.inbox` 1.0.0 (renderers `web`, `apple`; core model `models/inbox.rs`, `kn.inbox.v1`). Props `limit?` (1–20, adds "View all" to `core.app.inbox`), `unreadOnly?`. It reads `/api/notifications` newest first, without archived rows, unread shown distinctly, "Show more" by `links.next` when there is no `limit`, and re-reads on a frame of `notifications`. **Opening a row** `PATCH`es `readAt` if null, then navigates to the row's `route` with its `params` when the manifest lists that route, else stays. **Mark all read** is one `POST /api/notify/inbox-reads` with `before` = the newest `createdAt` shown (`201`, `meta.updated`); it is hidden with nothing unread or after a `404`. Opening the page marks nothing read. Excluded from the MCP view app (`excluded.ts`). |
| R17 | A tapped push on Apple opens its route as today and then `PATCH`es `readAt` of `notificationId` once a session exists. A `404` is ignored (a push-only send has no inbox row, so the id is the delivery's). There is no web push. |
| R18 | Idle cost: a tab on a page other than Home or the inbox, with nothing arriving, makes one `notifications` request (the bell's `_aggregate`) in 10 minutes, window focus unchanged. |
| R19 | Home's Notifications section is `kn.inbox` (R2). kn-notify is part of every distribution, so there is no "module not installed" case. |

### E. The member's own profile

| # | Rule |
|---|---|
| R20 | The seeded `user` menu gains **My profile** (action `shell.profile`: added to the schema enum, `menus.rs` `ACTIONS`, the menu editor). It opens a web dialog: first and last name, locale, time zone (`Intl.supportedValuesOf('timeZone')`), read-only email. Locale and time zone offer "Workspace default" (`null`). Save sends one `PATCH`. Apple ignores an unknown action already. |
| R21 | **`PATCH /api/me`** on the `principals` resource, attributes `firstName`, `lastName`, `locale`, `timezone`; `200` with the resource. No `If-Match`: one owner, last write wins. `GET /api/me` gains `firstName`, `lastName`, `timezone` and `ownLocale` (the raw own values, `null` = default; `timeZone` and `locale` stay the effective ones) and `meta.editable` (the fields R22 allows this caller). Another attribute is `400` at its pointer. |
| R22 | The allow-list is a fixed list in code (those four, as `node_admin.rs` `USER_WRITABLE` does) narrowed by the setting `users.self-edit.fields` (platform, tier, tenant; default all four; `[]` turns editing off). A field outside it is `403`. So a tenant whose identity provider owns names turns them off; the dialog shows them read-only. |
| R23 | The write is the `users` pipeline write of the caller's own row (field rules, hooks, outbox), with the users permission stage replaced, on this route only, by R22. Added checks: `timezone` is a known IANA name; `locale` is in the setting `ui.locales` (platform, tenant; default `en_US`, `en_GB`, `es_ES`, `fr_FR`, `de_DE`, `it_IT`, `pt_BR`, `nl_NL`, `ja_JP`, `zh_CN`) or unchanged; names are cleaned of control and format characters and trimmed by the function `service_display_name` uses, made shared (its `users` max length stays). `users.email`, `status`, `userType`, `profileId` are unreachable. |
| R24 | Only a signed-in session writes: `amr` `oidc` (as PAT mint requires) and no impersonation of either kind; else `403`. So PATs, the MCP view app and delegated agent tokens cannot. |
| R25 | The shell re-reads `/api/me` after Save, and the core runtime context (zone, `intlLocale`, week start) follows without a reload. A name change bumps the user's `user_epoch`; the session must continue through its normal token refresh, with no sign-in. No new audit event: the write is a `users` write like any other. |
| R26 | `displayName` is derived at read from the names; nothing to recompute. The ID token's `name` changes at the next sign-in; the UI reads `/api/me`. A federated sign-in may overwrite mapped fields (R22 is the remedy). |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | Home draws a page; p1/11 R28's "draws nothing" is replaced. | yes | Home is where work starts. |
| C2 | Recents move to `ui.recent`, reversing p2/22 §4. | yes | Apple and a second browser need them; writes are cheap (R7). |
| C3 | The bell is a menu link in region `bar`. | yes | One count mechanism, realtime; the reference polled 1,937 times for 0 rows. |
| C4 | `PATCH /api/me` replaces `/api/me/profile`; the allow-list is a setting inside a fixed bound. | yes | Rule 1; `users` fields are not tenant metadata. |
| C5 | A collection opts into the New menu. | yes | As p8/23 C1: every collection is the schema, not a work surface. |
| C6 | `region` gains `bar`; `count` filters gain `isnull`. | yes | R14. |
| C7 | Nobody reads another's inbox through the record API, `VIEW_ALL_DATA` included (amends p10/13 R31). | yes | Private messages; admins have the delivery log (p10/13 R43). It also keeps an admin's bell and list their own without per-view filters. |
| C8 | The inbox page is core's; favorites and recents are core models. | no | R5, R16. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Home "Quick Actions" tiles | The New menu and p8/23's record actions do the job. | p1/11 R28 |
| `GET /api/me/notifications`, `/read-all`, `/{id}/read` | The inbox is a collection; read state is a `PATCH`, bulk read is `inbox-reads`. | p10/13 |
| A bell with its own timer | R18. | 1,937 polls, 0 rows |
| Web Push, FCM | Wait for their renderers; only the tap's mark-read is here. | p8/02 |
| Notification preferences and quiet-hours UI | A separate slice; p10/13 owns the data. | p10/13 R20–R22 |
| Avatar, password, MFA in My profile | Password and devices have their own pages; no avatar field. | `ui-menus.json` `user` |
| New, profile, badge on Apple or watch | A later Apple slice. | §1 |
| New entries in the command palette | The palette has no create entries today. | `CommandPalette.tsx` |

## 5. Decisions

Each is **decided 2026-12-21 on Craig's delegation**.

- **Q1. Home:** the seeded view `core.home` (R1).
- **Q2. Recents storage:** `ui.recent`; written at once, no debounce (R7).
- **Q3. The bell:** region `bar`, seeded by core (R14), since a module cannot seed menus.
- **Q4. `inNewMenu` for existing collections:** `false`; no seed step (R10). Nothing is in production; an admin ticks it.
- **Q5. Self-edit shape:** `PATCH /api/me`, not an own-row exception on `/api/users/{id}`.
- **Q6. Locale choices:** the setting `ui.locales` (R23). `ui.messages.choices` lists message sets, not locales.
- **Q7. Opening the inbox** marks nothing read.
- **Q8. Inbox reads:** own rows only, for everyone (R27, C7).
- **Q9. Inbox page** in core (R16).
- **Q10. Apple parity:** Home, recents, favorites and inbox yes; New, profile and badge no (§1).
- **Q11. Self-edit bound:** fixed list plus `users.self-edit.fields` (R22), not a `selfEditable` field flag.
- **Q12. Self-edit needs a signed-in session**, never a PAT or impersonation (R24).
- **Q13. Send `params`** are added so a notification can open a record (R29).
- **Q14. Retention** emits no record events (R13).

## 6. Test map

Unit and core paths are relative to their directory. A new acceptance suite adds its case count to the
gate list (`.claude/docs/acceptance.md`). p10/13's five specs have never run; fix what this slice
touches, including `notify-inbox.spec.ts`, which expects `200` where `inbox-reads` answers `201`.

| Rule | Test | Where |
|---|---|---|
| R1, R2, R4, R19 | `workspace-home.spec.ts › seeded home draws the sections; retarget by ui.home.route`; `home-nav.spec.ts` rewritten (C1) | `acceptance/ui-runtime/tests/`; `acceptance/ui/tests/end-user/` |
| R3 | `record_list::tests::limit_draws_no_toolbar_and_view_all`, `::limit_is_quiet_on_403`; `workspace-home.spec.ts › an unreadable section is hidden, an empty one says so` | kn-ui-core; suite |
| R5 | `record_links::tests`; fixtures `conformance/render/models/kn.recent-items.json`, `kn.favorites.json`; `AppHome.test.tsx` rewritten | kn-ui-core, `kn-protocol/ui/`, `kn-shell/src/pages/` |
| R6, R9 | `ui-recent.spec.ts › schema, owner only` | `acceptance/api/tests/` |
| R7 | `record_links::tests::route_record_moves_to_front`, `::already_first_writes_nothing`, `::another_record_is_not_recorded`, `::capped_at_setting`; `workspace-home.spec.ts › an opened record appears after reload` | kn-ui-core; suite |
| R8 | `logout.test.ts` updated; `recent.test.ts` deleted | `kn-shell/src/auth/` |
| R10 | `in-new-menu.spec.ts › default false, served, editable, system refused` | `acceptance/api/tests/metadata/` |
| R11, R12 | `NewMenu.test.tsx › creatable opted-in only; none means no button`; `new-menu.spec.ts` | `kn-shell/src/chrome/`; `acceptance/ui/tests/end-user/` |
| R13 | `notifications::tests::each_inbox_write_emits_one_record_event`; `notify-inbox-realtime.spec.ts › the owner's socket gets it; a member and an admin get nothing` | kn-notify; `acceptance/platform/tests/` |
| R14, R15 | `menus::tests::bar_region_and_isnull_count`; `MenuCount.test.tsx › isnull`; `notification-bell.spec.ts › counts unread, hidden at 0, not crowded out`; `ManifestTests.swift › bar menus` | core-metadata; kn-shell; suite; `kn-apple/Tests/KeltaKitTests/` |
| R16 | `notification-bell.spec.ts › the bell opens core.app.inbox`; kn-notify package tests; `authz_it/messages.rs` updated | suite; kn-notify, kn-core |
| R17 | `PushTests.swift › a tap marks read; a 404 is silent` | `kn-apple/Tests/KeltaKitTests/Push/` |
| R18 | `notification-bell.spec.ts › an idle tab makes one notifications request in 10 minutes` (fake clock) | suite |
| R20, R25 | `profile.spec.ts › edit name, locale, zone; views follow; still signed in` | `acceptance/ui/tests/end-user/` |
| R21–R23, R26 | `me-profile.spec.ts › the four attributes; unknown 400; setting narrows 403; bad zone and locale 400; names cleaned; displayName follows` | `acceptance/api/tests/` |
| R24 | `me-profile.spec.ts › PAT and impersonation 403`; `authz_it` `self_edit_needs_a_session` | suite; `kn-core/crates/kn-core/src/authz_it/` |
| R27 | `read_scope::tests::personal_read_self_is_the_caller_only`; `notify-inbox.spec.ts › own rows listed and patched; another's is 404 to an admin too`; anonymize deletes the rows (`authz_it`) | core-authz; suite; kn-core |
| R28 | `inbox::tests::create_refused_and_only_read_and_archive_change`; `notify-inbox.spec.ts › only readAt and archivedAt are writable` | core-metadata; suite |
| R29 | `notify-inbox.spec.ts › params reach the row`; `push-devices.spec.ts › params reach the payload` | suite |
| R30 | `inbox::tests` (open, mark all, quiet); fixture `conformance/render/models/kn.inbox.json`; `notification-bell.spec.ts › row opens record and marks read; mark all; opening marks nothing`; Apple render snapshot | kn-ui-core; protocol; suite; kn-apple |

C1–C8 are covered by the rows above.

## 7. Contracts touched

`openapi/core/me.yaml` (`PATCH /api/me`: `x-kn-tree {scope: self}`, `x-kn-agent {expose: never,
reason: caller-credential}`), `principal.v1`, `ui-menu-items.v1` (`isnull`, `shell.profile`), the
`ui-menus` region, the collection definition (`inNewMenu`, `personalRead`), notify's send, port and
flow-tool schemas (`params`), render models `kn.inbox.v1`, `kn.recent-items`, `kn.favorites`,
`kn.record-list.v1` (`limit`), component catalog, generated types and operation files.
Core seeds: views `core.home`, `core.inbox`; routes `core.app.home`, `core.app.inbox`; `ui-menus`
row `bar` and item `profile`; settings `ui.recent`, `ui.recent.max`, `ui.locales`,
`users.self-edit.fields`; `ui-messages` copy. kn-notify's package: inbox view and route removed,
messages moved, version bumped.

## 8. Docs to update

`CLAUDE.md` of `kn-core`, `kn-notify`, `kn-ui-core`, `kn-sdk-web`, `kn-shell`, `kn-apple`;
`specs/p1/11` R28; `specs/p2/22` §4; `specs/p10/13` (R31 per C7, R33 built, D12 closed, R37 and D9
name the core route); `specs/p8/README.md` row 27; `inventory/features.yaml` (the four rows of §1);
this status line.

## 9. Security paths, size, dependencies

**Listed paths touched** (`.github/security-paths.yaml`):
`/kn-notify/`; `/kn-apple/`; `/kn-core/crates/core-authz/`;
`/kn-core/crates/core-identity-data/src/me.rs` and `users.rs`;
`/kn-core/crates/core-model/src/kernel.rs`;
`/kn-core/metadata/system/platform/setting-definitions.json`;
`/kn-core/metadata/system/records/ui-routes.json`;
`/kn-protocol/generated/tree-operations.json` and `agent-surface.json` (and any other listed file regeneration changes);
`/kn-shell/src/auth/`; `/kn-shell/src/views/CoreRuntimeProvider.tsx` (only if R25 needs it);
`/kn-core/crates/kn-core/src/wiring.rs` (only if the R28 hook is bound there).
The PR **adds** `/kn-core/crates/core-metadata/src/inbox.rs` to the list.

**Size:** one PR, about 90 files and 5,000–6,000 changed lines: kn-core 1,100, kn-notify 400,
kn-ui-core 1,100, web 1,000, kn-apple 400, protocol and seeds 600, tests 1,200 (a rough estimate).

**Dependencies.** p8/34 merged first (`record_list.rs`, the record-list descriptor and renderers).
p8/23 is built. p8/25 is not needed (R2). p8/26 also changes the record list: whichever is second
rebases. **Build order:** R27–R29, R13, R30, R14–R19, R6–R9 with R5, R10–R12, R1–R4, R20–R26.
