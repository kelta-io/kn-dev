# Acceptance drafts — P1.11 catalog v0 + shell

Spec: [`../../specs/p1/11-catalog-shell.md`](../../specs/p1/11-catalog-shell.md) (reviewed
2026-11-01). UI routes, markup and test ids are not external contract (agent guide rule 2), so
every draft here is a Kelta Next suite and none is `@contract` (spec §6, Q5). The 35 Phase 1
gate cases are ports of kn-acceptance `ui/` with the same titles and flows; the differences are
listed under "Differences from `ui/`". The suite signs in through kn-identity's form, never
through a direct-login API (spec Q17).

**None of these has run yet.** `tsc --strict` passes on all of them, and `playwright test
--list` finds 108 cases plus 2 setup steps.

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | `kn/ui/support.ts` | shared environment, fixtures and helpers | — |
| `playwright.config.ts` | the `kn-ui-setup` and `kn-ui` projects of kn-acceptance's config | config | Q17 |
| `kn/ui/auth.setup.ts` | `kn/ui/` | setup project: sign-in, saved state | Q17 |
| `kn/ui/pages.ts` | `kn/ui/pages.ts` | page objects | — |
| `kn/ui/auth/login.spec.ts` | `kn/ui/auth/` | gate 1–2 | R6, R7, C12 |
| `kn/ui/auth/logout.spec.ts` | `kn/ui/auth/` | gate 3 | R12, R15 |
| `kn/ui/auth/unauthorized.spec.ts` | `kn/ui/auth/` | gate 4–6 | R2, R4, C6, C24 |
| `kn/ui/auth/real-sign-in.spec.ts` | `kn/ui/auth/` | gate 7 | R5, R13 |
| `kn/ui/auth/workspaces.spec.ts` | `kn/ui/auth/` | gate 8–9 | R10, R14, R16 |
| `kn/ui/auth/bootstrap.spec.ts` | `kn/ui/auth/` | Kelta Next suite | R4, R8, R13, R29, C4, C5, C17, C21 |
| `kn/ui/auth/refresh.spec.ts` | `kn/ui/auth/` | Kelta Next suite (09b) | R10, R11, C23 |
| `kn/ui/admin/collections-crud.spec.ts` | `kn/ui/admin/` | gate 10–16 | R17, C8, C13 |
| `kn/ui/admin/collection-wizard.spec.ts` | `kn/ui/admin/` | gate 17–22 | R18, C9 |
| `kn/ui/admin/collection-fields.spec.ts` | `kn/ui/admin/` | gate 23–25 | R19 |
| `kn/ui/end-user/record-crud.spec.ts` | `kn/ui/end-user/` | gate 26–30 | R21–R24, C10 |
| `kn/ui/end-user/record-list.spec.ts` | `kn/ui/end-user/` | gate 31–35 | R20 |
| `kn/ui/end-user/home-nav.spec.ts` | `kn/ui/end-user/` | inventory row suite | R28 |
| `kn/ui/shell/routes.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R1–R3, C1, C19 |
| `kn/ui/shell/users.spec.ts` | `kn/ui/shell/` | inventory row suite (`core.identity-data.users`) | C19 |
| `kn/ui/shell/setup-hub.spec.ts` | `kn/ui/shell/` | inventory row suite | R26, C7 |
| `kn/ui/shell/resource-browser.spec.ts` | `kn/ui/shell/` | inventory row suite | R27 |
| `kn/ui/shell/security.spec.ts` | `kn/ui/shell/` | Kelta Next suite | C2, C3, C16, C25 |
| `kn/ui/shell/errors.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R29, C18 |
| `kn/ui/shell/a11y.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R32 |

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

## Differences from `ui/`

| Gate case | `ui/` (today's Kelta) | `kn/ui/` (Kelta Next) | Why |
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
| 22 | three Next clicks, no fields | two Next clicks, one field; checks the single `_define` call and the detail page | spec C9, C20 of spec 07 |
| 23, 24 | field name in cell 1 (after a drag handle); types `string`, `number`, `boolean` | field name in cell 0; types `STRING`, `DOUBLE`, `BOOLEAN`; each row shows its type's `displayName` (`field-types` by `key`) | spec 03 type names |
| 26 | any URL under `/app/o/<c>` | the new record's detail page | spec Record form |
| 28 | any URL under `/app/o/<c>` | the record's detail page, with the new value | spec Record form |
| 29 | seeds a page layout first | no layout; checks one-field `PATCH` with `If-Match` | spec C10, R23 |
| 33–35 | pass when search, the sortable header or pagination is missing | each control required and its effect checked; the page size is the `/api/me/settings` item `query.page-size.default` | spec R20 |

The inventory rows' suites change the same way: setup-hub test ids use route names
(`setup-item-core.collections`, spec C7), the navigation case uses the configured slug (the
reference hardcodes `/default`), and "shows favorites section" and the menu-group case are not
ported (Phase 2, spec §4). The users suite is new: today's `/users` creates users with a
profile and invites portal users; Phase 1 creates a user and gives them a one-time sign-in link
(spec Users).

## When each one runs

- Every file calls `requireSlices(...)`: it skips unless the boot path (03, 04, 06, 08, 09a, 10,
  11) and its own extra slices are built (`KN_SLICES`). Extra slices:
  - 07: every admin, end-user, routes, users, resource-browser, errors and a11y case, the CSP
    case of `security.spec.ts` and the recent-records case of `logout.spec.ts`;
  - 09b: `logout.spec.ts`, `refresh.spec.ts` and the "refresh at boot" cases of
    `bootstrap.spec.ts`.
- (review 2026-11-01, finding 14) `refresh.spec.ts` runs on any stack: it moves its own
  session's `expiresAt` close instead of needing short-lived access tokens.
- `unauthorized.spec.ts › a page the user may not open shows access denied in place` needs the
  member user; it skips without `UI_MEMBER_USERNAME`.
- `bootstrap.spec.ts › a user without API_ACCESS sees access denied, not sign-in` needs the
  no-API user; it skips without `UI_NO_API_USERNAME`.
- `security.spec.ts › sign-in works with the issuer on its own origin` skips unless the issuer
  base's origin differs from `UI_BASE_URL`'s (the gate's split topology).
- `setup-hub.spec.ts › filter tab narrows the visible groups` skips while the tenant has one
  setup group (Phase 1 seeds only `core`).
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
- **Data.** Collections are made through `POST /api/collections/_define` with names
  `acc_p111_<prefix>_<hex>` and force-deleted after each test (`DataFactory.cleanUp`). An
  inactive collection is ready when it reads back inactive: it has no record route. Collections
  the wizard creates are tracked by name. Records live in those collections. Users the users
  suite creates (`acc-p111-user-<hex>@example.invalid`) are set `INACTIVE` after the test:
  users are never deleted (spec 06 C12).
- **Browser storage.** Tests write the shell's session format in exactly three places (spec
  Sign-in): the workspaces case (a remembered workspace, as the reference does), the bootstrap
  cases (a stale, expired or foreign session) and the refresh case (its own `expiresAt`).

## Landing in kn-acceptance

- Move `kn/ui/` as is; `support.ts` becomes `kn/ui/support.ts` (fix the relative imports).
- Merge `playwright.config.ts`'s two projects into kn-acceptance's config, and add
  `@axe-core/playwright` as a dev dependency.
- Add `.auth/` to `.gitignore`: it holds the signed-in browser state, which includes tokens and
  the refresh cookie.
- `kn/ui/README.md`: this file's environment, Running and Differences sections.

## Running

On a Kelta Next stack (localhost is a secure context, so PKCE works without flags):

```bash
export UI_BASE_URL=http://localhost:8080
export UI_TENANT_SLUG=<workspace slug>
export UI_USERNAME=<admin username> UI_PASSWORD=<admin password>
export UI_MEMBER_USERNAME=<member username> UI_MEMBER_PASSWORD=<member password>   # optional
export UI_NO_API_USERNAME=<no-API username> UI_NO_API_PASSWORD=<no-API password>   # optional
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10,11       # what the stack has built; unset at the gate
npx playwright test -c playwright.config.ts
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

## First-run notes

- **One run, one access-token lifetime.** Every context starts from the same saved session,
  refresh cookie included, and spec 09b rotates refresh tokens. Two contexts spending the same
  refresh token would trip reuse detection and end the session for all. `globalTimeout`
  (50 min) keeps a run inside the 1 h access token, so no shared context refreshes. Every case
  that may refresh signs in on its own (bootstrap, logout, refresh, the split-topology case).
- **The field dialog** is driven by its labels ("Name", "Display name", "Type", "Add field",
  "Save"), and its Type control is a native `<select>` whose option values are the
  `field-types` keys (spec Collection wizard). If the implementer changes either, change
  `fillFieldDialog` in `pages.ts`.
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
