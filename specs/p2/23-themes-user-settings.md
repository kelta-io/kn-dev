# P2.23 — Themes and user settings

> **Status:** ✅ Built (2026-11-07). Settings half: kelta-io/kn-protocol#108, kelta-io/kn-sdk-rust#56
> (v0.20.0), kelta-io/kn-core#121. Themes half: kelta-io/kn-protocol#130 and #131 (the catalog),
> kelta-io/kn-core#142 and #144 (the catalog, v0.30.0), kelta-io/kn-sdk-web#59, kelta-io/kn-shell#62 and #65 (the kn-sdk-web pin and
> catalog). On a local all-in-one stack (2026-11-07) the 14 `@p2-23` cases of
> `acceptance/ui-runtime/tests/themes.spec.ts` and the `@p2-23` cases of
> `acceptance/platform/tests/settings-api.spec.ts` pass, and `metadata-contract/` round-trips a
> `ui-themes` item. The editor case (C11) passed twice on p2/41's seeded `core.themes.edit` (2026-11-07,
> local all-in-one stack: kn-core `main` with kelta-io/kn-core#153 plus #154, kn-shell `5cb10a6`). Design calls made while building are in **Implementation notes** (§9).
> **Repos:** kn-protocol, kn-sdk-rust, kn-core, kn-sdk-web, kn-shell, kn-dev · **Extractor session:** p2/22, 23, 28 extraction, 2026-11-06 · **Implementer session:** separate session required
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at that SHA over any doc.

## 1. Scope

Inventory rows: the UI-preferences part of `core.ui-meta.saved-views-favorites` (spec p2 → Cut or
merged). Carried from Phase 1: tenant branding (`shell.end-user-shell` deferred line, spec p1/11
Q3) and profile and user setting values (spec p1/04 Q26, Q29). The README row has no inventory row
of its own: today's Kelta has no tenant theme data.

A tenant gets its colors, logo and density, per mode, without a deploy. A profile can have its own
theme. A user's light, dark or system choice, density and page size follow them across browsers,
and an admin can set a default for a profile. This moves `acceptance/ui-runtime/` and the `@p2-23`
settings case.

Depends on 09 and 09a (built). The theme editor is a view (p2/29, p2/41). The settings
half lands first: slices 22 and 28 write user values. User values are personal rows (spec p2/22 →
Personal rows, P1–P8).

Reference prefixes: UI = `kelta-ui/app/src`; RC as spec p2/22; ARC =
`.claude/docs/specs/_archive/app-data-entry`.

### Profile and user values (spec p1/04)

The design in spec p1/04 marked "(not in Phase 1, Q29)" lands here, with these changes (C1–C4).

- **Storage.** `setting_value` gains `profile_id` and `user_id`; `scope` allows `profile` and
  `user`; a check ties each id to its scope; `UNIQUE NULLS NOT DISTINCT (tenant_id, scope,
  profile_id, user_id, key)`; composite foreign keys (Q26), `ON DELETE CASCADE`.
- **`setting-values`.** The collection gains `profileId` and `userId`, immutable.
  `personalField: userId`. The natural key gains `profileId`, so a profile value's tree key is
  `profile:<profile name>:<key>`. Tenant and profile values are in the tree; user values are not
  (spec p2 Q2, spec p2/08 → Tree membership).
- **Admin writes** (spec p2/40 → Settings). `POST /api/admin/setting-values` with `scope: profile`
  and the `profileId` relationship (reference fields are relationships, spec p2/40 D6), needing `writePermission` (and the platform-admin grant when
  `protected`). `user` is refused there: `400` at `/data/attributes/scope`.
- **Own writes.** `/api/me/setting-values` (P2): `GET` the caller's values (`filter[key]`), `POST`
  (attributes `key`, `value`) → `201`, a value already stored is `409 CONFLICT` with `meta.id`,
  `GET`, `PATCH` (`value` only) and `DELETE /api/me/setting-values/{id}`. A key that is not `client`
  and `userEditable` and allowing `user` answers `404 NOT_FOUND`, so admin keys cannot be probed
  (spec p1/04 write check 2). The other write checks run as in spec p1/04.
  The routes are `core_settings::own`, not core-authz's `personal` routes: they add the definition's
  checks and the `409`. The admin list has no `filter[profileId]`: a caller reads the relationship.
- **Reads.** `/api/me/settings` and `/api/me/settings/{key}` resolve user, profile, tenant, tier,
  platform, default, and report `source.scope`. `/api/admin/settings/{key}?profileId=` previews a
  profile. An effective read is the only place a user value is resolved.
- **Resolver** (kn-settings). A context takes the caller's profile id and, on the two `/api/me`
  reads, the caller's user values read in the request's transaction. Profile values join the tenant
  snapshot, so they stay memory lookups refreshed by `ConfigChanged` (rule 3). `/internal/settings/layers`
  is unchanged: the edge and kn-identity read no profile or user value.
- **Definitions.** A definition with `userEditable` must have `client` exposure and allow `user`;
  a package that breaks this is refused (`check`). Slice 23 sets `query.page-size.default`'s scopes
  to platform, tier, tenant, profile, user, and `userEditable: true` (spec p1/04 §Seeded).

### User settings

| Key | Schema, default | Scopes | Exposure | Notes |
|---|---|---|---|---|
| `ui.theme.appearance` | retired | — | — | Retired by kn-dev spec ops/ui-ledger C3 (2026-12-04): slate folded into the default frame, the definition is gone and `kn migrate`'s `remove-theme-appearance` step deletes stored values. |
| `ui.theme.active` | string or null, `null` | tenant, profile | client | a `ui-themes` name: `x-kn-ref` by key, `restrict`; null is the built-in theme |
| `ui.theme.mode` | `light`, `dark`, `system` or null, `null` | profile, user | client, `userEditable` | null: the theme's `defaultMode` |
| `ui.density` | `compact`, `normal`, `comfortable` or null, `null` | profile, user | client, `userEditable` | null: the theme's `density` |

Slices 22 and 28 add theirs (`ui.nav.menu`, `ui.list.*`). A UI preference is a seeded definition,
never a free key: a typed schema, a size limit (`settings.value-max-bytes`), and an admin default
at profile scope come with it.

### The config type `ui-themes`

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING`, natural key | required, ≤ 100, `^[a-z][a-z0-9-]*$` |
| `displayName` | `STRING` | required, ≤ 100 |
| `description` | `STRING` | ≤ 500 |
| `tokens` | `JSON`, schema `ui-theme-tokens.v1` | required: `light` and `dark`, each a complete color map |
| `logo` | `JSON` | optional `{ "light": url, "dark": url }`; `dark` defaults to `light` |
| `density` | `STRING` | `compact`, `normal`, `comfortable`; default `normal` (kn-dev spec ops/ui-ledger R20; it was `compact`) |
| `defaultMode` | `STRING` | `light`, `dark`, `system`; default `system` |

`readPermission` is `VIEW_SETUP` or `CUSTOMIZE_APPLICATION`; `writePermission` is
`CUSTOMIZE_APPLICATION` or `MODIFY_ALL_DATA`. Callers get a theme through the manifest.

- **Tokens.** Each map has `@kn/ui`'s `COLOR_TOKENS` (17 since kn-dev spec ops/ui-ledger R3 added
  `info`). A value is `#rrggbb`, lower case, and nothing else, so a value cannot carry CSS. A later
  catalog token is optional in the schema, with the built-in value as its default: `info` is the
  first, so a theme stored before it stays valid and draws the built-in `info`, and its pairs are
  checked only when present. The tone-on-tint pairs (ui-ledger R4) carry `tint` in
  `x-kn-contrast-pairs`.
- **Complete maps.** The editor starts from the built-in maps and saves both, so a partial theme
  has no meaning and the server can judge one row alone. The server holds no copy of the defaults.
- **Contrast.** Every pair of `CONTRAST_PAIRS`, in each mode, must reach its minimum. A failure is
  `400` with one error per pair, `source.pointer` at the foreground token, `meta` carrying the
  pair, ratio and minimum (Q2). The pair list moves to the `x-kn-contrast-pairs` annotation of
  `ui-theme-tokens.v1`: kn-core reads it from the schema, and kn-sdk-web's `tokens.test.ts` checks
  its `CONTRAST_PAIRS` equal the annotation.
- **Logo.** An `https://` URL, ≤ 2048. The browser loads it as an `<img>`, so an SVG runs no
  script. Its origin must be in `edge.image-origins` (spec p2/05 D11) or the CSP blocks it; the
  shell then shows the product mark, and the editor warns. The write does not check the origin:
  the setting differs per environment. An uploaded logo waits for object storage.

### Manifest

`GET /api/ui/manifest` gains the to-one relationship `theme` (spec p2/09a → Later members): the
`ui-themes` row the caller's effective `ui.theme.active` names, always included, or `null`.
Attributes: `name`, `tokens`, `logo`, `density`, `defaultMode`. It is read in the manifest's
`TenantTx`, so nothing caches it.

### Shell

- `src/theme/apply.ts` applies `tokens[resolved mode]` through CSSOM (`applyTokens`), never a style
  element, on boot and whenever the resolved mode changes. Null returns to the built-in tokens.
- `mode.ts`: the effective mode is `ui.theme.mode`, else the theme's `defaultMode`. The entry module
  still applies `kelta_theme_mode` first, as a warm cache for the first paint; the server value
  wins after boot and rewrites the cache. A local mode with no server value is not pushed up.
- **Density** is `data-density` on `<html>`. `@kn/ui`'s `tokens.css` sets the control and table
  tokens per value; `compact` keeps today's values. In the user menu they are the actions
  `shell.theme-mode` and `shell.density` (spec p2/22 → Regions), so a tenant can move or remove
  them. Both write `/api/me/setting-values`.
- **First paint.** The last theme is kept in `localStorage` `kelta_theme:<slug>` and applied before
  mount, so a themed tenant does not flash the defaults on reload. Sign-out removes it.
- **Brand** (`Brand` in `src/chrome/parts.tsx`, shared with the setup chrome): the theme's logo for
  the resolved mode, `alt` the workspace name. A load failure falls back to the mark.
- A theme change reaches a shell at its next manifest read; slice 33 adds the live rebuild.
- Test ids: `theme-mode-<mode>`, `density-<value>`, `brand-logo`, `brand-mark`, `theme-tokens`,
  `contrast-<foreground>-<background>-<mode>`.

### Editor

Craig, 2026-11-06: no admin UI is hard coded (`specs/p2/41-admin-as-views.md`). The theme editor is
a view of blocks, not a setup page. This slice adds one block to the catalog, `kn.theme-tokens`
(`@kn/blocks`), with a descriptor like any other: a color input per token and mode, a contrast
readout per pair, a preview of the catalog's common surfaces scoped to the preview element, and an
origin warning for the logo. It calls no private API. The view reads and writes `/api/ui-themes`
through ordinary data sources and actions, and an "Activate" action writes the tenant's
`ui.theme.active` through `/api/admin/setting-values`.

**p2/41 owns** the seeded admin view that uses this block, its route and hub entry, the WYSIWYG
editor, how an admin block stays out of a non-admin browser, and recovery of a broken admin view.
**This slice owns** `ui-themes`, its validation, the settings and `kn.theme-tokens`.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Light, dark and system modes; system follows `prefers-color-scheme` and tracks its changes. | `UI/context/ThemeContext.tsx:205`, `:451-459` |
| R2 | A mode change applies with no reload. | `ThemeContext.tsx` (requirement 16.5) |
| R3 | Text and controls meet WCAG AA contrast in both modes. | `ThemeContext.tsx` (requirement 16.7); spec p1/11 → Accessibility |
| R4 | A user's preference is private: another user cannot read or change it, and a foreign write is refused. | `RC/model/system/UiSystemCollections.java:134` |
| R5 | A preference survives a change of browser. | `ARC/1-user-preferences.md` §2 |
| R6 | Concurrent writes of one preference: last write wins, and no error reaches the user. | `ARC/1-user-preferences.md` §8 |
| R7 | Density choice: compact, normal, comfortable. | `ARC/2-list-power.md` §1 |
| R8 | Effective precedence is user, profile, tenant, tier, platform, default (kn-dev spec [p9/08](../p9/08-node-settings-and-branding.md) adds the caller's org-node path between profile and tenant). | spec p1/04 `RESOLUTION_ORDER`; kn-settings `model.rs:44` |
| R9 | A setting's value is validated by its schema at every scope. | spec p1/04 write checks 3–6 |
| R10 | Only a `client`, `userEditable` setting can be written by a user; any other key is not found. | spec p1/04 write check 2; `acceptance/platform/tests/settings-api.spec.ts` |
| R11 | The header and the setup chrome show the tenant's logo, with the tenant's name as its text alternative. | `UI/components/Header/Header.tsx:9` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Own writes are `/api/me/setting-values`**, not `PUT`/`DELETE /api/me/settings/{key}` (spec p1/04). | yes | `PUT` is not JSON:API (spec p2/40 A20). It mirrors `/api/admin/setting-values`. `acceptance/platform/` moves to it. |
| C2 | **No admin access to user values**: no `/api/admin/settings/{key}/users/{userId}`, no `?userId=` preview. | yes | Same job as today: preferences are owner-only (R4). Spec p1/04 proposed `MANAGE_USERS`, with no job behind it. An admin's lever is a profile value. See p2/28 Q1. |
| C3 | **No user-value cache**: no `moka` cache, no `settings.cache.max-users`, no `/internal/settings/users/{userId}`. | no | `userEditable` needs `client`, so only the two `/api/me` reads use a user value; one indexed read in their transaction replaces a cache and its invalidation. |
| C4 | User values write no history and no `ConfigChanged` (P4). | yes | Spec p1/04 write check 7 said they do. Nothing caches them, and preference churn is not config history. Profile values keep both. |
| C5 | `user-ui-preferences` (free-form `prefType`, `prefKey`) is not built. Each preference is a seeded setting. | yes | Cut or merged. Types, limits and defaults come from the definition. |
| C6 | Mode and density move from `localStorage` to user values, which roam. | yes | Spec p1/11 kept mode in the browser until now. |
| C7 | **Tenant themes are new.** Today's `ui-themes` idea has no data: the bootstrap uses fixed defaults. | yes | Spec p1/11 Q3; ROADMAP UI §4. |
| C8 | One theme per caller, by `ui.theme.active` at tenant or profile scope. A user picks mode and density, not a tenant theme. | yes | Brand is the tenant's call; a user's job is readability. |
| C9 | A failing contrast pair is refused, not warned (Q2). | yes | A tenant theme must not break R3. |
| C10 | `setting-values`' natural key gains `profileId` (spec p2/08's `tenant:<key>` form is unchanged for tenant values). | yes | Two profiles can hold one key. |
| C11 | The editor is a view with one catalog block, not a setup page or a field widget. | yes | Craig, 2026-11-06; `specs/p2/41-admin-as-views.md`. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `user-ui-preferences` | C5 | spec p2 Q1c |
| `branding.applicationName`, `faviconUrl` | Fixed defaults with no tenant data. The workspace name and product mark do the job (spec p1/11 → Brand). | `UI/utils/bootstrapCache.ts:35` |
| The local-to-server one-time preference push | No tenant runs on Kelta Next yet, so nothing needs migrating from a browser. | `ARC/1-user-preferences.md` §3 |
| Fonts and radii in a theme | **Superseded by spec ops/ui-portability C6 (R35, R36):** a theme's `tokens.scale` sets platform font stacks (no web font, so no `font-src`), sizes, spacing and radii. Was: no job; a font needs `font-src`; the catalog's scale is fixed. | ROADMAP UI §4 lists tokens, logo, density, dark mode |
| Sign-in page branding | Q1. | |

## 5. Resolved product decisions — Craig, 2026-11-06

- **Q1. Sign-in pages are not themed in Phase 2.** Themes start after sign-in. Spec p1/11 C4 keeps
  the anonymous surface to the tenant view and discovery, so Phase 2 adds no public theme read and
  no change to kn-identity's pages. Branded sign-in lands with portal sign-in in Phase 5, where a
  tenant's own customers see it.
- **Q2. A color that fails WCAG AA is refused.** The write answers `400` per failing pair (C9). The
  editor shows which pair fails and by how much, and an admin adjusts it or changes the foreground
  token. There is no warn-only mode.
- **User values are owner only**, with no admin override: p2/28 Q1, resolved (C2).

## 6. Test map

`themes.spec.ts` is `acceptance/ui-runtime/tests/themes.spec.ts` (`@p2-23`).

| Rule | Test | Where |
|---|---|---|
| R1, R2, C6 | `themes.spec.ts › the mode applies at once and follows the user to another browser` | black-box, browser |
| R3, C9 | `themes.spec.ts › a pair below its contrast is refused with a pointer` | black-box |
| R3 | `core_metadata::theme::tests::contrast_matches_the_catalog_defaults`, `› a_pair_below_its_minimum_names_the_foreground_and_the_ratio`, `› the_ratio_is_wcag_two`; kn-sdk-web `tokens.test.ts › pairs equal the schema annotation` | unit |
| R4, P1, P2, P3 | `themes.spec.ts › a user value is private to its owner`; `kn_core::settings::it::a_user_value_is_private_to_its_owner`; `kn_core::authz_it::config_export::a_profile_value_exports_and_a_user_value_does_not` | black-box; kn-core |
| R5, R7 | `themes.spec.ts › density follows the user` | black-box, browser |
| R6 | `settings-api.spec.ts › concurrent writes to different rows both stick`; `kn_core::settings::it::a_user_value_is_private_to_its_owner` (the `PATCH`) | black-box; kn-core |
| R8 | `settings-api.spec.ts › precedence chain user to default`; `kn_core::settings::it::precedence_walks_user_profile_tenant` | black-box; kn-core |
| R9, R10, C1 | `settings-api.spec.ts › member edits own user value`; `kn_core::settings::it::own_writes_refuse_what_a_user_cannot_write` | black-box; kn-core |
| R10 | `themes.spec.ts › a key that is not user-editable is not found` | black-box |
| R11 | `themes.spec.ts › the logo shows with the tenant name and falls back to the mark` | black-box, browser |
| C2 | `themes.spec.ts › the admin API has no user scope` | black-box |
| C3 | `kn_core::routes` route-table snapshot; `core_settings::tests::no_user_cache` | kn-core unit |
| C4, P4 | `kn_core::settings::it::user_values_write_no_history_and_no_event` | kn-core |
| C5 | `core_model::tests::no_user_preference_collection` | kn-core unit |
| C7 | `themes.spec.ts › a theme round-trips and the manifest serves the active one`; `kn_core::authz_it::themes::the_active_theme_is_served_and_kept`, `› a_pair_below_its_contrast_is_refused`; `core_api::ui_manifest::tests::the_theme_is_a_to_one_relationship_with_its_presentation_only` | black-box; kn-core |
| C7 | `themes.spec.ts › the shell applies tokens through CSSOM with no style element` | black-box, browser |
| C7 | `themes.spec.ts › malformed tokens are refused` ; `› a member cannot read or write themes` ; `› another tenant's theme is not found` ; `› the active theme cannot be deleted` | black-box |
| C8 | `themes.spec.ts › a profile value picks that profile's theme` | black-box |
| C10 | `settings-api.spec.ts › precedence chain user to default` (two scope rows of one key); `metadata-contract/` round trip; `core_metadata::natural_key::tests::an_optional_part_with_no_value_adds_nothing` | black-box; kn-core unit |
| Definitions check | `core_settings::definitions::user_editable_needs_client_and_user` | kn-core unit |
| C11 | `themes.spec.ts › the editor saves a theme and activates it` | black-box, browser |

`metadata-contract/support/builders.ts` has the `ui-themes` builder; `validator.spec.ts` round-trips it and checks its schema constraints.

## 7. Contracts touched

- kn-protocol: `schemas/ui/ui-theme-tokens.v1.schema.json` (new, with `x-kn-contrast-pairs`);
  `schemas/config/types/ui-themes.v1.schema.json` and `setting-values.v1.schema.json` (generated);
  `schemas/ui/ui-manifest.v1.schema.json` (`theme`); `openapi/core/settings.yaml`
  (`/api/me/setting-values`, `x-kn-caller: member`; `scope: profile` on the admin resource).
- kn-sdk-rust: `kn-settings` context (`resolve.rs`: profile and user lookups).
- kn-core: migration (`setting_value`, `ui_theme`), `metadata/system/collections/ui-themes.json`,
  `setting-values.json`, the definitions. `core_authz::api` serves the manifest: a rule-10 path.
- kn-shell `src/theme/`, `src/chrome/parts.tsx`, `src/chrome/UserMenu.tsx`; `src/boot/` reads the
  manifest's `theme`: a rule-10 path.
- kn-sdk-web: `@kn/ui` density tokens in `tokens.css`; the `kn.theme-tokens` block's descriptor and
  catalog entry (spec p2/09).

## 8. Docs to update

kn-core `docs/config-types.md`, `docs/schema.md`, `docs/ui-routes.md`; kn-shell `CLAUDE.md`
(`src/theme/`); kn-dev `specs/p1/04-settings.md` (the Q29 markers, C1–C4),
`specs/p2/40-jsonapi-conformance.md` (`/api/me/setting-values`), `acceptance/platform/README.md`,
`acceptance/ui-runtime/README.md`, this status line, the `shell.end-user-shell` deferred line and
the `core.ui-meta.saved-views-favorites` row.

## 9. Implementation notes (2026-11-07)

Design calls made while building, for review:

- **Errors.** A failing pair is one `400` per pair and mode: code `contrast`, `source.pointer` at
  `/data/attributes/tokens/<mode>/<fg>`, `meta` `{mode, foreground, background, ratio, minimum}`,
  the ratio floored to two decimals so a reported ratio never reads as passing. A shape error's
  code is the JSON Schema keyword; a missing token is reported at the map that lacks it
  (`…/tokens/light`, "muted-fg is required"). Contrast runs only on a well-formed map.
- **Validation in the hook.** A `JSON` field's `schema` documents the value but the pipeline does
  not check it, so `ui-theme-rules` validates `tokens` against `ui-theme-tokens.v1` and `logo`
  against `ui-theme-logo.v1` (a separate schema: https only, 2048 characters). Without it a
  `#111111;background:url(x)` value was stored. The pairs come from the schema's
  `x-kn-contrast-pairs` annotation (17 pairs), so kn-core holds no copy.
- **Delete guard.** `ui.theme.active` holds an `x-kn-ref` (`by: key`, `onDelete: restrict`), so a
  missing theme name is refused on write and deleting the active theme answers `409 IN_USE`, with
  no theme-specific code.
- **Manifest.** `theme` is a required to-one relationship (null when none is active); `included`
  carries only `name, tokens, logo, density, defaultMode`: no audit fields or `displayName`.
- **Shell.** Tokens are applied through CSSOM on `<html>`; the first-paint cache
  (`kelta_theme:<slug>`) applies tokens only, not density. A mode or density chosen in another
  tab is read again only on reload. A failed own-value write is silent; on a `409` the shell
  `PATCH`es the `meta.id` row. The logo has `referrerPolicy="no-referrer"` and falls back to the
  mark on a load error. The end-user JavaScript budget (B5) rose to 819,343 + 4% (852,117).
- **Block.** `kn.theme-tokens` has `placements: []`: the view runtime's events carry no payload,
  so wiring it to a save action is p2/41's. The descriptor does not list token names, the block
  shows no logo image, and `imageOrigins` is a bindable prop.
- **Catalog.** kn-shell#65 renamed `shell.search-results`' hit test id to `search-hit-{id}`
  (p2/32): `component.v1` allows one placeholder, which kept the catalog from kn-protocol.
- **Accepted risks.** The logo's origin is not checked on write (spec: CSP decides what loads).
  `acceptance/platform › seeded defaults` no longer expects `settings.cache.max-users` (C3).
