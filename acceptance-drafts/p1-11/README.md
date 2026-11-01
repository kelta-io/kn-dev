# Acceptance drafts — P1.11 catalog v0 + shell

Spec: [`../../specs/p1/11-catalog-shell.md`](../../specs/p1/11-catalog-shell.md) (draft
2026-11-01). UI routes, markup and test ids are not external contract (agent guide rule 2), so
every draft here is a Kelta Next suite and none is `@contract` (spec §6, Q5). The 35 Phase 1
gate cases are ports of kn-acceptance `ui/` with the same titles and flows; the differences are
listed under "Differences from `ui/`". The suite signs in through kn-identity's form, never
through a direct-login API (spec Q17).

**None of these has run yet.** `tsc --strict` passes on all of them, and `playwright test
--list` finds 94 cases plus 2 setup steps.

## Where each file goes

| File | kn-acceptance destination | Kind | Spec rows (§6) |
|---|---|---|---|
| `support.ts` | `kn/ui/support.ts` | shared environment, fixtures and helpers | — |
| `playwright.config.ts` | the `kn-ui-setup` and `kn-ui` projects of kn-acceptance's config | config | Q17 |
| `kn/ui/auth.setup.ts` | `kn/ui/` | setup project: sign-in, saved state | Q17 |
| `kn/ui/pages.ts` | `kn/ui/pages.ts` | page objects | — |
| `kn/ui/auth/login.spec.ts` | `kn/ui/auth/` | gate 1–2 | R6, R7, C12 |
| `kn/ui/auth/logout.spec.ts` | `kn/ui/auth/` | gate 3 | R12, R15 |
| `kn/ui/auth/unauthorized.spec.ts` | `kn/ui/auth/` | gate 4–6 | R2, R4, C6 |
| `kn/ui/auth/real-sign-in.spec.ts` | `kn/ui/auth/` | gate 7 | R5, R13 |
| `kn/ui/auth/workspaces.spec.ts` | `kn/ui/auth/` | gate 8–9 | R10, R14, R16 |
| `kn/ui/auth/bootstrap.spec.ts` | `kn/ui/auth/` | Kelta Next suite | R8, R13, C4, C5, C17, C21 |
| `kn/ui/auth/refresh.spec.ts` | `kn/ui/auth/` | Kelta Next suite (09b) | R11 |
| `kn/ui/admin/collections-crud.spec.ts` | `kn/ui/admin/` | gate 10–16 | R17, C8, C13 |
| `kn/ui/admin/collection-wizard.spec.ts` | `kn/ui/admin/` | gate 17–22 | R18, C9 |
| `kn/ui/admin/collection-fields.spec.ts` | `kn/ui/admin/` | gate 23–25 | R19 |
| `kn/ui/end-user/record-crud.spec.ts` | `kn/ui/end-user/` | gate 26–30 | R21–R24, C10 |
| `kn/ui/end-user/record-list.spec.ts` | `kn/ui/end-user/` | gate 31–35 | R20 |
| `kn/ui/end-user/home-nav.spec.ts` | `kn/ui/end-user/` | inventory row suite | R28 |
| `kn/ui/shell/routes.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R1–R3, C1, C19 |
| `kn/ui/shell/setup-hub.spec.ts` | `kn/ui/shell/` | inventory row suite | R26, C7 |
| `kn/ui/shell/resource-browser.spec.ts` | `kn/ui/shell/` | inventory row suite | R27 |
| `kn/ui/shell/security.spec.ts` | `kn/ui/shell/` | Kelta Next suite | C2, C3, C16 |
| `kn/ui/shell/errors.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R29, C18 |
| `kn/ui/shell/a11y.spec.ts` | `kn/ui/shell/` | Kelta Next suite | R32 |

Rules covered elsewhere are not repeated here:

- The router's ranking, targets, permission checks and the unknown-component placeholder
  (C1, C6), PKCE, the callback and the ID-token checks (R8, R9), refresh under the lock (R11),
  the loop guard's timing (C5), remembered workspaces (R14, C11), theme mode and CSSOM (R31,
  C14), messages (C15) and the chunk reload (C16): kn-shell unit tests (spec §6).
- Block behavior (sorting, search, pagination, form validation and pointers, inline edit,
  conflict prompt, the second confirmation, empty values, dialog roles) and axe and visual
  checks of every story: kn-sdk-web component tests.
- The seed's validity (C1) and the renderer keys (X6): kn-core unit tests.
- The `shell` profile's values as data and the `kn-shell` upstream: spec 10's kn-edge tests
  (X1).

## Differences from `ui/`

| Gate case | `ui/` (today's Kelta) | `kn/ui/` (Kelta Next) | Why |
|---|---|---|---|
| all | signs in once through kelta-auth's direct-login API; a fixture re-injects tokens on every navigation | signs in once through kn-identity's form (`auth.setup.ts`) and reuses the browser state | spec Q17 |
| all | slug from `E2E_TENANT_SLUG`, default `default`; credentials default to a fixed e2e account | slug and credentials required from the environment, no defaults | agent guide rule 0 |
| 2 | any visible button | exactly one `type="button"` sign-in button | spec C12 |
| 3 | runs only with `E2E_REAL_SIGN_IN=true` | always runs (from 09b) | spec Q17, X5 |
| 7 | runs only with `E2E_REAL_SIGN_IN=true` | always runs | spec Q17 |
| 9 | slug `e2e-other` | slug `acc-p111-other` | test fixture naming |
| 12 | name filter matches name or display name, in the browser | name filter on the server, API name only; exactly one row | spec C8 |
| 13 | one active collection, any rows | an active and an inactive collection; only the active one listed | stronger |
| 14 | compares first rows only | also checks `aria-sort` | spec R20, R32 |
| 16 | waits for cross-pod propagation, reloads, filters again | the list refetches itself; no reload | spec C8 |
| 18 | four steps (step 3 Authorization) | three steps (step 3 Review); current step from `aria-current="step"`, not a CSS class | spec C9 |
| 21 | opens the field editor only | adds a field through the dialog and checks the row | spec field dialog |
| 22 | three Next clicks, no fields | two Next clicks, one field; checks the single `_define` call and the detail page | spec C9, C20 of spec 07 |
| 23, 24 | field name in cell 1 (after a drag handle); types `string`, `number`, `boolean` | field name in cell 0; types `STRING`, `DOUBLE`, `BOOLEAN`; type display names checked | spec 03 type names |
| 26 | any URL under `/app/o/<c>` | the new record's detail page | spec Record form |
| 28 | any URL under `/app/o/<c>` | the record's detail page, with the new value | spec Record form |
| 29 | seeds a page layout first | no layout; checks one-field `PATCH` with `If-Match` | spec C10, R23 |
| 33–35 | pass when search, the sortable header or pagination is missing | each control required and its effect checked | spec R20 |

The inventory rows' suites change the same way: setup-hub test ids use route names
(`setup-item-core.collections`, spec C7), the navigation case uses the configured slug (the
reference hardcodes `/default`), and "shows favorites section" and the menu-group case are not
ported (Phase 2, spec §4).

## When each one runs

- Every file calls `requireSlices(...)`: it skips unless the boot path (03, 04, 06, 08, 09a, 10,
  11) and its own extra slices are built (`KN_SLICES`). Extra slices:
  - 07: every admin, end-user, routes, resource-browser, errors and a11y case;
  - 09b: `logout.spec.ts` and `refresh.spec.ts`.
- `refresh.spec.ts` also needs `UI_ACCESS_TOKEN_TTL_S` ≤ 300: a stack whose SPA access tokens are
  short-lived. It skips otherwise.
- `unauthorized.spec.ts › a page the user may not open shows access denied in place` needs the
  member user; it skips without `UI_MEMBER_USERNAME`.
- `setup-hub.spec.ts › filter tab narrows the visible groups` skips while the tenant has one
  setup group (Phase 1 seeds only `core`).
- At the gate (slice 12), all of them run once per topology (split and all-in-one).

## Fixtures

- **Workspace.** `UI_TENANT_SLUG` names an existing workspace; `UI_BASE_URL` is the Kelta origin
  (the edge) without the slug.
- **Admin.** `UI_USERNAME` / `UI_PASSWORD`: a System Administrator of the workspace with a
  password and no second factor.
- **Member.** `UI_MEMBER_USERNAME` / `UI_MEMBER_PASSWORD` (optional): a user of the same
  workspace whose profile lacks `VIEW_SETUP`, `CUSTOMIZE_APPLICATION` and `MANAGE_USERS`.
- **Data.** Collections are made through `POST /api/collections/_define` with names
  `acc_p111_<prefix>_<hex>` and force-deleted after each test (`DataFactory.cleanUp`).
  Collections the wizard creates are tracked by name. Records live in those collections.
- **Browser storage.** Two tests plant the shell's session format: the workspaces case (a
  remembered workspace, as the reference does) and the bootstrap cases (a stale or foreign
  session). Spec Sign-in allows exactly these.

## Landing in kn-acceptance

- Move `kn/ui/` as is; `support.ts` becomes `kn/ui/support.ts` (fix the relative imports).
- Merge `playwright.config.ts`'s two projects into kn-acceptance's config, and add
  `@axe-core/playwright` as a dev dependency.
- Add `.auth/` to `.gitignore`: it holds the signed-in browser state, which includes tokens.
- `kn/ui/README.md`: this file's environment, Running and Differences sections.

## Running

On a Kelta Next stack (localhost is a secure context, so PKCE works without flags):

```bash
export UI_BASE_URL=http://localhost:8080
export UI_TENANT_SLUG=<workspace slug>
export UI_USERNAME=<admin username> UI_PASSWORD=<admin password>
export UI_MEMBER_USERNAME=<member username> UI_MEMBER_PASSWORD=<member password>   # optional
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10,11       # what the stack has built; unset at the gate
npx playwright test -c playwright.config.ts
```

From a container on the compose network, where the origin is not localhost:

```bash
export UI_BASE_URL=http://<edge host>:8080 UI_SECURE_ORIGINS=1
```

`UI_SECURE_ORIGINS=1` switches to full Chromium with
`--unsafely-treat-insecure-origin-as-secure` (the headless shell ignores the flag). kn-identity
must also accept the origin: spec 09a's seeded SPA redirect origins, and `KELTA_AUTH_ISSUER_URI`
for kn, kn-identity and kn-shell on that origin (spec X4).

## First-run notes

- **One run, one access-token lifetime.** Every context starts from the same saved session, and
  spec 09b rotates refresh tokens. Two contexts spending the same refresh token would trip reuse
  detection and end the session for all. `globalTimeout` (50 min) keeps a run inside the 1 h
  access token, so no shared context refreshes. Every case that may refresh signs in on its own
  (bootstrap, logout, refresh).
- **Answer shapes not yet pinned here.** `record-list.spec.ts` reads the page size from
  `GET /api/me/settings` (`data.attributes['query.page-size.default']`) and
  `setup-hub.spec.ts` reads `data.attributes.systemPermissions` from `GET /api/me/permissions`;
  `collection-fields.spec.ts` reads type display names from `GET /api/field-types`. Adjust each
  to spec 04 and spec 06 as built.
- **The field dialog** is driven by its labels ("Name", "Display name", "Type", "Add field",
  "Save"), and its Type control is a native `<select>` (spec Collection wizard). If the
  implementer changes either, change `fillFieldDialog` in `pages.ts`.
- **Sort** clicks the button inside the column header and reads `aria-sort` from the header
  (`th`). The collections list's `header-<column>` test id is on the `th`.
- **`bootstrap.spec.ts`** counts navigations to discovery's `authorization_endpoint`. With the
  issuer on the Kelta origin (the dev stack), the 401 case re-signs in silently through
  kn-identity's own session; that is the trip the loop guard allows. The stale-session case
  relies on the guard being cleared when the shell reaches Ready (spec Boot, Loop guard).
- **`a11y.spec.ts`** runs axe with the WCAG 2.0, 2.1 and 2.2 A/AA tags and fails only on
  `serious` and `critical`. Moderate findings show in the report.
