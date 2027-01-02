# acceptance/ui/ — Kelta Next's shell and catalog in a browser

Playwright browser specs for slice p1/11 (kn-shell, kn-sdk-web). Spec:
[`kn-dev/specs/p1/11-catalog-shell.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/11-catalog-shell.md)
(reviewed 2026-11-01). UI routes, markup and test ids are not external contract (agent guide
rule 2), so every case is a Kelta Next case (spec §6, Q5). The 35 Phase 1 gate cases are ports of
kn-acceptance's reference suite `ui/` (today's Kelta), retired with Java compatibility, with the
same titles and flows; "Differences from `ui/`" lists every change. The suite signs in
through kn-identity's form, never through a direct-login API (spec Q17).

**Status (2026-11-02): passed at the Phase 1 gate.** Every gate case of this folder passed twice in a
row on both topologies (kn-dev `gate.yml` run 41391314036, kn-acceptance `80171bb`): 108 on
all-in-one and 109 on split, the two setup steps included; [`../gate/p1.yaml`](../gate/p1.yaml)
lists the excluded cases with their reasons. The dated notes below record the runs before the gate.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/ui.ts` | shared environment, slice gating, the sign-in driver, issuer helpers, the API helper, the data factory | — |
| `support/slices.ts` | a later phase's slice gating for any spec: `forSlice('p2/02')` (the `@p2-02` tag and the skip until built), `sliceBuilt` (../gate/README.md → Later-phase cases) | — |
| `support/pages.ts` | page objects | — |
| `support/csp.ts` | CSP helpers: violations, directives, inline scripts and their hashes | — |
| `support/setup-mfe.ts` | `setupMfeBuilt()` (`sliceBuilt('p2/09a')`, for the Phase 1 cases p2/09a changes), the request log, the JavaScript byte counter, the budget | — |
| `tests/auth.setup.ts` | the `kn-ui-setup` project: sign-in through the form, saved state | Q17 |
| `tests/auth/login.spec.ts` | gate 1–2 | R6, R7, C12 |
| `tests/auth/logout.spec.ts` | gate 3 | R12, R15 |
| `tests/auth/unauthorized.spec.ts` | gate 4–6 | R2, R4, C6, C24; p2/09a C3 (the member case, once p2/09a is built) |
| `tests/auth/real-sign-in.spec.ts` | gate 7 | R5, R13 |
| `tests/auth/workspaces.spec.ts` | gate 8–9 | R10, R14, R16 |
| `tests/auth/bootstrap.spec.ts` | Kelta Next suite | R4, R8, R13, R29, C4, C5, C17, C21 |
| `tests/auth/refresh.spec.ts` | Kelta Next suite (09b) | R10, R11, C23 |
| `tests/admin/collections-crud.spec.ts` | gate 10–16 | R17, C8, C13 |
| `tests/admin/collection-wizard.spec.ts` | gate 17–22 | R18, C9 |
| `tests/admin/collection-fields.spec.ts` | gate 23–25 | R19 |
| `tests/end-user/record-crud.spec.ts` | gate 26–30 | R21–R24, C10 |
| `tests/end-user/record-list.spec.ts` | gate 31–35 | R20 |
| `tests/end-user/home-nav.spec.ts` | inventory row suite | R28 |
| `tests/end-user/realtime.spec.ts` | Kelta Next suite (spec p2/02; the two cases of `ui/tests/end-user/realtime-updates.spec.ts` ported with their titles) | p2/02 S1, S3, S4, C13 |
| `tests/admin/picklist-fields.spec.ts` | `core.metadata.picklists` |
| `tests/admin/profiles.spec.ts` | Kelta Next suite (spec p2/04; the jobs of `ui/tests/admin/security/profiles.spec.ts` and `profile-detail.spec.ts`, by role and accessible name). Tagged `@p2-04` (`forSlice('p2/04')`): skips until p2/04 is built, and the Phase 1 gate leaves it out by rule | p2/04 R13, R15, R16, C5, C6 |
| `tests/end-user/api-tokens.spec.ts` | Kelta Next suite (spec p2/01; tagged `@p2-01`, `forSlice('p2/01')`: skips until p2/01 lands). 3 passed on a local p2/01 stack, 2026-11-02 (spec p2/01 §9) | p2/01 R17, C14 |
| `tests/admin/user-api-tokens.spec.ts` | Kelta Next suite (spec p2/01; tagged `@p2-01`: skips until p2/01 lands). On a local p2/01 stack, 2026-11-02, it stopped before the dialog: the setup bundle's user page answered "Collection not found" (its collection read predates spec p2/40; spec p2/01 §9) | p2/01 R18, C14 |
| `tests/admin/security-audit.spec.ts` | Kelta Next suite (spec p2/11; tagged `@p2-11`, `forSlice('p2/11')`: skips until p2/11 lands). All pass on a local all-in-one gate stack, 2026-11-06 | p2/11 R1, R2, C5 |
| `tests/shell/routes.spec.ts` | Kelta Next suite | R1–R3, C1, C19 |
| `tests/shell/users.spec.ts` | inventory row suite (`core.identity-data.users`) | C19 |
| `tests/admin/user-delivery-actions.spec.ts` | Kelta Next suite (spec p2/17; tagged `@p2-17`, `forSlice('p2/17')`). All pass on a local all-in-one stack with a real Mailpit, 2026-11-06. Its `P5.03 setup verification action` case (`forSlice('p5/03')`, 2026-12-06) is not yet run on a stack | p2/17 R1, R16, C6; p5/03 C11 (the admin action) |
| `tests/end-user/device-sessions.spec.ts` | Kelta Next suite (spec p8/03; tagged `forSlice('p8/03')`: skips until p8/03 lands). A device-grant session approved on the approve form and signed out on the devices page; not yet run on a stack | p8/03 R48, R49 |
| `tests/shell/setup-hub.spec.ts` | inventory row suite | R26, C7 |
| `tests/shell/resource-browser.spec.ts` | inventory row suite | R27 |
| `tests/shell/security.spec.ts` | Kelta Next suite | C2, C3, C16, C25; p2/09a C4 (`script-src` and the inline import map, once p2/09a is built) |
| `tests/shell/setup-mfe.spec.ts` | Kelta Next suite (spec p2/09a; every case skips until p2/09a is built) | p2/09a C1–C5, C7, D4, D5, D7, D9, R1, R4, R6, R8, R9 |
| `tests/admin/component-catalog.spec.ts` | Kelta Next suite (spec p2/09: the component catalog page, `setup` bundle code, so it also needs p2/09a; "lists what uses a component" needs p2/08). Tagged `@p2-09` (`forSlice('p2/09')`): skips until p2/09 is built, and the Phase 1 gate leaves it out by rule | p2/09 R3, R6–R8, C5–C7, D5, Q1 |
| `tests/admin/setup-forms.spec.ts`, `setup-words.spec.ts`, `setup-links.spec.ts` | Kelta Next suite (spec p8/43; tagged `@p8-43`, `forSlice('p8/43')`): the generated editor's controls, every label and help text a config type serves, and where Setup's lists, entries and tabs lead. All 18 pass on a local all-in-one stack, 2027-01-01 | p8/43 R1–R26 |
| `tests/admin/message-template-editor.spec.ts` | Kelta Next suite (spec p8/45; tagged `@p8-45`, `forSlice('p8/45')`): the mail template editor: New, the preview and its frame, sample values and a test, HTML instead of blocks. All 4 pass on a local native stack, 2027-01-02 | p8/45 R26, R37–R39 |
| `tests/admin/editor-session.spec.ts` | Kelta Next suite (spec p8/45; tagged `@p8-45`, `forSlice('p8/45')`): undo, the kept draft, the leave question and the answer to a conflict in the PDF, form and mail template editors. All 6 pass on a local native stack, 2027-01-02 | p8/45 R2, R3, R5, R7 |
| `tests/shell/errors.spec.ts` | Kelta Next suite | R29, C18 |
| `tests/shell/a11y.spec.ts` | Kelta Next suite | R32 |

Rules covered elsewhere are not repeated here:

- The router's ranking, targets, any-of permissions and the unknown-component placeholder (C1,
  C6), PKCE, the callback's checks (`state`, the `iss` parameter, the transaction's slug, the
  return path) and the ID-token checks (R8, R9), the error-code messages (R7), refresh under
  the lock (R11), the loop guard's budget (R13, C5), the HTTP client's destination rule and
  the issuer client, remembered workspaces and the slug check (R14, R16, C11), recent records
  (R28), theme mode and CSSOM (R31, C14), messages and plurals (C15), the Trusted Types policy
  (C25) and the chunk reload (C16): kn-shell and kn-sdk-web unit tests (spec §6).
- Block behavior (sorting, search, pagination, form validation and pointers, inline edit, the
  conflict prompt, the second confirmation, empty values, dialog roles, the record `id` as the
  display value) and axe, visual and CSP checks of every story: kn-sdk-web component tests.
- The seed's checks (C1, C24) and the renderer keys (X6): kn-core unit tests, one per check.
- The `shell` profile's values as data, the `{issuerOrigin}` placeholder and the optional
  `kn-shell` upstream: spec 10's kn-edge tests (X1, X15).
- The refresh cookie's server side (set, read, cleared, the `Origin` check): spec 09b's own
  suites (X16).

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/ui/`; kn-dev's `extract_acceptance.py` reads this table
as `kn-dev:acceptance/ui/<test>`, and the Phase 1 parity report (kn-dev spec p1/12) maps each gate case
to the rows of its file. Slice p1/11's specs, by spec 11 §6; the setup step signs in through the
form, so it is an entry too.

| Test | Inventory rows |
|---|---|
| `tests/auth.setup.ts` | `shell.login-pages`, `identity.password-login` |
| `tests/auth/login.spec.ts` | `shell.login-pages` |
| `tests/auth/logout.spec.ts` | `shell.login-pages`, `identity.sessions-signout` |
| `tests/auth/unauthorized.spec.ts` | `shell.login-pages`, `shell.routing` |
| `tests/auth/real-sign-in.spec.ts` | `shell.login-pages`, `identity.password-login` |
| `tests/auth/workspaces.spec.ts` | `shell.login-pages` |
| `tests/auth/bootstrap.spec.ts` | `shell.login-pages`, `shell.routing` |
| `tests/auth/refresh.spec.ts` | `shell.login-pages`, `identity.refresh-rotation` |
| `tests/admin/collections-crud.spec.ts` | `shell.record-pages`, `core.metadata.collections` |
| `tests/admin/collection-wizard.spec.ts` | `core.metadata.collection-wizard` |
| `tests/admin/collection-fields.spec.ts` | `core.metadata.fields`, `core.metadata.field-types` |
| `tests/end-user/record-crud.spec.ts` | `shell.record-pages`, `core.query.record-crud` |
| `tests/end-user/record-list.spec.ts` | `shell.record-pages`, `core.query.list-query` |
| `tests/record-page.spec.ts` | `shell.record-pages`, `shell.ui-portability` |
| `tests/list-view.spec.ts` | `shell.record-pages`, `core.ui-meta.list-views` |
| `tests/end-user/home-nav.spec.ts` | `shell.end-user-shell` |
| `tests/end-user/realtime.spec.ts` | `edge.realtime` |
| `tests/end-user/record-history.spec.ts` | `core.audit.record-versions`, `shell.activity-timeline` |
| `tests/admin/picklist-fields.spec.ts` | `core.metadata.picklists` |
| `tests/admin/profiles.spec.ts` | `core.authz.profiles`, `core.authz.permission-catalog`, `core.metadata.collection-wizard` |
| `tests/end-user/api-tokens.spec.ts` | `core.identity-data.pats` |
| `tests/admin/user-api-tokens.spec.ts` | `core.identity-data.pats` |
| `tests/admin/security-audit.spec.ts` | `core.audit.security-audit-log`, `core.audit.login-history` |
| `tests/shell/routes.spec.ts` | `shell.routing` |
| `tests/shell/users.spec.ts` | `core.identity-data.users` |
| `tests/shell/setup-hub.spec.ts` | `shell.setup-hub` |
| `tests/shell/resource-browser.spec.ts` | `shell.resource-browser` |
| `tests/shell/security.spec.ts` | `shell.routing` |
| `tests/shell/errors.spec.ts` | `shell.record-pages` |
| `tests/shell/a11y.spec.ts` | `sdk.components`, `shell.routing`, `shell.end-user-shell`, `shell.related-list-editing` |
| `tests/admin/formula-fields.spec.ts` | `core.metadata.field-types`, `core.metadata.fields` |
| `tests/admin/validation-rules.spec.ts` | `core.metadata.validation-rules` |
| `tests/end-user/validation-rules.spec.ts` | `core.metadata.validation-rules` |
| `tests/end-user/conditional-fields.spec.ts` | `core.metadata.conditional-fields` |
| `tests/end-user/derived-values.spec.ts` | `core.metadata.derived-values` |
| `tests/end-user/record-form-saved.spec.ts` | `core.metadata.derived-values` |
| `tests/end-user/related-list-grid.spec.ts` | `shell.related-list-editing` |
| `tests/end-user/data-table-references.spec.ts` | `shell.related-list-editing` |
| `tests/end-user/value-display.spec.ts` | `core.metadata.value-display`, `shell.icon-set` |
| `tests/admin/rollup-auto-number-fields.spec.ts` | `core.formula.rollup-summary`, `core.formula.auto-number` |
| `tests/admin/generated-config-editors.spec.ts` | `core.audit.setup-audit-trail` | @p2-19 |
| `tests/admin/record-policy-setup.spec.ts` | `core.metadata.seal-rules`, `core.metadata.lifecycles` | @p2-47, @p10-01 |
| `tests/admin/setup-forms.spec.ts` | `shell.setup-hub`, `core.audit.setup-audit-trail`, `core.metadata.fields` | @p8-43 |
| `tests/admin/setup-words.spec.ts` | `core.audit.setup-audit-trail` | @p8-43 |
| `tests/admin/setup-links.spec.ts` | `shell.setup-hub`, `core.calendars.data` | @p8-43 |
| `tests/admin/message-template-editor.spec.ts` | `notify.email-templates` | @p8-45 |
| `tests/admin/editor-session.spec.ts` | `documents.template-editor`, `documents.forms`, `notify.email-templates` | @p8-45 |
| `tests/admin/generated-admin-workflows.spec.ts` | `core.audit.setup-audit-trail` | @p2-19 |
| `tests/end-user/search.spec.ts` | `core.search.full-text` |
| `tests/admin/search-settings.spec.ts` | `core.search.search-settings` |
| `tests/tree/render.spec.ts` | `shell.tree` |
| `tests/tree/search.spec.ts` | `shell.tree` |
| `tests/tree/persist.spec.ts` | `shell.tree` |
| `tests/tree/access.spec.ts` | `shell.tree` |
| `tests/tree/hierarchy-views.spec.ts` | `shell.tree` |
| `tests/tree/scale.spec.ts` | `shell.tree` |
| `tests/tree/select.spec.ts` | `shell.tree` |
| `tests/tree/reparent.spec.ts` | `shell.tree` |
| `tests/tree/tree-select.spec.ts` | `shell.tree-select` |
| `tests/admin/clean-ups.spec.ts` | `core.retention.policies` | @p8-44d |

`tests/shell/setup-mfe.spec.ts` has no row: slice p2/09a has none (its spec §1), and the module
half of bundle loading stays with `core.modules.ui-bundles` (Phase 4).
`tests/admin/component-catalog.spec.ts` has no row either: slice p2/09 has none (its spec §1).

## Projects

- `kn-ui-setup` signs in through kn-identity's form once per run and saves the browser state
  under `.auth/` (the admin, and the member user when set). `.auth/` is gitignored: it holds the
  access and ID tokens and, from 09b, the HttpOnly refresh cookie.
- `kn-ui` runs every spec on the admin's saved state. Specs that must start signed out (login,
  logout, real sign-in, boot) set `storageState: SIGNED_OUT` themselves.

## Environment

Required, no defaults (agent guide rule 0): the origin, the slug and the accounts come from the
environment. The full list is the header of `support/ui.ts`.

| Variable | What | Needed by |
|---|---|---|
| `UI_BASE_URL` | the Kelta origin (the edge), no slug, no trailing slash | every case |
| `UI_TENANT_SLUG` | the workspace the suite signs in to | every case |
| `UI_USERNAME`, `UI_PASSWORD` | a System Administrator of that workspace, with a password and no second factor | every case |
| `UI_MEMBER_USERNAME`, `UI_MEMBER_PASSWORD` | a user of the workspace with `API_ACCESS` but not `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS`, `VIEW_ALL_DATA` or `MODIFY_ALL_DATA` | optional: access denied in place |
| `UI_NO_API_USERNAME`, `UI_NO_API_PASSWORD` | a user of the workspace without `API_ACCESS` (spec 06's Minimum Access profile) | optional: the boot `403` case |
| `API_TOKEN` | an admin access token for data setup (default: the one `kn-ui-setup` saved) | optional |
| `UI_SECURE_ORIGINS` | `1` when `UI_BASE_URL` is plain http on a host other than localhost | optional |
| `KN_PHASE`, `KN_SLICES` | what the stack has built; unset at the gate | "runs when … lands" |
| `SETTLE_MS` | how long a change may take to reach every replica (default 2000) | optional |

The admin account needs a password it may keep. From slice 09b a password set by `kn
bootstrap` must be changed at the first sign-in, and the sign-in driver does not change it. On
kn-dev's test stack, run [`../platform/identity-first-access.sh`](../platform/identity-first-access.sh)
first (`OIDC_PASSWORD=<the suite's password>`) and use its `OIDC_USERNAME` as `UI_USERNAME` and
the same password as `UI_PASSWORD`; its `OIDC_ISSUER`'s last segment is `UI_TENANT_SLUG`.

## When each one runs

- Every file calls `requireSlices(...)`: it skips unless the boot path (03, 04, 06, 08, 09a, 10,
  11) and its own extra slices are built (`KN_SLICES`). Extra slices:
  - 07: every admin, end-user, routes, users, resource-browser, errors and a11y case, the CSP
    case of `security.spec.ts` and the recent-records case of `logout.spec.ts`;
  - 09b: `logout.spec.ts`, `refresh.spec.ts` and the "refresh at boot" cases of
    `bootstrap.spec.ts`.
- A case of a later phase's slice takes `forSlice('p2/02')` (`support/slices.ts`) on its describe or
  test: it is tagged `@p2-02`, skips with "runs when p2/02 lands" until the stack has the slice,
  and is out of the Phase 1 gate by rule ([`../gate/README.md`](../gate/README.md) → Later-phase
  cases). `end-user/realtime.spec.ts` takes `p2/02`, `shell/setup-mfe.spec.ts` `p2/09a`.
- `end-user/realtime.spec.ts` was not run on 2026-11-02: kn-core `v0.23.0` drops
  `/api/me/identity` (spec p2/40 C12), and kn-shell `v0.2.0`'s boot still reads it, so the shell
  does not start on that core until kn-shell moves to `/api/me`. The second collection is opened
  from `#main-navigation`, as a user does, not by URL.
- (review 2026-11-01, finding 14) `refresh.spec.ts` runs on any stack: it moves its own
  session's `expiresAt` close instead of needing short-lived access tokens.
- `unauthorized.spec.ts › a page the user may not open shows access denied in place` needs the
  member user; it skips without `UI_MEMBER_USERNAME`.
- `bootstrap.spec.ts › a user without API_ACCESS sees access denied, not sign-in` needs the
  no-API user; it skips without `UI_NO_API_USERNAME`.
- `security.spec.ts › sign-in works with the issuer on its own origin` skips unless the issuer
  base's origin differs from `UI_BASE_URL`'s (the gate's split topology).
- At the gate (slice 12), all of them run once per topology. (review 2026-11-01, finding 1) The
  split topology puts the app on `http://app.localhost:<port>` and the issuer base on
  `http://auth.app.localhost:<port>`: two origins, one site, as production (spec A3). Its setup
  step writes the app origin to the SPA client's redirect URIs and to
  `identity.cors.allowed-origins` (spec X4).

## Fixtures

- **Workspace.** `UI_TENANT_SLUG` names an existing workspace; `UI_BASE_URL` is the Kelta origin
  (the edge) without the slug.
- **Admin.** `UI_USERNAME` / `UI_PASSWORD`: a System Administrator of the workspace with a
  password and no second factor.
- **Member.** `UI_MEMBER_USERNAME` / `UI_MEMBER_PASSWORD` (optional): a user of the same
  workspace whose profile holds `API_ACCESS` but not `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`,
  `MANAGE_USERS`, `VIEW_ALL_DATA` or `MODIFY_ALL_DATA`.
- **No-API user.** `UI_NO_API_USERNAME` / `UI_NO_API_PASSWORD` (optional): a user of the same
  workspace without `API_ACCESS` (spec 06's Minimum Access profile).
- **Data.** Collections are made through `POST /api/collection-definitions` with names
  `acc_p111_<prefix>_<hex>` and force-deleted after each test (`DataFactory.cleanUp` in `support/ui.ts`). An
  inactive collection is ready when it reads back inactive: it has no record route. Collections
  the wizard creates are tracked by name. Records live in those collections. Users the users
  suite creates (`acc-p111-user-<hex>@example.invalid`) are set `INACTIVE` after the test:
  users are never deleted (spec 06 C12).
- **Browser storage.** Tests write the shell's session format in exactly three places (spec
  Sign-in): the workspaces case (a remembered workspace, as the reference does), the bootstrap
  cases (a stale, expired or foreign session) and the refresh case (its own `expiresAt`).

## Running

From this folder (`acceptance/ui/`), on a Kelta Next stack that serves the shell through the edge
(kn-dev's dev stack, once it runs kn-shell). Localhost is a secure context, so PKCE works
without flags:

```bash
npm ci
npx playwright install chromium
export UI_BASE_URL=http://localhost:8080
export UI_TENANT_SLUG=<workspace slug>
export UI_USERNAME=<admin username> UI_PASSWORD=<admin password>
export UI_MEMBER_USERNAME=<member username> UI_MEMBER_PASSWORD=<member password>   # optional
export UI_NO_API_USERNAME=<no-API username> UI_NO_API_PASSWORD=<no-API password>   # optional
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10,11       # what the stack has built; unset at the gate
npx playwright test
```

From a container on the compose network, where the origin is not localhost:

```bash
export UI_BASE_URL=http://<edge host>:8080 UI_SECURE_ORIGINS=1
```

`UI_SECURE_ORIGINS=1` switches to full Chromium with
`--unsafely-treat-insecure-origin-as-secure` (the headless shell ignores the flag). kn-identity
must also accept the origin: the stack's setup step writes it to the SPA client's redirect URIs
and to `identity.cors.allowed-origins` (spec X4; the shipped seed lists only the Vite dev
origin), and `KELTA_AUTH_ISSUER_URI` for kn, kn-identity, kn-edge and kn-shell names the issuer
base.

### At the gate

The Phase 1 gate (kn-dev spec p1/12, [`../gate/`](../gate/README.md)) runs this suite in its runner
image, whose Chromium is the pinned Playwright image's own: it never runs `npx playwright
install`. The edge is reached on loopback names, so `UI_BASE_URL` is `http://localhost:8080`
(all-in-one) or `http://app.localhost:8080` (split) and `UI_SECURE_ORIGINS` stays unset;
`KN_SLICES` is unset and `KN_PHASE=1`. The setup hub's filter case and, on all-in-one, the
issuer-origin case are excluded there, with their reasons in [`../gate/p1.yaml`](../gate/p1.yaml);
the cases tagged for a Phase 2 slice are out by rule.

## Differences from `ui/`

| Gate case | `ui/` (today's Kelta) | `acceptance/ui/` (Kelta Next) | Why |
|---|---|---|---|
| all | signs in once through kelta-auth's direct-login API; a fixture re-injects tokens on every navigation | signs in once through kn-identity's form (`auth.setup.ts`) and reuses the browser state | spec Q17 |
| all | slug from `E2E_TENANT_SLUG`, default `default`; credentials default to a fixed e2e account | slug and credentials required from the environment, no defaults | agent guide rule 0 |
| 2 | any visible button | exactly one `type="button"` sign-in button | spec C12 |
| 3 | runs only with `E2E_REAL_SIGN_IN=true` | always runs (from 09b) | spec Q17, X5 |
| 7 | runs only with `E2E_REAL_SIGN_IN=true` | always runs | spec Q17 |
| 9 | slug `e2e-other`; the planted session holds a refresh token | slug `acc-p111-other`; the planted session is live by `refreshExpiresAt` and holds no refresh token | test fixture naming; spec finding 2 (the refresh token is a cookie) |
| 10–16, 17, 25 | the collections page's own ids: `collections-page`, `collections-table`, `collection-row-<i>`, `name-filter`, `status-filter`, `show-system-toggle`, `header-created`, `create-collection-button` | the record-list block's default ids: `record-list`, `data-table`, `row-<i>`, `filter-name`, `filter-active`, `filter-systemCollection`, `header-createdAt`, `new-button` (`delete-button-<i>`, `confirm-dialog-confirm` and `header-name` are unchanged) | spec finding 15: route data carries no test ids |
| 12 | name filter matches name or display name, in the browser | name filter on the server, API name only; exactly one row | spec C8 |
| 13 | one active collection, any rows | an active and an inactive collection; only the active one listed | stronger |
| 14 | compares first rows only | also checks `aria-sort` | spec R20, R32 |
| 16 | waits for cross-pod propagation, reloads, filters again | the list refetches itself; no reload | spec C8 |
| 18 | four steps (step 3 Authorization) | three steps (step 3 Review); current step from `aria-current="step"`, not a CSS class | spec C9 |
| 21 | opens the field editor only | adds a field through the dialog and checks the row | spec field dialog |
| 22 | three Next clicks, no fields | two Next clicks, one field; checks the single `POST /api/collection-definitions` call and the detail page | spec C9, C20 of spec 07 |
| 23, 24 | field name in cell 1 (after a drag handle); types `string`, `number`, `boolean` | field name in cell 0; types `STRING`, `DOUBLE`, `BOOLEAN`; each row shows its type's `displayName` (`field-types` by `key`) | spec 03 type names |
| 26 | any URL under `/app/o/<c>` | the new record's detail page | spec Record form |
| 28 | any URL under `/app/o/<c>` | the record's detail page, with the new value | spec Record form |
| 29 | seeds a page layout first | no layout; checks one-field `PATCH` with `If-Match` | spec C10, R23 |
| 33–35 | pass when search, the sortable header or pagination is missing | each control required and its effect checked; the page size is the `/api/me/settings` item `query.page-size.default` | spec R20 |

The inventory rows' suites change the same way: setup-hub test ids use route names
(`setup-item-core.collections`, spec C7), the navigation case uses the configured slug (the
reference hardcodes `/default`), and "shows favorites section" and the menu-group case are not
ported (Phase 2, spec §4). The two cases of the setup home's
counts and group tabs went with them (kn-dev spec p8/36 C5). The users suite is new: today's `/users` creates users with a
profile and invites portal users; Phase 1 creates a user and gives them a one-time sign-in link
(spec Users).

## First-run notes

- **One run, one access-token lifetime.** Every context starts from the same saved session,
  refresh cookie included, and spec 09b rotates refresh tokens. Two contexts spending the same
  refresh token would trip reuse detection and end the session for all. `globalTimeout`
  (50 min) keeps a run inside the 1 h access token, so no shared context refreshes. Every case
  that may refresh signs in on its own (bootstrap, logout, refresh, the split-topology case).
- **The field dialog** is driven by its labels ("Name", "Display name", "Type", "Add field",
  "Save"), and its Type control is a native `<select>` whose option values are the
  `field-types` keys (spec Collection wizard). If the implementer changes either, change
  `fillFieldDialog` in `support/pages.ts`.
- **Sort** clicks the button inside the column header and reads `aria-sort` from the header
  (`th`, test id `header-<field>`).
- **`bootstrap.spec.ts`** counts navigations to discovery's `authorization_endpoint`. A tab
  makes at most two automatic trips in 5 minutes, and Ready never clears the count (spec Loop
  guard). The login page's own start inside `signInThroughForm` is the tab's first, so a case
  that signs in and then breaks the session sees at most one more. With the issuer's session
  still alive, that trip signs the browser straight back in.
- **Faked issuer answers** (`route.fulfill` on discovery or the token endpoint) carry
  `Access-Control-Allow-Origin` and `Access-Control-Allow-Credentials` (`issuerCorsHeaders()`):
  with the issuer on its own origin those calls are cross-origin.
- **`a11y.spec.ts`** runs axe with the WCAG 2.0, 2.1 and 2.2 A/AA tags and fails only on
  `serious` and `critical`. Moderate findings show in the report.


## P2/26 and P2/27 UI cases

`tests/end-user/validation-rules.spec.ts`, `tests/admin/validation-rules.spec.ts` and
`tests/admin/rollup-auto-number-fields.spec.ts` cover specs p2/26 and p2/27. They passed on a local
all-in-one stack with kn-shell's Validation rules tab and field dialog controls; no gate run is implied.

## P8/14 icons and value display UI cases

`tests/end-user/value-display.spec.ts` covers spec p8/14 R7, R10, R11 and R20–R24
(`forSlice('p8/14')`, tag `@p8-14`): a money field's format, a rule's icon and tone on a negative
amount, flags from a picklist value and from a string, a list column's display over the field's,
and the collection icon in the record header. Not yet run: the slice is a draft.

## P8/15 line grid UI cases

`tests/end-user/related-list-grid.spec.ts` covers spec p8/15 R6, R12, R14, R16, R18 and R21
(`forSlice('p8/15')`, tag `@p8-15`) over `support/line-grid.ts` (a quote, its lines with a numeric
`position` and a self `parent`, and a published view of the quote's `kn.record-detail` with one
`kn.related-list`): a line edits in place and saves as one `PATCH`, a stale line shows the conflict
and reloads, Add and Add under write the references and a position after the last, Delete confirms,
the row menu's Move down reorders from the keyboard, and the totals count rows past the page.
`tests/end-user/data-table-references.spec.ts` covers R29–R31: a reference column shows the
target's label from one `include` read, and the member, who cannot read the target, sees
"Record unavailable". `tests/shell/a11y.spec.ts › the line grid has no violations` scans the
treegrid closed, with a row open and with the delete confirmation (R24). Not yet run against a stack.

## P8/13 conditional fields UI cases

Spec p8/36 E ([the form summary](../../specs/p8/36-workbench.md), `forSlice('p8/36')`) adds one case each to
`derived-values.spec.ts` (the summary follows the form), `conditional-fields.spec.ts` (an alert in the rail) and
`record-crud.spec.ts` (Save stays in view and never covers the focused input).

`tests/end-user/conditional-fields.spec.ts` covers spec p8/13 R17–R19 (`forSlice('p8/13')`, tag
`@p8-13`): a field shows and hides as its controller changes, is left out of a create, and is
cleared on an update's save after a notice. **Run (2026-12-05, slice p8/13 built):** `KN_PHASE=8
KN_SLICES=p8/13` on a local all-in-one test stack (`compose.yaml` + `compose/overlays/test.yaml`) built from the
slice's branch: both cases passed.

## P8/16 derived values and the saved event UI cases

`tests/end-user/derived-values.spec.ts` covers spec p8/16 R19 and R20 (`forSlice('p8/16')`, tag
`@p8-16`): picking a reference fills a lookup's derived value and the chain after it in the form,
a non-editable derived field is read-only, and the create leaves both to the server.
`tests/end-user/record-form-saved.spec.ts` covers R21–R23 and R26: a published view's
`kn.record-form` presets the parent from a bound `fieldControls.<field>.value`, and its wired
`saved` action returns to the parent instead of `routes.detail`.

## P2/16 formula UI acceptance

`tests/admin/formula-fields.spec.ts` covers the real prospective wizard, shared existing-field
editor and actual computed-record rendering. It uses current-profile object grants through
ordinary APIs before record access, never implicit custom-collection authority. It requires the
final16 Core/Protocol/SDK/Shell/WASM source cohort: missing FORMULA type, schema-only wizard,
formula-checks201 or preview assets fails the selected cases rather than skipping them.

No mocks/SQL/test-only endpoint. Explicit samples are source values only; NUMBER sample values
are quoted exact decimals. The preview case requires a real successful WASM asset fetch and
checks an exact value beyond JavaScript's safe number range. The rendering case uses actual
CURRENCY data and typed-null DIVISION_BY_ZERO resource metadata. Preparation typecheck and
discovery are not deployed evidence. Both topologies and the full Phase2 gate remain pending.


P2/19 has 9 browser cases on the seeded setup views (spec p2/41): every config type's
`/config/<type>` editor, a failed list is an error, a create through the generic form; a stale
save refused with the draft kept, the audit trail's `filter[before]` pages and Refresh; history
compare and revert; settings source apart from the override; quota states (controlled read
responses: rendering only, not backend enforcement); the data dictionary's graph; a confirmed
tenant status move (the case creates a disposable tenant and decommissions it).

## P2/30 record history cases

`tests/end-user/record-history.spec.ts` holds spec p2/30's History tab and activity timeline cases
(R16–R24). They passed on a local all-in-one test stack on 2026-11-07 with `KN_PHASE=2
KN_SLICES=p2/30`; no gate run is implied.
