# acceptance/authz/ — Kelta Next's authorization, black-box

Playwright `request` specs for Kelta Next's authorization. Slice p2/04 founds the suite with
profiles, the `permissions` catalog, the three grant collections and what `/api/me/permissions`
reports. Spec: [`kn-dev/specs/p2/04-profiles-permissions.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/04-profiles-permissions.md).
Slices p2/14 (Cedar record authorization), p2/24 (field-level security) and p2/25 (owner scope)
add their cases here (spec p2 → The gate).

Kelta Next only. What a member's object and field grants put in `/api/me` is
[`tests/me-permissions.spec.ts`](tests/me-permissions.spec.ts). kn-acceptance's former `@contract`
case of it (`api/tests/endpoints/apps-me.spec.ts › /api/me grants`) and its reference suite
`authz/` (today's Kelta's decisions under real generated policies) were retired with Java
compatibility.

**Status (2026-11-02):** run on a local stack, all passed (spec §9). Every case is tagged `@p2-04` and
skips until slice p2/04 is built (`forSlice('p2/04')`, `support/slices.ts`, every suite's one
file; `../gate/README.md` → Later-phase cases): `KN_PHASE` 3 or later, or `KN_PHASE` 2 with
`KN_SLICES` unset (the Phase 2 gate run) or naming `p2/04`. The suite is not in the Phase 1 gate
list.

## Run

```bash
cd acceptance/authz && npm ci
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

## Slice p2/14 executable specification

`tests/record-authorization.spec.ts` adds the object-action matrix, global/system grants,
read-only, live revoke, profile isolation, include/aggregate, metadata history/revert and
API_ACCESS controls from [the approved slice spec](../../specs/p2/14-cedar-record-authz.md).
These cases are tagged `@p2-14` and follow the same slice gate. They are **not run or claimed
passing** by the p2/04 result above. Typecheck/list validation is not stack acceptance. The
compiler/diagnostic, replica, reconnect and realtime cases remain implementer integration work.

The p2/14 security-review follow-up adds existing-token API_ACCESS revocation and profile
reassignment controls with warm principal caches (14 public cases total). Internal Core/edge
race/outage fixtures must separately prove durable revision ordering, stale-RPC rejection,
current route grants and disconnect-before-revoke resynchronization; the public suite cannot
inject those faults and does not claim to replace them. No live p2/14 run is claimed.
