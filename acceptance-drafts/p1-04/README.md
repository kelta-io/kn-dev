# Acceptance drafts — P1.04 settings service

Spec: [`../../specs/p1/04-settings.md`](../../specs/p1/04-settings.md) (reviewed 2026-11-01).
Destination: a **Kelta Next suite** in kn-acceptance `kn/platform/`. These run on Kelta Next
only: settings, governor limits and the tenants admin API are outside the external contract, so
no case is `@contract` and none runs on today's Kelta (spec Q15, §6). The anonymous tenant view
(R3) is not contract either. **None has run yet.** On Kelta Next the HTTP cases also need the
slices that sign callers in and route them (06 tenants and the platform-admin grant, 08 JSON:API
and errors, 09a tokens, 10 the edge), so most first run at the Phase 1 gate.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support.ts` | shared environment, preconditions and helpers | — |
| `settings-api.spec.ts` | Playwright `request` spec | R1–R4, R6, R7, R9, R10, R12, R13, C2–C6, C8, C13, C14, C18–C20 |
| `tenant-settings.spec.ts` | Playwright `request` spec | R2, R3, R4, C7 |
| `tier-precedence.spec.ts` | Playwright `request` spec, from Phase 2 | R2, R5, R6, R7, R9, R11 |
| `settings-propagation.sh` | bash + curl + jq | R8, R9, C10, C16 |

Cases, by name (the Playwright title, or what a `PASS`/`FAIL`/`SKIP` line starts with). "Waits"
says when a case skips:

| File › case | Rows | Waits |
|---|---|---|
| `settings-api.spec.ts › a tenant value round-trips with its JSON type` | R1 | |
| `› member cannot write a tenant value` | R2, C5 | |
| `› permission is checked before the body` | R2 | |
| `› anonymous settings read is 401` | R3 | |
| `› a value in one tenant is invisible in another` | R4 | `TENANT_B_*` |
| `› unknown tier code is 400` | R6 | platform admin (slice 06) |
| `› precedence chain user to default` | R7, C2 | platform admin (slice 06), `ALLOW_MUTATION`; the user and profile steps wait for those values (Q29) |
| `› PUT answers with the effective value` | R9 | |
| `› seeded defaults` | R10 | platform-exposure keys: platform admin (slice 06) |
| `› map settings are client settings` | R12, C18 | Phase 2 |
| `› portal user cannot read admin settings` | R13 | `PORTAL_TOKEN` |
| `› unknown key is 404` | C3 | |
| `› schema violation is 400 with pointer and constraint` | C3 | |
| `› scope not allowed is 400 SCOPE_NOT_ALLOWED` | C4 | |
| `› tenant admin cannot write a protected value` | C5 | |
| `› tenant admin cannot write the platform value` | C5 | |
| `› member edits own user value` | C5 | profile and user values (Q29) |
| `› me lists client settings only` | C6 | |
| `› me hides admin keys as 404` | C6 | |
| `› admin read shows source and chain` | C6 | |
| `› no definition is secret or restart-required` | C8 | platform-exposure definitions: platform admin (slice 06) |
| `› delete inherits and is idempotent` | C13 | |
| `› null is refused when the schema forbids it` | C13 | |
| `› concurrent writes to different rows both stick` | C14 | |
| `› oversized value is 400 maxBytes` | C19 | |
| `› no setting-definitions route` | C20 | |
| `› admin read carries the definition` | C20 | |
| `› generic CRUD refuses platform and tier scopes` | C20 | |
| `tenant-settings.spec.ts › member cannot write tenant settings` | R2 | |
| `› anonymous tenant view has only name and slug` | R3 | |
| `› another tenant's row is 404` | R4 | the real-id part: `TENANT_B_*` |
| `› tenants have no settings attribute` | C7 | |
| `tier-precedence.spec.ts › governor limits report one of the four tiers` | R5 | Phase 2 |
| `› member gets 403 before body validation` | R2, R6 | Phase 2 |
| `› missing tier is 400 MISSING_TIER` | R6 | Phase 2, platform admin |
| `› unknown tier is 400 INVALID_TIER` | R6 | Phase 2, platform admin |
| `› tier write is trimmed, case-insensitive and answers with the new state` | R6, R9 | Phase 2, platform admin |
| `› a tenant override wins over the tier default key by key` | R7, R9 | Phase 2, platform admin, `ALLOW_MUTATION` |
| `› aiEnabled follows the tier unless overridden` | R11 | Phase 2 |
| `settings-propagation.sh › writes are visible on the writing replica at once` | R9 | |
| `› every replica sees the write within the budget` | R8, C10, C16 | two replicas |
| `› every replica sees the delete within the budget` | C10 | two replicas |

Every other row of §6 is a kn-core or kn-sdk-rust unit, integration, compile-fail or bench test
(precedence internals, the cache rule, the stale-fill guard, the reconnect flush, the latency
budget of a warm lookup, the definition checks) and is not repeated here. The `setting-values`
rows of `metadata-contract/` (contract items 1, 2, 5 and 6) belong to that suite, not to this
folder.

## Callers

| Variable | Who | Why |
|---|---|---|
| `ADMIN_TOKEN` | a tenant A user with the System Administrator profile | `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS`. It must not hold the platform-admin grant: the settings suite checks that first and stops if it does |
| `MEMBER_TOKEN` | a tenant A user with the Standard User profile | the "caller without the permission" of R2 |
| `PLATFORM_TOKEN` (+ `PLATFORM_BASE_URL`, default `API_BASE_URL`) | a principal with the platform-admin grant | platform and tier values, platform-exposure settings, governor-limits writes. Slice 06 decides what confers the grant (spec Q23); until then nobody holds it (Q16) and these cases skip |
| `PORTAL_TOKEN` | a tenant A portal user | R13 |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | the cross-tenant cases of R4 |
| `MEMBER_USER_ID`, `MEMBER_PROFILE_ID` | the member's ids | with `KN_PROFILE_USER_VALUES=1` only |

A missing optional caller makes its cases skip with the reason. No tenant is special: tenant A,
tenant B and the platform admin's tenant are ordinary tenants (spec Terms, "operator tenant").

## Running

Run from a container on the kn-acceptance compose network of a Kelta Next stack started from
kn-dev's pinned `distribution.yaml`, so service names resolve. Run each once per topology: split
(`kn-core` replicas behind `kn-edge`) and all-in-one (`kn`).

```bash
export API_BASE_URL=http://kn-edge:8080/<tenant A slug>   # all-in-one: http://kn:8080/<slug>
export ADMIN_TOKEN=<tenant A admin token> MEMBER_TOKEN=<tenant A standard user token>
export PLATFORM_TOKEN=<platform admin token>                                   # from slice 06
export TENANT_B_BASE_URL=http://kn-edge:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>
export PORTAL_TOKEN=<tenant A portal user token>
npx playwright test settings-api.spec.ts tenant-settings.spec.ts
ALLOW_MUTATION=1 npx playwright test settings-api.spec.ts                  # throwaway stack only
KN_PHASE=2 npx playwright test tier-precedence.spec.ts settings-api.spec.ts  # from Phase 2
KN_PROFILE_USER_VALUES=1 MEMBER_USER_ID=<id> MEMBER_PROFILE_ID=<id> \
  npx playwright test settings-api.spec.ts                                  # once Q29's values land
```

`ALLOW_MUTATION=1` writes platform and tier values of `query.page-size.default`, which every
tenant on the stack sees, and governor-limits overrides of the platform admin's tenant. Each case
puts back what was there, but other suites running at the same time can see the change.

A read that follows a write may reach another core replica through the edge. Such reads retry
for up to `SETTLE_MS` (default 2000): every replica sees a write within 1 s (spec C16), and
`settings-propagation.sh` measures that budget on its own.

`settings-propagation.sh` talks to each core replica directly:

```bash
POD_URLS=http://<kn-core replica 1>:8080/<tenant A slug>,http://<kn-core replica 2>:8080/<tenant A slug> \
ADMIN_TOKEN=<tenant A admin token> ./settings-propagation.sh
```

How a replica is addressed directly, with the tenant prefix and the caller's identity, is the
slice 10 edge contract: adjust `POD_URLS`, or put the headers a replica wants in a file and pass
`POD_HEADERS_FILE` instead of `ADMIN_TOKEN`. In the all-in-one topology run two `kn` replicas.
The script reads no NATS subject: `kn.config.<resource>.changed[.<tenantId>]` is internal (spec 05
C27); the rule is that a write reaches every replica, and the script checks that through each
replica's API.

## Output

Each Playwright case passes, fails or skips with its reason; a case that ran with a part left
out (no platform admin, no tenant B) carries a `partial` annotation. The script prints one
`PASS`, `FAIL` or `SKIP` line per case, then the detail, and exits non-zero only when a case
failed; a run that stops before its verdict prints one `FAIL` line saying so.

## What the drafts do not do

- They write only tenant A's values of `query.page-size.default`, `users.locale.default` and
  `users.timezone.default`, and remove them after each case. Platform and tier values are
  written only with `ALLOW_MUTATION=1` and put back.
- They never read the database or NATS. Tenant isolation of `setting_value` and the platform
  tables (C22) is kn-core's integration tests and p1-02's probes; the outbox row and the
  `ConfigChanged` event of a write (C9) are kn-core's integration tests.
- They do not test propagation to kn-edge or kn-identity (C10, C21): no Phase 1 setting has an
  edge or identity effect a client can see. `kn_settings::client::*` covers them.

## Open points in spec 04

- **Validation error code on generic CRUD.** Spec 04's error table answers a schema or scope
  failure with code `VALIDATION_FAILED` and `meta.constraint` (C3, C20). Spec 03 R10, which is
  contract for record writes, says a field error's `code` is the constraint itself. The generic
  `setting-values` path (C20's `generic CRUD refuses platform and tier scopes`) goes through
  spec 03's validator. The drafts follow spec 04; the two specs should agree.
- **Who is a platform admin.** Every platform and tier write, every platform-exposure read and
  the Phase 2 governor-limits writes wait on slice 06's grant (Q23). Until then they skip, so
  R6's `unknown tier code is 400` and the whole of R7's chain cannot run in Phase 1 before slice
  06. Through which tenant base URL a platform admin calls `/api/admin/settings` is also slice
  06's.
- **Tier code case.** Write check 5 says codes "are stored upper case". It does not say whether
  `/tiers/professional` resolves (as R6's governor-limits write is case-insensitive) or answers
  `400`. Not tested.
- **The definition document and C8.** §1's read document has no `secret` or `restartRequired`
  field, so the black-box case can only check that neither is ever `true`. The load check is
  kn-core's unit test.
- **Governor limits in Phase 2.** The R5–R7, R9 and R11 cases assume today's endpoint shapes and
  Q8's `quota.<key>` tenant values; the governor-limits spec decides both. R11 runs from Phase 2,
  but `ai.enabled` is kn-ai's (Phase 5): before then the case expects the tier default.
- **Rows with no black-box test.** Platform-value propagation across replicas (a platform event
  that reloads the registry), the `tenants.edition` check against the `tier` registry and the
  `tenancy.default-tier` and `users.*.default` defaults this slice wires (spec 03 C32) have only
  unit and integration tests in §6.
- **Counts.** §6 says 35 black-box cases run from Phase 1. Two of them wait longer:
  `map settings are client settings` (Phase 2) and `member edits own user value` (Q29).
- **R1's JSON types.** Phase 1 seeds no tenant-scope setting with a boolean, array or object
  schema, so the round trip covers numbers and strings only.
