# kn/authz/ — Kelta Next's authorization, black-box

Playwright `request` specs for Kelta Next's authorization. Slice p2/04 founds the suite with
profiles, the `permissions` catalog, the three grant collections and what `/api/me/permissions`
reports. Spec: [`kn-dev/specs/p2/04-profiles-permissions.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/04-profiles-permissions.md).
Slices p2/14 (Cedar record authorization), p2/24 (field-level security) and p2/25 (owner scope)
add their cases here (spec p2 → The gate).

Kelta Next only: no case is `@contract`, so nothing here runs on today's Kelta. The one
`@contract` case of this slice, what a member's object and field grants put in `/api/me`, is
[`../../api/tests/endpoints/apps-me.spec.ts`](../../api/README.md#the-contract-tests) `› /api/me
grants`, and runs on both stacks. Today's Kelta's decisions under real generated policies are the
reference suite [`../../authz/`](../../authz/README.md).

**Status (2026-11-02):** written with the spec; not yet run. Every case is tagged `@p2-04` and
skips until slice p2/04 is built (`forSlice('p2/04')`, `support/slices.ts`, the kn/ suites' one
file; `../gate/README.md` → Later-phase cases): `KN_PHASE` 3 or later, or `KN_PHASE` 2 with
`KN_SLICES` unset (the Phase 2 gate run) or naming `p2/04`. The suite is not in the Phase 1 gate
list.

## Run

```bash
cd kn/authz && npm ci
API_BASE_URL=http://localhost:8080/<slug> API_TOKEN=<tenant admin token> \
OIDC_ISSUER_BASE=http://localhost:8080/auth KN_PHASE=2 KN_SLICES=p2/04 npx playwright test
```

On kn-dev's test stack (`compose.test.yaml`): the admin is the stack admin after
`../platform/identity-first-access.sh`, its token from `../platform/identity-token.sh`. Most cases
make a user on a profile they create: the admin mints its claim link and the user signs in by
direct login, which the test stacks allow. Users are moved to Minimum Access and deactivated at
the end (Kelta Next has no user delete); profiles and collections are deleted.

| Variable | |
|---|---|
| `API_BASE_URL` | required. Tenant A through the edge, up to, not including, `/api` |
| `API_TOKEN` | required. A tenant A user on System Administrator, not a platform admin |
| `OIDC_ISSUER_BASE` | the stack's `KELTA_AUTH_ISSUER_URI`, as this runner reaches it. The cases that sign in a user skip without it |
| `KN_PHASE`, `KN_SLICES` | what the stack has built (above) |
| `SETTLE_MS` | how long a grant change may take to reach every replica (default 5000) |

| File | Spec rows (§6) |
|---|---|
| `tests/profiles.spec.ts` | R1, R2, R6, R7, R8, R13, R18, C5, C15 |
| `tests/permission-catalog.spec.ts` | R17, C1 |
| `tests/system-grants.spec.ts` | R3, R13, C2, C5, C8, C14 |
| `tests/object-grants.spec.ts` | R4, R14, C5, C10 |
| `tests/field-grants.spec.ts` | R5, C9, C10, C11 |
| `tests/me-permissions.spec.ts` | R8–R12, C3, C4, C7, C12 |

## Inventory rows

| File | Rows |
|---|---|
| `tests/profiles.spec.ts`, `tests/system-grants.spec.ts`, `tests/object-grants.spec.ts`, `tests/field-grants.spec.ts` | `core.authz.profiles` |
| `tests/permission-catalog.spec.ts` | `core.authz.permission-catalog` |
| `tests/me-permissions.spec.ts` | `core.authz.profiles`, `core.identity-data.me` |
