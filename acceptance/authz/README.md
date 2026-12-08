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

On kn-dev's test stack (`compose/overlays/test.yaml`): the admin is the stack admin after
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
| `tests/record-authorization.spec.ts` | `core.authz.record-authz` |
| `tests/record-authorization.spec.ts` › P2.14 record authorization › grant and revoke affect the existing token and do not widen another profile | `core.authz.policy-sync` |
| `tests/record-authorization.spec.ts` › P2.14 record authorization › revoked API_ACCESS closes an existing token with its principal cache warm | `core.authz.policy-sync` |
| `tests/record-authorization.spec.ts` › P2.14 record authorization › profile reassignment replaces an existing token binding without retaining the old grants | `core.authz.policy-sync` |
| `tests/runtime-faults.spec.ts` | `core.authz.record-authz`, `core.events.record-change-events` |
| `tests/field-security.spec.ts` | `core.authz.field-level-security`, `core.authz.system-maintained-fields` |
| `tests/search-access.spec.ts` | `core.search.full-text`, `core.search.search-settings` |
| `tests/field-protection.spec.ts` | `core.authz.field-encryption` |
| `tests/owner-scope.spec.ts` | `core.authz.owner-scope` |
| `tests/caller-context.spec.ts` | `core.authz.caller-context` |
| `tests/guest-access.spec.ts` | `core.authz.guest-access` |
| `tests/record-history.spec.ts` | `core.audit.record-versions` |

P2.24's field-security cases hold fixtures A1–A26 of `specs/p2/24-field-security-contract.md`
§10: projection, atomic refusal, query refusal, write-only responses, relationships,
system-maintained values, formula closure, definitions, realtime, `ETag` and history. They passed
on a local stack on 2026-11-06 (`KN_SLICES=p2/24`). The fixtures that need real SQL or races
(N1–N20) are native kn-core tests. Run the suite with the config's one worker: a second worker's
grant edit closes the tenant's snapshot, and a concurrent claim link answers `503`.

P2.25's owner-scope and caller cases are built, and so are P2.30's history cases; the guest cases of
both stay draft contracts until spec p2/18's ledger lets `core.api` become a `guest` route (specs
`25-owner-scope-caller-guest.md`, `30-record-history.md`). Portal callers are admin-minted PATs
(design call 8); `support/owner.ts` holds their helpers. The guest cases run serially: guest
admission is per tenant, and they turn it on and off.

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

## P2/14 runtime fault fixture (implemented; no live pass claimed)

The 14 public cases remain separate from `tests/runtime-faults.spec.ts`. The runtime case
requires two explicitly paired Edge/Core paths and active realtime sockets on each. Run it
through `runtime-faults.sh -- npx playwright test --config=playwright.runtime.config.ts`.
The gate environment id `kn-authz-runtime` automatically wraps its command, so use
`acceptance/gate/env.sh kn-authz-runtime -- npx playwright test --config=playwright.runtime.config.ts`.
`kn-authz` supplies only ordinary suite credentials.
The ordinary config excludes this destructive fixture; its explicit runtime config selects only
this case with zero retries. The wrapper's `--list` discovery creates no containers or other runtime state.

On split, `compose/overlays/split.authz-faults.yaml` starts two project-scoped auxiliary Edge services
from the candidate digest, each bound to one existing Core container. On all-in-one it uses
the two existing kn listeners, each with its own Edge/Core. The fixture verifies running
image IDs against candidate digest pins and OCI source/revision labels, and attaches only
public nodes and paired paths as `verified-runtime-graph`. It retains no inspect environments,
credential values or signing-key mount paths. Auxiliaries are removed on every exit; a
cleanup failure makes the wrapper fail. NATS is restarted even if the test fails while offline.

With NATS/config healthy, a trusted psql transaction locks only `outbox_partition` rows so
ordinary relays cannot claim a partition. The API must still return 201 for a real record
create and its matching production outbox row must exist while that lock remains held.
The test then stops NATS, requires both paths to refuse reads before any revocation, and
uses trusted fixture SQL to delete the object grant and advance its tenant revision in one
transaction. It deliberately emits no config notification, testing full authoritative gap
resynchronization; SQL never inserts a replacement record event. After recovery the queued
production event must appear once in KELTA_RECORDS, the revoked user must remain forbidden,
and old active sockets must receive none of that event. A later authorized realtime event
on both Core consumers precedes the negative observation window.

Required operator inputs beyond the public suite: `AUTHZ_TOPOLOGY`, `COMPOSE`, `AUTHZ_TENANT`,
`KN_CORE_IMAGE`/`KN_IMAGE` and `KN_EDGE_IMAGE` candidate digest pins, `NATS_URL`, normal psql
`PGHOST`/`PGPORT`/`PGDATABASE`/`PGUSER`/`PGPASSWORD`, and `ALLOW_MUTATION=1`. These are generated
by the gate fixture environment; use a disposable project only. Typecheck, test discovery,
wrapper checks and compose validation are not live fault or acceptance evidence.

Local tooling verification: Linux gate environment/wrapper checks passed 22/22 with no skips;
TypeScript typecheck, runtime-only discovery and compose interpolation passed. This is not
a live fault result.

The split fault observers extend the Phase1 Compose file. They explicitly retain Phase2
Notify bootstrap from the baseline Edge while selecting only their own Core replica. The
complete environment-map regression prevents an auxiliary-only startup failure; digest/source
checks, actual fault execution and first cleanup still determine integration success.
