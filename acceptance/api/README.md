# acceptance/api/ — Kelta Next tenants, users, `/api/me`, collections and fields, records, black-box

Playwright `request` specs for slices p1/06, p1/07 and p1/08. Kelta Next only. Kelta Next has no
compatibility with today's Kelta (kn-dev spec `specs/ops/acceptance-in-kn-dev.md`): kn-acceptance's
former `@contract` cases of `/api/me`, record CRUD, the list query, validation, `include`, the
extended field types and tenant isolation are ported here as plain Kelta Next cases (§4 there;
[Cases ported from the retired `@contract` suites](#cases-ported-from-the-retired-contract-suites)
below). The sections from here to "First-run notes" are
slice p1/06's; slice p1/07's are under [Collections and fields (slice p1/07)](#collections-and-fields-slice-p107)
and slice p1/08's under [Records (slice p1/08)](#records-slice-p108).

Slice p1/06: the `tenants` collection and the platform tenant API, the write rules of `users`,
platform-admin grants, what only Kelta Next answers on `/api/me`, and caller identity through the
edge. Spec:
[`kn-dev/specs/p1/06-tenants-users-me.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/06-tenants-users-me.md).

`/api/me`'s former `@contract` cases (R22, R23, R25, R26's 401, R28) are
`tests/me.spec.ts › /api/me identity and permissions`. The database side of provisioning is
[`../platform/provisioning.sh`](../platform/README.md#tenancy-slice-p106).

**Phase 1 gate (2026-11-02): passed.** Every gate case of this folder passed twice in a row on
both topologies (kn-dev `gate.yml` run 41391314036, kn-acceptance `80171bb`);
[`../gate/p1.yaml`](../gate/p1.yaml) lists the excluded cases with their reasons. The dated
**Status** notes below record the runs before the gate.

**Status (2026-11-01): none of these has run.** Every case needs slices 06 (the routes), 08 (JSON:API
on generic CRUD: `users`, `profiles`, `tenants`), 09a (the callers' tokens, the claim link) and 10
(the edge in front of core). Each file skips every case with "runs when 06 / 08 / 09a / 10 land"
until `KN_SLICES` lists them, so in practice every acceptance/api case skips today. Meanwhile kn-core's
tests check the same rules in-process.

**Run (2026-11-01, slice 10):** the whole `acceptance/api` suite (slices 06, 07 and 08) on kn-dev's test
stack behind the real edge (kelta-io/kn-dev#81: kn-core `v0.19.0`, kn-edge `v0.1.3`), real tokens
from `../platform/identity-token.sh`, `READY_TIMEOUT_MS=5000`: 118 passed, 40 failed of 158. The
failures are stack findings:

- 19 P1.07 cases (`collections`, `fields`, `collection-schema`, `collection-wizard`): the record
  route of a collection with no user fields answers kn-core's `500`, so the wait for it times out.
- 19 `router-golden` cases: the answers carry `createdBy` and `updatedBy` relationships the
  goldens do not list.
- `tenants.spec.ts › tenants is read-only through the generic API`: `POST /api/tenants` answers
  `405 METHOD_NOT_ALLOWED`, not `403`.
- `tenants.spec.ts › create refuses a reserved slug`: `platform` is created (`api`, `auth` and
  `internal` are refused).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/tenancy.ts` | shared environment, slice gating (`TENANCY_SLICES`), callers, HTTP and fixture helpers | — |
| `tests/tenants.spec.ts` | Playwright `request` spec | R1–R6, R9, R10, C2–C6, C9–C11 |
| `tests/users.spec.ts` | Playwright `request` spec | R12–R18, R21, C12–C16, C19, C23 |
| `tests/me.spec.ts` | Playwright `request` spec | R26's 403, R27, C17 |
| `tests/system-collections.spec.ts` | Playwright `request` spec | X1, C10, C17, C25 |
| `tests/caller-identity.spec.ts` | Playwright `request` spec, with forged headers | C22, internal API |
| `tests/pats.spec.ts` | Playwright `request` spec, from Phase 2 (kn-dev spec p2/01; see Personal access tokens below) | p2/01 R1–R8, R11–R13, C1–C4, C10, C12 |
| `tests/jsonapi-conformance.spec.ts`, `support/jsonapi.ts`, `conformance/operations.json` | Playwright `request` spec over every OpenAPI operation, its checker and the vendored operations list (kn-dev spec p2/40; see JSON:API conformance below) | p2/40 R1–R15, C2–C4, C7, C8 |
| `tests/components.spec.ts` | Playwright `request` spec, from Phase 2 (kn-dev spec p2/09: the `components` catalog, read-only; every case `forSlice('p2/09')`; "the setup bundle exposes only catalogued keys" also needs p2/09a). No inventory row: slice p2/09 has none | p2/09 R1–R5, C1–C5 |
| `tests/quota-enforcement.spec.ts` | Playwright `request` spec, slice p2/06 (`@p2-06`); every case needs `PLATFORM_TOKEN` and `ALLOW_MUTATION=1` (the platform admin sets tenant A's limit to its usage, then puts it back) | p2/06 R6–R8, R15, C2–C4, C6, C10 |
| `tests/audit-events.spec.ts` | Playwright `request` spec, from Phase 2 (kn-dev spec p2/11; see Security audit log below) | p2/11 R1–R6, C1, C2, C5, C6, C8, C11, C14–C16, Q4 |
| `tests/audit-chain.spec.ts` | Playwright `request` spec (kn-dev spec p10/19): the public keys, an online verification and an export | p10/19 R27, R34, R36 |
| `tests/validation-rules.spec.ts` | Playwright `request` spec, kn-dev spec p2/26 (every case `forSlice('p2/26')`; `MEMBER_TOKEN` and tenant B cases) | p2/26 R1–R11, R13, C1–C4, C7, C8 |
| `tests/seal-rules.spec.ts` | Playwright `request` spec, kn-dev spec p2/47 (every case `forSlice('p2/47')`; the override case uses `MEMBER_TOKEN` when set) | p2/47 R1–R10, R13, R15 |
| `tests/lifecycles.spec.ts` | Playwright `request` spec, kn-dev spec p10/01 (every case `forSlice('p10/01')`) | p10/01 R1–R5, R9, R11, R12 |
| `tests/record-transitions.spec.ts` | Playwright `request` spec, kn-dev spec p10/01 (every case `forSlice('p10/01')`) | p10/01 R14–R18, R25, R26, R28 |
| `tests/atomic-operations.spec.ts` | Playwright `request` spec, kn-dev spec p10/02 (every case `forSlice('p10/02')`; the principal case uses `MEMBER_TOKEN` when set); written with the slice, not run on a stack yet | p10/02 R1–R10, R12–R20, R23, R24 |
| `tests/rollups.spec.ts`, `tests/auto-number.spec.ts` | Playwright `request` specs, kn-dev spec p2/27 (every case `forSlice('p2/27')`; `MEMBER_TOKEN` and tenant B cases) | p2/27 R1–R12, C1–C10, C12, C14, the config graph edges (§9) |

Spec 03's Kelta Next cases on the system collections join `tests/system-collections.spec.ts` when
slice 03's suite lands here.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/api/`; kn-dev's `extract_acceptance.py` reads this table
as `kn-dev:acceptance/api/<test>`, and the Phase 1 parity report (kn-dev spec p1/12) maps each gate case
to the rows of its file, or of its file and title. Slices p1/06, p1/07 and p1/08, by their §6.
The ported former `@contract` cases map to the rows of the files they joined.

| Test | Inventory rows |
|---|---|
| `tests/formulas.spec.ts` | `core.formula.formula-fields`, `core.metadata.extended-field-types` |
| `tests/field-protection.spec.ts` | `core.authz.field-encryption`, `core.authz.server-only-fields` |
| `tests/picklists.spec.ts` | `core.metadata.picklists`, `core.metadata.extended-field-types` |
| `tests/list-views.spec.ts` | `core.ui-meta.list-views` |
| `tests/validation-rules.spec.ts` | `core.metadata.validation-rules`, `core.formula.prior-value` |
| `tests/seal-rules.spec.ts` | `core.metadata.seal-rules` |
| `tests/lifecycles.spec.ts` | `core.metadata.lifecycles` |
| `tests/record-transitions.spec.ts` | `core.api.record-transitions` |
| `tests/atomic-operations.spec.ts` | `core.query.atomic-operations`, `core.api.idempotency-key` |
| `tests/rollups.spec.ts` | `core.formula.rollup-summary`, `core.metadata.extended-field-types`, `core.metadata.derived-values` (the p8/16 C6 case) |
| `tests/auto-number.spec.ts` | `core.formula.auto-number`, `core.metadata.extended-field-types` |
| `tests/tenants.spec.ts` | `core.tenancy.tenants` |
| `tests/users.spec.ts` | `core.identity-data.users` |
| `tests/me.spec.ts` | `core.identity-data.me` |
| `tests/system-collections.spec.ts` | `core.metadata.system-collections-package` |
| `tests/caller-identity.spec.ts` | `edge.jwt-auth`, `edge.routing` |
| `tests/collections.spec.ts` | `core.metadata.collections`, `core.storage.physical-ddl` |
| `tests/fields.spec.ts` | `core.metadata.fields`, `core.metadata.field-types`, `core.metadata.relationships`, `core.storage.physical-ddl` |
| `tests/collection-wizard.spec.ts` | `core.metadata.collection-wizard` |
| `tests/collection-schema.spec.ts` | `core.metadata.collections` |
| `tests/records.spec.ts` | `core.query.record-crud`, `core.query.optimistic-locking`, `core.query.error-envelope`, `core.storage.rls` |
| `tests/records.spec.ts` › P1.08 record routes (Kelta Next) › _revert answers a metadata-reverts resource with the record | `core.metadata.history` |
| `tests/list-query.spec.ts` | `core.query.list-query`, `core.query.error-envelope` |
| `tests/record-crud.spec.ts` | `core.query.record-crud`, `core.query.optimistic-locking`, `core.query.error-envelope` |
| `tests/record-crud.spec.ts` › P1.08 record CRUD › each basic type round-trips through a record | `core.query.record-crud`, `core.storage.physical-ddl` |
| `tests/validation.spec.ts` | `core.query.error-envelope` |
| `tests/include.spec.ts` | `core.query.includes`, `core.query.sub-resources` |
| `tests/aggregate.spec.ts` | `core.query.aggregate` |
| `tests/aggregate-time-buckets.spec.ts` | `core.query.aggregate` |
| `tests/metrics.spec.ts` | `core.query.metrics` |
| `tests/reports/engine.spec.ts` | `core.query.reports`, `analytics.reports` |
| `tests/reports/engine-access.spec.ts` | `core.query.reports` |
| `tests/reports/reports.spec.ts` | `core.reports.sharing`, `analytics.reports` |
| `tests/reports/sharing.spec.ts` | `core.reports.sharing` |
| `tests/reports/runs.spec.ts` | `core.reports.sharing`, `analytics.reports` |
| `tests/reports/drill.spec.ts` | `core.reports.sharing` |
| `tests/reports/ask.spec.ts` | `core.reports.ai` |
| `tests/reports/summary.spec.ts` | `core.reports.ai` |
| `tests/reports/sources.spec.ts` | `core.reports.ai` |
| `tests/reports/drivers.spec.ts` | `core.reports.ai` |
| `tests/reports/versions.spec.ts` | `core.reports.versions`, `core.reports.builder` |
| `tests/reports/files.spec.ts` | `core.reports.files`, `analytics.reports` |
| `tests/reports/schedules.spec.ts` | `core.reports.schedules`, `core.reports.alerts` |
| `tests/reports/copies.spec.ts` | `core.reports.copies` |
| `tests/reports/places.spec.ts` | `core.reports.embedded`, `core.reports.setup` |
| `tests/views/agent-views.spec.ts` | `mcp.view-app` |
| `tests/export.spec.ts` | `dataops.data-export` |
| `tests/record-entries/entries.spec.ts` | `files.notes`, `shell.activity-timeline` |
| `tests/record-entries/opt-in.spec.ts` | `files.notes` |
| `tests/record-entries/quota.spec.ts` | `files.notes` |
| `tests/record-entries/rules.spec.ts` | `files.notes` |
| `tests/record-entries/scope.spec.ts` | `files.notes` |
| `tests/record-entries/my-tasks.spec.ts` | `files.notes` |
| `tests/record-entries/agent.spec.ts` | `files.notes` |
| `tests/record-entries/notify.spec.ts` | `files.notes` |
| `tests/view-check-gaps.spec.ts` | `core.ui-meta.page-render` |
| `tests/view-source-names.spec.ts` | `core.ui-meta.page-render` |
| `tests/conditional-fields.spec.ts` | `core.metadata.conditional-fields` |
| `tests/derived-values.spec.ts` | `core.metadata.derived-values` |
| `tests/formulas/related.spec.ts` | `core.formula.formula-fields` |
| `tests/config/plan-checks.spec.ts` | `mcp.admin-ui-tools` |
| `tests/config/ui-record-actions.spec.ts` | `core.ui-meta.quick-actions`, `dataops.mass-edit` |
| `tests/metadata/related-lists.spec.ts` | `core.ui-meta.layout-rules` |
| `tests/views/related-list-grid.spec.ts` | `shell.related-list-editing` |
| `tests/value-display.spec.ts` | `core.metadata.value-display`, `shell.icon-set` |
| `tests/hierarchy.spec.ts` | `core.query.hierarchy` |
| `tests/router-golden.spec.ts` | `core.query.record-crud`, `core.query.list-query`, `core.query.optimistic-locking`, `core.metadata.relationships`, `core.metadata.system-collections-package` |
| `tests/field-types.spec.ts` | `core.metadata.extended-field-types`, `shell.ui-portability` (the `rich_text` cases) |
| `tests/unique-constraints.spec.ts` | `core.metadata.unique-constraints` |
| `tests/field-type-records.spec.ts` | `core.metadata.extended-field-types`, `core.metadata.unique-constraints` |
| `tests/range-keys.spec.ts` | `core.metadata.range-keys` |
| `tests/pats.spec.ts` | `core.identity-data.pats` |
| `tests/jsonapi-conformance.spec.ts` | `core.query.record-crud`, `core.query.list-query`, `core.query.error-envelope` |
| `tests/quota-enforcement.spec.ts` | `core.tenancy.governor-limits` |
| `tests/audit-events.spec.ts` | `core.audit.security-audit-log`, `core.audit.login-history` |
| `tests/audit-chain.spec.ts` | `core.audit.tamper-evidence`, `core.audit.verifiable-export` |
| `tests/search.spec.ts` | `core.search.full-text`, `core.search.search-settings` |
| `tests/push-devices.spec.ts` | `notify.push` |
| `tests/web-push.spec.ts` | `notify.push` (browsers, spec p6/14) |
| `tests/erasure-report.spec.ts` | `core.erasure.anonymize`, `core.erasure.subject-request` |
| `tests/clean-ups.spec.ts` | `core.retention.policies` |

## Cases

Every case also waits for slices 06, 08, 09a and 10. "Also waits" names what else a case needs;
without it the case skips with that reason.

| File › case | Rows | Also waits |
|---|---|---|
| `tenants.spec.ts › tenants is read-only through the generic API` | C2 | the platform half: `PLATFORM_TOKEN` |
| `› a tenant admin cannot use the platform tenant API` | R9, C2 | |
| `› a tenant admin cannot change its own tenant through the platform API` | R9, C2 | the member half: `MEMBER_TOKEN` |
| `› a platform admin lists every tenant` | R5 | `PLATFORM_TOKEN` |
| `› create answers an ACTIVE tenant` | R3, C1, C11 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› create ignores status and parentTenantId` | lifecycle contract | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› create trims and lower-cases the slug` | R1 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› create refuses a slug outside the pattern` | R2 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› create refuses a duplicate slug` | R2 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› create refuses a reserved slug` | C6; spec p1/10 → Reserved top-level segments (`auth` only where the issuer base has that path) | `PLATFORM_TOKEN`, `ALLOW_MUTATION`, `OIDC_ISSUER_BASE` |
| `› the slug cannot change` | C5 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a platform admin changes name and edition` | R5 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› suspend and reactivate` | R5, C4 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a suspended tenant is not routable` | C3 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› status transitions are checked` | C4 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a decommissioned tenant cannot be changed` | C4 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a decommissioned tenant is not routable` | R6 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a decommissioned tenant keeps its slug` | R10 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› the first admin can claim the tenant` | R4, C9 | `PLATFORM_TOKEN`, `ALLOW_MUTATION`, `OIDC_ISSUER_BASE` (slice 09a's claim link: `claimUser()` in `support/tenancy.ts`). Ran once on kn-dev's test stack (2026-11-01, `KN_SLICES` set to pass the gate for this case alone): pass |
| `› a tenant admin cannot grant itself platform admin` | C10 | the member half: `MEMBER_TOKEN` |
| `› platform admins are granted and revoked` | C10, C26 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a grant needs an ACTIVE INTERNAL user of a routable tenant` | C10 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› suspending the tenant of the last platform admin is refused` | C10 | `PLATFORM_TOKEN`, `ALLOW_MUTATION`; every grant in the platform admin's own tenant |
| `› the last platform admin cannot be removed` | C10 | `PLATFORM_TOKEN`, `ALLOW_MUTATION`; exactly one grant |
| `users.spec.ts › create trims and lower-cases the email` | R12 | |
| `› an update lower-cases the email` | R12 | |
| `› an email outside the pattern is refused` | R12, C13 | |
| `› a duplicate email is refused, whatever its case` | R13, C13 | |
| `› a duplicate username is refused` | C14 | |
| `› a username equal to another user's email is refused` | C14 | |
| `› an email equal to another user's username is refused` | C14 | |
| `› a username outside the pattern is refused` | C14 | |
| `› defaults fill a new user` | R14 | |
| `› userType cannot change` | R16 | |
| `› login fields are system-maintained` | C15 | |
| `› ANONYMIZED cannot be set through the API` | R18 | |
| `› SERVICE cannot be created through the API` | R21 | |
| `› users cannot be deleted through the API` | C12 | |
| `› a member cannot write users` | R15, C19 | `MEMBER_TOKEN` |
| `› a member creating a user with an existing email gets 403` | R15 | `MEMBER_TOKEN` |
| `› a tenant admin cannot change a platform admin's email or status` | C23 | `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a deactivated user's token stops working` | R17, C16 | `MEMBER_TOKEN` (09a and 10 are in the file gate) |
| `me.spec.ts › identity answers the caller`, `› permissions answers the three maps` | R22, R23 | |
| `› a member's identity is its own` | R22 | `MEMBER_TOKEN` |
| `› a tenant admin holds its admin permissions` | R25, R28 | |
| `› a member's permissions are its profile's` | R25 | `MEMBER_TOKEN` |
| `› without a token /api/me is 401` | R26 | |
| `› Phase 1 object and field permissions are empty` | C17 | Phase 1 only (`KN_PHASE` 1) |
| `› a caller without API_ACCESS gets 403` | R26 | `NO_API_ACCESS_TOKEN` |
| `› what /api/me says matches what the API enforces` | R27 | `MEMBER_TOKEN`; its settings part also waits for 04 |
| `› P2.40 /api/me resources › /api/me is the caller and includes its permissions`, `› /api/me/permissions is the principal-permissions resource`, `› /api/me/identity is gone` | spec p2/40 C12 | `forSlice('p2/40')` |
| `system-collections.spec.ts › profile-system-permissions is read-only` | X1, C10, C17 | Phase 1 only (`KN_PHASE` 1): kn-dev spec p2/04 makes grants editable, and `../authz/` covers who may write them |
| `› profiles is read-only in Phase 1` | C25, X2 | Phase 1 only (`KN_PHASE` 1) |
| `caller-identity.spec.ts › client identity headers are ignored` | C22 | `MEMBER_TOKEN` for the member half |
| `› the edge never routes the internal API` | internal API | |

Rules covered elsewhere are not repeated here (spec §6):

- R7 (own tenant only) and R8 (the anonymous view): spec 03's system-collection cases and spec
  04's `../platform/tests/tenant-settings.spec.ts`.
- R6's unknown-slug case (formerly `@contract`): slice 10's.
- R11, R19, R20, R24, C18, C20, C21 and C24: kn-core tests.
- The assertion's own checks (C22: audience, expiry, skew, key rotation, `tid` against the URL
  tenant): kn-sdk-rust and kn-core tests. A black-box client cannot sign an assertion, so the
  specs check only that forged headers are ignored.
- The edge's principal cache (spec Q4): slice 10's tests.

The slice's events (`kn.config.tenants.changed.<tenantId>`, `kn.config.platform-admins.changed`,
`kn.inval.principal.<userId>`) are internal subjects, and no spec reads NATS. The specs check
their effects instead: a new tenant becomes reachable through the edge, and a deactivated user's
token is refused.

## Callers

| Variable | Who | Why |
|---|---|---|
| `API_BASE_URL` | tenant A's base URL through the edge (`<edge>/<tenant A slug>`) | every case |
| `API_TOKEN` | a tenant A user on the System Administrator profile, without the platform-admin grant | every case |
| `MEMBER_TOKEN` | a tenant A user on the Standard User profile | the member cases |
| `NO_API_ACCESS_TOKEN` | a tenant A user on a profile without `API_ACCESS` (Minimum Access) | R26's 403 |
| `PLATFORM_TOKEN` (+ `PLATFORM_BASE_URL`, default `API_BASE_URL`) | a user with a `platform_admin` row (spec C10): 09a's bootstrap admin, or one a platform admin granted | the platform tenant API and grants |
| `EDGE_URL` | the edge without a slug (default: `API_BASE_URL` without its last path segment) | reaching a newly created tenant; the internal-API case |
| `OIDC_ISSUER_BASE` | the stack's `KELTA_AUTH_ISSUER_URI`, as the runner reaches it | the first admin's claim link (slice 09a), minted and opened under the tenant issuer; the reserved-slug case (the first segment of its path, if it has one, is an edge segment) |
| `ALLOW_MUTATION` | `1` on a throwaway stack | the cases that create tenants or grants |
| `KN_PHASE`, `KN_SLICES` | what the stack has built (default: every Phase 1 slice) | "runs when … lands" |
| `PUSH_STAND_IN_URL` | the push service stand-in's base (`http://127.0.0.1:8034`; spec p6/14 R16) | `tests/web-push.spec.ts`, which fails without it |
| `SETTLE_MS` | how long a change may take to reach every replica and the edge (default 2000, spec C11) | reads after a write |

Never use a tenant A admin as `PLATFORM_TOKEN`: several cases check that `API_TOKEN` is not a
platform admin.

## Fixtures

- **Tenants.** The tenant cases make tenants with slugs `acc-p106-…` and set each one
  `DECOMMISSIONED` at the end. Kelta Next has no tenant delete (spec 02 Q11), so their rows stay:
  run them on a throwaway stack.
- **Users.** The users cases make their own users with unique `example.com` emails (RFC 2606) and
  deactivate them at the end. Kelta Next has no user delete (spec C12).
- **Grants.** `tenants.spec.ts › platform admins are granted and revoked` grants tenant A's admin
  the platform-admin grant and revokes it in a `finally`; other suites running at the same time
  can see the admin as a platform admin meanwhile. `users.spec.ts › a tenant admin cannot change a
  platform admin's email or status` grants a fresh tenant A user and revokes it in a `finally`. A
  revoked grant keeps its row (spec C26), so these runs leave revoked rows.
- **Shaped stacks.** Two cases run only on a stack shaped for them and skip otherwise:
  `› the last platform admin cannot be removed` needs exactly one grant, and `› suspending the
  tenant of the last platform admin is refused` needs every grant in the platform admin's own
  tenant. A wrong stack can lock its platform admins out (recover with 09a's bootstrap grant
  command), so run them on a throwaway stack.

## Running

From this folder (`acceptance/api/`), in a container on the stack's network or from the host against the
published ports:

```bash
npm ci
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export MEMBER_TOKEN=<tenant A Standard User token>
export NO_API_ACCESS_TOKEN=<tenant A Minimum Access user token>
export PLATFORM_BASE_URL=http://<kn edge>/<platform admin's tenant slug> PLATFORM_TOKEN=<platform admin token>
export OIDC_ISSUER_BASE=http://<kn edge>/auth      # KELTA_AUTH_ISSUER_URI: the claim link
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10   # what the stack has built; unset at the gate
export ALLOW_MUTATION=1                            # throwaway stack only
npx playwright test
npm run typecheck
```

Run each once per topology: split and all-in-one (`kn`).

## First-run notes

- `tenants.spec.ts › create refuses a slug outside the pattern` expects an error at the slug
  pointer, not a fixed code: the generic validator answers `pattern`, or `maxLength` for the
  64-character case. Pin the code once slice 08's error catalog is settled.
- The users cases send `profileId` as an attribute on `POST /api/users`, as the retired reference
  api/ suite's `createUser` did on today's Kelta. If slice 08 serves references only as
  relationships, only `support/tenancy.ts` changes.
- `system-collections.spec.ts` sends `profileId`, `permissionName` and `granted` as the
  attributes of `profile-system-permissions`. The read-only stage answers before the body is
  read, so only the list filter `filter[profileId][eq]` depends on those names.
- `caller-identity.spec.ts` forges `Kn-Assertion` with `alg: none`. The edge must strip it before
  any check; a `401` from the edge's own JWT check of the bearer is also a pass for the anonymous
  case.
- `ownTenantId` reads `GET /api/tenants`, narrowed to the caller's own row (spec R7).
- `me.spec.ts › a caller without API_ACCESS gets 403` was drafted with the former `@contract`
  tag, but today's Kelta answers a Minimum Access or Read Only user (`API_ACCESS: false`) `200`
  on `/api/me/**` and on record reads, with a session token and with a PAT. So the 403 is Kelta
  Next's own (spec R26), not contract.

## Collections and fields (slice p1/07)

Spec: [`kn-dev/specs/p1/07-collections-fields.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/07-collections-fields.md)
(reviewed 2026-11-01). The rules of user collections and their fields through the generic CRUD
of `collections` and `fields`, the wizard API and the schema endpoint, which spec p2/40 made the
`collection-definitions` resource (`POST /api/collection-definitions`,
`GET /api/collection-definitions/{name}`; were `POST /api/collections/_define` and
`GET /api/collections/{name}/schema`). A field's type is the attribute `fieldType`, and its
`collectionId` and `referenceCollectionId` are relationships (spec p2/40 D6). Kelta Next only: these
admin and metadata APIs may change (agent guide rule 2). R14 through a record (each basic type round-trips) is
`record-crud.spec.ts › each basic type round-trips through a record`, ported from kn-acceptance's
former `@contract` `api/tests/user-collection-storage.spec.ts`; that file's R16 and R17 cases
(a LOOKUP target's delete, a MASTER_DETAIL parent's delete) were not ported. The database side, the user tables and the migrate step that reconciles
them, is [`../platform/user-tables.sh` and `reconcile.sh`](../platform/README.md#collections-and-fields-slice-p107).

**Status (2026-11-01): none of these has run.** Every case needs slices 07 (the rules, the DDL
engine), 08 (the generic CRUD, router and error envelope that serve collections, fields and
records; spec Q14), 06 (tenant resolution, `/api/me`), 09a (the caller's token) and 10 (the edge
in front of core). Each file skips every case with "runs when 06 / 07 / 08 / 09a / 10 land" until
`KN_SLICES` lists them. Meanwhile kn-core's tests check the same rules in-process (slice 07's build,
kelta-io/kn-core#10).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/collections.ts` | slice gating (`COLLECTION_SLICES`), collection, field and record helpers; the clients and HTTP are `support/tenancy.ts`'s | — |
| `tests/collections.spec.ts` | Playwright `request` spec | R1–R6, R20–R22, C8, C10, C12–C14, C16, C19, C22 |
| `tests/fields.spec.ts` | Playwright `request` spec | R8–R13, R15, R18, R22, C2, C7–C9, C11, C15, C17, C18, C23 |
| `tests/collection-wizard.spec.ts` | Playwright `request` spec | C20 (Wizard API contract) |
| `tests/collection-schema.spec.ts` | Playwright `request` spec | R22, R23, C16 (Schema endpoint contract) |

`createUserCollection` uses the documented `DATABASE_BUSY` rollback response and `Retry-After`
(p1/08 C23) to repeat a positive fixture metadata write at most twice, starting each retry within 15 seconds
of the first refusal. The direct `postCollection` and `postField` helpers preserve initial
responses for tests of the API contract.

### Cases

| File › case | Rows |
|---|---|
| `collections.spec.ts › create fills the platform values` | R3 |
| `› name is required`, `› name must match the pattern` | R1, R2 |
| `› a name over 63 characters is refused` | C8 |
| `› a duplicate name is refused` | R4 |
| `› a collection cannot be renamed` | R5, C10 |
| `› a route segment is a reserved name` | R6, C14 |
| `› path and currentVersion are platform-set`, `› every definition change increases currentVersion` | C19 |
| `› a new collection has the four audit fields first`, `› audit fields refuse API writes` | C16 |
| `› the display field must belong to the collection` | C22 |
| `› an empty collection deletes without confirmation` | R20 |
| `› a collection with records needs confirmation` | R21, C12 |
| `› a referenced collection cannot be deleted` | C13, replaced by spec p2/08 C5 (G2: `IN_USE` with `meta.dependants` and `meta.dependantCount`) |
| `› an inactive collection is not served and keeps its records` | R22 |
| `fields.spec.ts › name is required, reserved and patterned` | R8, R9, R10 |
| `› links and relationships are reserved names` | spec p2/40 C17, D7 (`forSlice('p2/40')`) |
| `› basic types and aliases are stored canonical` | R11, R12, R13 |
| `› a Phase 2 type is refused` | R11 |
| `› a column clash is refused` | C7 |
| `› a column over 63 bytes is refused` | C8 |
| `› name, type and reference target cannot change` | C9 |
| `› a field on a system collection is refused` | C15 |
| `› a reference target by name or by id fills the other`, `› derived reference attributes` | R18, C17 |
| `› a reference target must be an active collection` | C18 |
| `› deleting a field with values needs confirmation`, `› deleting an empty field drops its column` | C11 |
| `› an inactive field is not served and keeps its values` | R22 |
| `› turning unique on with duplicates is refused` | C23 |
| `› a new field is writable at once` | R15, C2 (and spec Q10) |
| `collection-wizard.spec.ts › one call creates collection, fields and table` | C20 |
| `› an invalid field creates nothing`, `› a taken name creates nothing` | C20 |
| `› every error is reported with its pointer` | C20 |
| `› package-only keys are refused` | C20 |
| `collection-schema.spec.ts › the schema lists active fields in order` | R23, C16 |
| `› an unknown or inactive collection is 404` | R22, R23 |

Rules covered elsewhere (spec §6): R7 and C2's registry refresh are spec 03's drafts
(`system-collections.spec.ts`, `config-broadcast.sh`, retired with the Phase 1 drafts; in history at kn-dev `50de55f98`);
R19 is `record-crud.spec.ts › a duplicate unique value is refused` and `validation.spec.ts ›
unique: an update that sends the record's own unique value back answers 200`; R26 is
`../platform/tests/record-events.spec.ts`. The DDL lock timeout (`SCHEMA_BUSY`), concurrent field
adds, the rollback of a failed DDL and the hashed object names of long collection names are
kn-core tests: a black-box client cannot hold a table lock or make a DDL statement fail on demand.

### Environment and fixtures

`API_BASE_URL`, `API_TOKEN` (a tenant A admin), `KN_SLICES` and `KN_PHASE` as above, plus
`READY_TIMEOUT_MS` (how long a definition change may take to show on every replica, default
60000) and `WRITE_ROUNDS` (the add-a-field-then-write rounds of `› a new field is writable at
once`, default 20).

- Every collection is a new user collection named `acc_p107_…`, deleted with `?confirmDestructive=true`
  after its case. A case that fails before its cleanup can leave one behind; delete the `acc_p107_*`
  collections when that happens.
- Fields are made with `POST /api/fields` and `collectionId` and listed with
  `GET /api/fields?filter[collectionId][eq]=<id>&sort=fieldOrder` (spec Q13); a reference target
  goes in as the `referenceCollectionId` relationship, as kn-acceptance's retired reference suite
  (`api/support/collections.ts`) did on today's Kelta.
- `createUserCollection` waits until two reads in a row show the new record route and every new
  field in the schema endpoint, so the setup of a case never depends on the stale-replica rule.
  `fields.spec.ts › a new field is writable at once` checks that rule by never waiting; it shows
  it only when the edge spreads calls over two or more replicas.

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10   # what the stack has built; unset at the gate
npx playwright test tests/collections.spec.ts tests/fields.spec.ts tests/collection-wizard.spec.ts \
  tests/collection-schema.spec.ts
```

### First-run notes (against slice 07's build, kelta-io/kn-core#10)

- `collection-wizard.spec.ts › every error is reported with its pointer` fails on that build. Its
  `_define` answers the problems it finds without the database first, and checks a reference
  target (C18) only when there were none, so the reply holds 3 of the 4 errors (the missing target
  at `/data/attributes/fields/1/reference/collection` is absent). The spec says the call "checks
  the whole document first and answers 400 with every error", so the case stays until the spec or
  the build changes.
- `fields.spec.ts › turning unique on with duplicates is refused` expects the `unique` error at
  `/data/attributes/uniqueConstraint`, as the DDL engine contract and the build say.
- Pointers on relationships (C22: `/data/relationships/displayFieldId`), the `Location` header and
  the `included` fields of `_define`'s `201` are rendered by slice 08. The build names the C22
  error's field `displayFieldId` and leaves the pointer to 08's error envelope.
- Every other expected code and detail matches the build's texts: the collection and field name
  rules, `RESERVED_COLLECTION_NAME`, `immutable` (rename, C9), `COLUMN_NAME_CONFLICT`, the C8
  lengths, C15, C16, C17, C18, `CONFIRMATION_REQUIRED` (C11, C12; `meta.records`). C13's
  `COLLECTION_REFERENCED` is gone: spec p2/08 G2 answers `IN_USE` with `meta.dependants` (C5).

## Records (slice p1/08)

Spec: [`kn-dev/specs/p1/08-record-crud.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/08-record-crud.md)
(reviewed 2026-11-01). JSON:API record CRUD on user collections, the list query grammar, optimistic
locking and the error envelope: the former `@contract` cases of kn-acceptance's `api/tests/records/`
and `api/tests/errors/validation.spec.ts` ([Cases ported from the retired `@contract`
suites](#cases-ported-from-the-retired-contract-suites)),
the deliberate changes (spec §3), the details of the error envelope, and the replay of today's
router goldens with their named edits. The cascade events (C22) are
[`../platform/tests/cascade-events.spec.ts`](../platform/README.md#records-slice-p108).

**Status (2026-11-01): none of these has run.** Every case needs slices 07 (collections and fields)
and 08 (records), and each file skips every case with "runs when 07 / 08 land" until `KN_SLICES`
lists them (`gateOnRecordSlices`). In practice they first run at the Phase 1 gate: `API_BASE_URL`
is the edge (slice 10) and `API_TOKEN` a tenant admin's token (slices 06 and 09a).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/records.ts` | slice gating (`RECORD_SLICES`), an HTTP client with any method, body, Content-Type, Accept and headers, reply helpers, the record fixture; the callers are `support/tenancy.ts`'s | — |
| `tests/records.spec.ts` | Playwright `request` spec | Request contract step 2; R2, R3, R5, R6, R20, R21, R23, R33, R35, R36; C1–C4, C7, C8, C21, C31, C34; Q9, Q20 |
| `tests/list-query.spec.ts` | Playwright `request` spec | R8–R18 (R12 with collation `C`, X10), R14a; C9, C10, C12–C14, C16, C17, C29, C33; kn-dev spec ops/db-query-load B3, C1–C4 |
| `tests/record-crud.spec.ts` | Playwright `request` spec | R1, R5, R19–R21, R24, R26, R29, R30; C1; spec p1/07 R14 |
| `tests/validation.spec.ts` | Playwright `request` spec | spec p1/03 R8–R10, R12–R16; R31 |
| `tests/include.spec.ts` | Playwright `request` spec, from Phase 2 (`forSlice('p2/03')`) | C33 (`include` served) |
| `tests/router-golden.spec.ts` | Playwright `request` spec; reads the goldens in `router-goldens/` | Q16; C24, C25; R3, R6 |

### Cases

| File › case | Rows |
|---|---|
| `records.spec.ts › a bad credential is 401`, `› an unknown slug is TENANT_NOT_FOUND` | Request contract step 2 |
| `› an anonymous caller is 401 on a user collection`, `› a member cannot write setup collections` | C34, Q9 |
| `› an inactive collection is 404` | R2, C21 |
| `› an unserved path is 404 and a wrong method 405`, `› GET on a write-only static path is 405` | R3, C3 |
| `› another tenant's record is 404`, `› a list holds only the tenant's own records` | R5, R36 |
| `› get by display field` | R6 |
| `› a flat body is 400`, `› a body that is not an object is 400` | R20; spec p2/40 A7 |
| `› a write without Content-Type is 415`, `› application/json is not a request media type` | R33; spec p2/40 D2, C2 |
| `› audit fields come from the credential` | R21, R23, Q20 |
| `› the answer is application/vnd.api+json whatever Accept says` | spec p2/40 G1, C1 (R35, C31 gone) |
| `› an unknown collection is kn-core's 404` | C1 |
| `› a sub-resource path is 404` | C2 (permanent: spec p2/03 C13) |
| `› the request id is in the header and the error` | C4 |
| `› write answers carry the new ETag` (and `PUT` is 405: spec p2/40 A12), `› _revert answers a metadata-reverts resource with the record` | C7, C8; spec p2/40 A14, C11 |
| `› a new collection and field are served at once` | C21 |
| `list-query.spec.ts › ties keep a stable order across pages` | C9 |
| `› a descending sort breaks ties descending` | C9 as kn-dev spec ops/db-query-load B3 amends it |
| `› cursor pages read every row once`, `› a cursor page has no total`, `› a cursor with another sort is refused`, `› page[after] with page[number] is refused` | kn-dev spec ops/db-query-load C1–C4 |
| `› text operators match % and _ literally` | C10 |
| `› a filter value of the wrong type is 400 without database detail` | C12, C29 |
| `› isnull takes true, false, 1 and 0 only` | C13 |
| `› an operator that does not fit the type is 400` | R14a |
| `› include is 400 in Phase 1` | C33 (skips once p2/03 is built: `include.spec.ts` runs then) |
| `› parameter errors name the parameter` | C14; spec p2/40 C15 (`source.parameter` only, the field in `meta.field`) |
| `› get by id applies sparse fieldsets like the list`, `› a bracket for another type is ignored` | C16 |
| `› links keep repeated parameters` | C17 |
| `› text sorts and compares in the pinned collation` | R12, X10 |
| `router-golden.spec.ts › create_valid` … `› routing_post_on_record_path` (40 goldens) | Q16, C24, C25 (Phase 1 only: skip once p2/40 is built) |

`list-query.spec.ts › text sorts and compares in the pinned collation` was drafted as a
(former) `@contract` case and moved here when it landed: today's Kelta sorts and compares text in its
database's collation, and on kn-acceptance's reference stack (`en_US.utf8`) it answered
`sort=label` with `apple, banana, Banana, eclair, Éclair, Zebra`, `filter[label][gt]=Zebra` and
`filter[label][lt]=a` with nothing, and `filter[label][gte]=É` with `eclair, Éclair, Zebra`. Kelta
Next pins collation `C` (spec X10), so the order is Kelta Next's own.

`router-golden.spec.ts` replays every user-collection CRUD golden of today's
`DynamicCollectionRouterGoldenTest` that Phase 1 serves (9 create, 5 get plus `etag_get_uncached`,
8 list, 9 patch, `put_valid`, 5 delete, `routing_five_segments`, `routing_post_on_record_path`). It
builds the golden test's five collections with Phase 1 field types, reseeds the golden's rows
before each case, and compares status, Content-Type, `ETag`, `X-Request-Id` and the whole
normalized body. Each difference from a golden is a named edit in the file with its spec row (C25
and R7 every field served; C24 no echo of an unknown relationship; C7 `ETag` on writes; C4
`X-Request-Id`; C14 and R16 `source.parameter`; R18 audit attributes in sparse fieldsets; R26
`400 unique`; R33 charset stripped; R8 links compared parsed). Not replayed: the `child_*` and
`include` goldens and `routing_post_on_child_record_path` (Phase 2), the system-collection goldens
(spec 03, X1) and `delete_referenced` (kn-core's
`restricting_reference_answers_referenced_record` covers R27). The goldens are this suite's copy
in `router-goldens/`; on today's Kelta they were kn-acceptance's reference tests
`api/tests/router-golden/`, retired with Java compatibility. The goldens are Phase 1's shapes
(`application/json`, flat bodies, `PUT`, `metadata`, references as attributes), which slice p2/40
drops on purpose (its §3), so every case skips once p2/40 is built (`sliceBuilt('p2/40')`); the
record jobs they pinned stay covered by `record-crud.spec.ts`, `list-query.spec.ts`,
`records.spec.ts` and `jsonapi-conformance.spec.ts`.

Rules covered elsewhere (spec §6): R24's several errors, R25 and R36's system-collection case are
spec 03's suites; R28 is `../platform/tests/record-events.spec.ts`; R37 is spec 03's
`config-broadcast.sh`; C27 is spec 04's settings suite. Every other row of §6 is a kn-core test.

### Environment and fixtures

`API_BASE_URL`, `API_TOKEN` (a tenant A admin), `KN_SLICES`, `KN_PHASE` and `READY_TIMEOUT_MS` as
above, plus:

| Variable | What | Used by |
|---|---|---|
| `MEMBER_TOKEN` | a tenant A user with `API_ACCESS` but neither `CUSTOMIZE_APPLICATION` nor `MODIFY_ALL_DATA` (optional) | `records.spec.ts › a member cannot write setup collections` |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a second tenant's base URL and admin token (optional) | `records.spec.ts › another tenant's record is 404` |
| `GOLDEN_DIR` | the goldens folder (default `../router-goldens/` from `tests/`) | `router-golden.spec.ts` |

- `› a sub-resource path is 404` runs at every phase (spec p2/03 C13 cut the sub-resource routes); `› include is 400 in
  Phase 1` skips once slice p2/03 is built (`sliceBuilt('p2/03')`), exactly when `include.spec.ts`
  runs. `› audit fields come from the credential` also needs 06 (`/api/me`).
- Every collection is a new user collection named `acc_p108…`, deleted with `?confirmDestructive=true` after
  its file or case. A run that dies before its cleanup can leave some behind; delete the
  `acc_p108*` collections when that happens.
- `createRecordFixture` makes `regions`, `accounts` and `contacts` with Phase 1 field types only
  (STRING, INTEGER, BOOLEAN, DATE, LOOKUP, MASTER_DETAIL), sets `accounts`' display field to
  `slug`, and `seedRecordFixture` seeds one row at a time, so creation order is the default order.
- `createNamedCollection` waits until two reads in a row show the record route and every new
  field. `› a new collection and field are served at once` never waits (spec C21).

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export KN_SLICES=01,02,03,04,05,06,07,08,09a,10   # what the stack has built; unset at the gate
export MEMBER_TOKEN=<tenant A member token>                                                         # optional
export TENANT_B_BASE_URL=http://<kn edge>/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>   # optional
npx playwright test tests/records.spec.ts tests/list-query.spec.ts tests/router-golden.spec.ts
```

## Extended field types and unique constraints (slice p2/05)

Spec: [`kn-dev/specs/p2/05-extended-field-types.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/05-extended-field-types.md)
(built 2026-11-02). The `field-types` catalog's new entries (`CURRENCY`, `PERCENT`,
`PHONE`, `EMAIL`, `URL`, `RICH_TEXT`, `EXTERNAL_ID`, `ARRAY`, `GEOLOCATION`), their type rules and
companions, tenant field types, and composite unique constraints as the collection attribute
`uniqueConstraints`. Kelta Next only: the `field-types` and `collections` admin API may change. The
record half, record CRUD with the new types and a composite key (R1–R8, R10, R11), is
`tests/field-type-records.spec.ts` (kn-acceptance's former `@contract` cases, ported).

`RICH_TEXT` is a `rich-text.v1` document (kn-dev spec ops/ui-portability R25–R28, Q2, which
supersede p2/05 D10): the five `field-types.spec.ts › rich_text …` cases write documents and HTML
strings, read canonical documents back, and check the `href` refusal at its pointer, the
`records.rich-text.max-bytes` limit (`maxLength`), the importer's drop of `script` and the
`isnull`-only filter. A value an earlier release stored as HTML in a `text` column cannot be made
through the API; the `rich-text-ast` migrate step and the read of such a value are kn-core's DB tests
(`records_it::rich_text_migration`).

**Run (2026-11-02, slice p2/05 built):** the whole `acceptance/api` suite with `KN_PHASE=2
KN_SLICES=p2/05` on a local test stack (`compose.yaml` + `compose/overlays/test.yaml`). Its `kn` image was
built from kn-core `v0.20.0` plus kelta-io/kn-core#45, kn-edge `v0.1.7` and kn-identity `v0.4.3`,
all on kn-sdk-rust `v0.12.0`. API_TOKEN was a tenant admin, PLATFORM_TOKEN the stack admin, and
there was no member user. Result: 213 passed, 1 failed, 187 skipped (later slices, and cases that
need a token not set). The p2/05 files' 37 cases all passed except
`unique-constraints.spec.ts › a member without CUSTOMIZE_APPLICATION cannot change constraints`,
which skipped without MEMBER_TOKEN. The first run's findings are fixed:

- `field-types.spec.ts › values that do not fit answer 400 type`: an 18-digit `CURRENCY` string was
  refused, because a double lost its digits. Fixed by kelta-io/kn-core#45 (spec D9).
- `collection-wizard.spec.ts › an invalid field creates nothing` used `EMAIL` as the invalid type.
  Once p2/05 is built it uses `ENCRYPTED` (`sliceBuilt('p2/05')`).

Every case waits for slice p2/05: its describe
takes `forSlice('p2/05')` (`support/slices.ts`), which tags it `@p2-05` and skips it with "runs when
p2/05 lands" until the stack has the slice: `KN_PHASE` 3 or later, `KN_PHASE` 2 with `KN_SLICES`
unset (the Phase 2 gate), or `KN_SLICES` listing `p2/05`. The tag keeps the cases out of the Phase 1
gate by rule (`../gate/README.md` → Later-phase cases). When p2/05 is built, `fields.spec.ts › a
Phase 2 type is refused` refuses only `ENCRYPTED` and an unknown type (`sliceBuilt('p2/05')`).
When p2/08 is built (`sliceBuilt('p2/08')`), `› a field type in use cannot be deleted` and
`› a field a constraint names cannot be deleted` expect p2/08's G2 detail and `meta.dependants`
instead of 05's own (spec 05 D8, spec 08 → Guards), as does p1/07's
`collections.spec.ts › a referenced collection cannot be deleted`.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/slices.ts` | a later phase's slice gating for any spec: `forSlice('p2/05')` (the tag and the skip), `sliceBuilt` | — |
| `support/field-types.ts` | field-type, collection and error helpers | — |
| `tests/field-types.spec.ts` | Playwright `request` spec | R9, C1–C9, D1 (Catalog entry, Value, Companion and Tenant field types contracts) |
| `tests/unique-constraints.spec.ts` | Playwright `request` spec | R12–R16, C10–C12, D5 (Unique constraints contract) |
| `tests/field-type-records.spec.ts` | Playwright `request` spec | R1–R8, R10, R11 (records with the new types and a composite key) |
| `tests/range-keys.spec.ts` | Playwright `request` spec | p2/48 R1–R7, R9, R10 (range keys: the attribute, overlap, inverted and null-key rules) |

Environment: `API_BASE_URL`, `API_TOKEN`, `KN_PHASE`, `KN_SLICES` and `READY_TIMEOUT_MS` as above;
`MEMBER_TOKEN` (optional) for `unique-constraints.spec.ts › a member without
CUSTOMIZE_APPLICATION cannot change constraints`. Every collection is a new `acc_p107…` or
`acc_p205…` user collection, and every tenant field type a new `CUSTOM_…` key, deleted after its
case.

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export KN_SLICES=p2-05          # on a stack with the slice; unset at the Phase 2 gate (KN_PHASE=2)
npx playwright test tests/field-types.spec.ts tests/unique-constraints.spec.ts
```

## Security audit log (slice p2/11)

`tests/audit-events.spec.ts` (kn-dev spec p2/11: the `event-types` catalog, the audit events of
kn-identity, kn-core and kn-edge, the `audit-events` log and the platform log) needs
`TENANCY_SLICES` and slice p2/11 (`forSlice('p2/11')`, tag `@p2-11`). All 20 passed on 2026-11-06
on the all-in-one gate stack, built locally (evidence, not a gate pass).

- The writer stores events asynchronously, so each read polls for up to `AUDIT_WAIT_MS` (default
  15000, or `SETTLE_MS` when larger).
- Each case makes its own tenant A users (claim link, then direct login: `OIDC_ISSUER_BASE` and a
  stack with direct login on) and deactivates them at the end. The lockout case locks its own
  fresh user; the coalescing cases use a fresh login or a fresh user, so their window is new.
- `MEMBER_TOKEN` (the read gate), `TENANT_B_*` (isolation, the paired platform row and the flood
  case's other tenant) and `PLATFORM_TOKEN` (the platform log; it grants and revokes the
  platform-admin grant of a fresh user and creates tenants) are required once p2/11 is selected.
- The runner must not be in `edge.trusted-proxies`: the spoofed `X-Forwarded-For` case expects the
  edge to ignore the header. The platform admin's home tenant must not be tenant B.
- The flood case sends 100 unique-login attempts to a tenant it creates, at the seeded
  `identity.audit.admission.*` values, from one address, so it reaches the address count only. It
  leaves that tenant behind, as the tenant cases do.

## Personal access tokens (slice p2/01)

`tests/pats.spec.ts` (kn-dev spec p2/01: the self-service and admin token API, its rules, and how
a token follows its owner) needs `TENANCY_SLICES` as above, and slice p2/01: its describes take
`forSlice('p2/01')` (tag `@p2-01`), so below `KN_PHASE=2`, or at `KN_PHASE=2` with a `KN_SLICES`
that does not name `p2/01`, every case skips with "runs when p2/01 lands".

**Run (2026-11-02, slice p2/01 built):** `KN_PHASE=2 KN_SLICES=p2/01 ALLOW_MUTATION=1` on a local test
stack (`compose.yaml` + `compose/overlays/test.yaml`, `identity.direct-login.enabled` on) whose `kn` was built
from kn-core#50 (with #48 and #49), kn-edge `v0.3.0` and kn-identity `v0.5.0` on kn-sdk-rust
`v0.14.0`, with `API_TOKEN` a tenant A admin, `PLATFORM_TOKEN` the stack admin and a tenant B
admin: 17 passed. The `pat.*` setting cases need kelta-io/kn-core#48 (`filter[key]` on
`setting-values`). Spec p2/01 §9 has the details.

- Each case makes its own tenant A users and deactivates them at the end. A user that signs in
  gets a password through a claim link and signs in by direct login, so the file needs
  `OIDC_ISSUER_BASE` and a stack with direct login on (the gate stacks).
- `› the limits are settings` and `› self-service off stops a mint, not a list or a revoke` write
  tenant A's `pat.*` values and remove them: `ALLOW_MUTATION=1`.
- `› at most ten live tokens; an expired one does not count` needs tenant A at the default
  `pat.max-live-per-user` (10).
- `› a platform admin's tokens are minted only by a platform admin` needs `PLATFORM_TOKEN`; the
  case grants the platform-admin role to a new user and revokes it.
- The tenant B case needs `TENANT_B_BASE_URL` and `TENANT_B_TOKEN`.
- Tokens are never printed; an assertion message shows a status and an error body only.

## Trees (slice p2/42)

Spec: [`specs/p2/42-tree.md`](../../specs/p2/42-tree.md). The tree operators `ancestorsOf` and
`descendantOf` on a `hierarchical` self lookup, `meta.truncated` past `query.hierarchy.max-depth`,
`422 HIERARCHY_CYCLE`, and child counts through `_aggregate`. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/hierarchy.spec.ts` | Playwright `request` spec: `› P2.42 tree operators` (its own fixture) | R11–R16, C4, C7 |

Every describe takes `forSlice('p2/42')` (tag `@p2-42`). `TENANT_B_BASE_URL` and `TENANT_B_TOKEN`
for `› ancestorsOf stops at an unreadable step and never crosses tenants`; `ALLOW_MUTATION=1` and
`PLATFORM_TOKEN` for `› past max-depth the walk is truncated`, which sets tenant A's
`query.hierarchy.max-depth` to 2 and removes the value after. The read scope on each step of a walk
is kn-core's `records_it::hierarchy::scope_applies_to_every_step`. Every collection is a new
`acc_p242…` user collection, deleted after the describe.

## Query breadth (slice p2/03)

Spec: [`kn-dev/specs/p2/03-query-breadth.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/03-query-breadth.md)
(built 2026-11-02, kn-core `v0.26.0`). `include` with relationship paths and inverse (to-many)
relationships, child records through the related link (no sub-resource routes), the access stage
for included resources, and `GET /api/{collection}/_aggregate`. Kelta Next only.

**Run (2026-11-02, slice p2/03 built):** `KN_PHASE=2 KN_SLICES=p2-03 ALLOW_MUTATION=1` on a local
test stack (`compose.yaml` + `compose/overlays/test.yaml`) whose `kn` was built from kn-dev `main` with
kn-core's crates patched to kelta-io/kn-core#59 (kn-identity `v0.5.4`, kn-edge `v0.3.1`, kn-sdk-rust
`v0.15.0`), `API_TOKEN` the stack admin and no member user: `include.spec.ts` and
`aggregate.spec.ts` 34 passed, 2 skipped (`› an include the caller may not read is left out` and
`› a member reads as on the list`, which need `MEMBER_TOKEN`). The whole `acceptance/api` suite with
`KN_SLICES` naming every built Phase 2 slice: 267 passed, 16 failed, 118 skipped; no failure
touches `include`, `_aggregate` or `inverseName` (the tenant-admin cases need an admin who is not
the platform admin; a collection named `links` is still accepted, spec p2/40 C17, which then
breaks `/api/me/permissions`; and p1-era cases that p2/40 changed).

Every describe takes `forSlice('p2/03')` (tag `@p2-03`): below `KN_PHASE=2`, or at `KN_PHASE=2`
with a `KN_SLICES` that does not name `p2/03`, every case skips with "runs when p2/03 lands".

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/include.spec.ts` | Playwright `request` spec: `› P2.03 record include` (its own five-collection fixture), `› P2.03 inverse names` | R1–R10, C1–C11, C13, D4, D9, D11; Inverse name contract 2–5 |
| `tests/aggregate.spec.ts` | Playwright `request` spec: `› P2.03 aggregates` (its own fixture) | R11–R13, C14–C22 |
| `tests/records.spec.ts › … › a sub-resource path is 404` | Playwright `request` spec (Phase 1's case, now permanent) | C13 |

Environment: `API_BASE_URL`, `API_TOKEN`, `KN_PHASE`, `KN_SLICES` and `READY_TIMEOUT_MS` as above;
`MEMBER_TOKEN` (optional) for `› an include the caller may not read is left out` and `› a member
reads as on the list`; `ALLOW_MUTATION=1` for `› past max-resources the include is refused` and
`› past max-groups the aggregate is refused`, which set tenant A's `query.include.max-resources` or
`query.aggregate.max-groups` and remove the value after. The depth and rounding cases need tenant A
at the defaults of `query.include.max-depth` (3) and `query.aggregate.avg-scale` (6). Every
collection is a new `acc_p203…` user collection, deleted after its describe.

```bash
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
export KN_PHASE=2 KN_SLICES=p2-03   # on a stack with the slice; KN_SLICES unset at the Phase 2 gate
npx playwright test tests/include.spec.ts tests/aggregate.spec.ts
```

## Time buckets (slice p2/43, draft)

Spec: [`kn-dev/specs/p2/43-chart-stat-date-range.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/43-chart-stat-date-range.md)
(draft, 2026-11-27; not built). `tests/aggregate-time-buckets.spec.ts` (`› P2.43 aggregate time
buckets`, its own fixture) covers R1–R8: `timeBucket` and `timeZone` on `_aggregate`, required bounds,
filled answers ordered by bucket, `auto`, the bucket cap and `calendar.week-start`. Every describe
takes `forSlice('p2/43')` (tag `@p2-43`). The cases were written with the spec and have not run.

Environment as for slice p2/03 above; `MEMBER_TOKEN` (optional) for `› a member reads as on the
list`; `ALLOW_MUTATION=1` and the platform operator for the second half of `› week buckets start on
calendar.week-start`, which sets tenant A's `calendar.week-start` and removes the value after. Tenant A
needs the defaults of `query.aggregate.max-groups` (1000) and `query.aggregate.auto-max-buckets` (100).

## Metrics (slice p8/09, draft)

Spec: [`specs/p8/09-metrics.md`](../../specs/p8/09-metrics.md) §6. The config type `metrics` (rows
`POST /api/metrics`, JSON:API, setup readers only) and its read routes `GET /api/metric-definitions`,
`/{name}`, `/{name}/results` and `/{name}/drivers`, and the `metric` view source's save and validation
rules. Kelta Next only; written with the spec, before the slice is built.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/metrics.spec.ts` | Playwright `request` spec: `› P8.09 metrics` (its own nine-collection fixture) | R1, R1a, R2–R4, R5's preset case, R6–R11, R12 (not the delegated case), R13–R15, R18's API cases |
| `tests/reports/engine.spec.ts` | Playwright `request` spec: `› P11.01 report engine` (`forSlice('p11/01')`, 17 cases; its own three-collection fixture; `ALLOW_MUTATION`, `PLATFORM_TOKEN` and `MEMBER_TOKEN` for two of them) | [p11/01](../../specs/p11/01-report-engine.md) R2–R19, R24, R35–R39 |
| `tests/reports/engine-access.spec.ts` | Playwright `request` spec: `› P11.01 report access` (`forSlice('p11/01')`, 6 cases; the reader is `MEMBER_TOKEN`) | p11/01 R21, R28–R33 (a caller at an org node and one without `CREATE_REPORTS` are `org-tree`'s `reports.spec.ts`) |
| `tests/reports/reports.spec.ts` | Playwright `request` spec: `› P11.02 saved reports` (`forSlice('p11/02')`, 6 cases; `MEMBER_TOKEN` for three) | [p11/02](../../specs/p11/02-reports-and-sharing.md) K1, R1, R2, R5, R11, R19 |
| `tests/reports/sharing.spec.ts` | Playwright `request` spec: `› P11.02 report sharing` (`forSlice('p11/02')`, 12 cases; the reader or editor is `MEMBER_TOKEN`) | p11/02 K2, R4, R6, R9–R18, R25 (an org node and a caller at one are `org-tree`'s `reports.spec.ts`; a portal user is kn-core's `authz_it::reports`) |
| `tests/reports/runs.spec.ts` | Playwright `request` spec: `› P11.02 report runs` (`forSlice('p11/02')`, 4 cases; `MEMBER_TOKEN` for one) | p11/02 R7, R26–R28 |
| `tests/reports/drill.spec.ts` | Playwright `request` spec: `› P11.02 drill through` (`forSlice('p11/02')`, 2 cases) | p11/02 R30, R31 |
| `tests/reports/ask.spec.ts` | Playwright `request` spec: `› P11.03 ask` (`forSlice('p11/03')`, 14 cases; the model is `compose/llm-stand-in`, by `LLM_STAND_IN_ADMIN` and `PLATFORM_TOKEN`; `LLM_STAND_IN_URL` when the stack reaches it elsewhere; `MEMBER_TOKEN` for some) | [p11/03](../../specs/p11/03-ai.md) R13–R29 |
| `tests/reports/summary.spec.ts` | Playwright `request` spec: `› P11.03 summary` (`forSlice('p11/03')`, 6 cases; the same model) | p11/03 R30–R37 (a portal user, an assistant and staff acting as a person are kn-core's `authz_it::report_ai`) |
| `tests/reports/sources.spec.ts` | Playwright `request` spec: `› P11.03 report sources` (`forSlice('p11/03')`, 1 case; `MEMBER_TOKEN`) | p11/03 R3 |
| `tests/reports/drivers.spec.ts` | Playwright `request` spec: `› P11.03 what changed` (`forSlice('p11/03')`, 3 cases; `MEMBER_TOKEN` for one) | p11/03 R38–R40 |
| `tests/reports/versions.spec.ts` | Playwright `request` spec: `› P11.04 report versions` (`forSlice('p11/04')`, 4 cases; `MEMBER_TOKEN` for one) | [p11/04](../../specs/p11/04-builder.md) R2, R6, R7, R8 (a caller that is not the person is kn-core's `authz_it::report_ai`) |
| `tests/reports/files.spec.ts` | Playwright `request` spec: `› P11.05 report files` (`forSlice('p11/05')`, 7 cases; `MEMBER_TOKEN` for some, `PLATFORM_TOKEN` and the stand-in model for the summary) | [p11/05](../../specs/p11/05-paper-and-files.md) R8, R12–R19, R30 (the connected app and a deleted file are kn-core's `authz_it::reports::files`) |
| `tests/reports/schedules.spec.ts` | Playwright `request` spec: `› P11.06 report schedules` (`forSlice('p11/06')`, 6 cases; `MEMBER_TOKEN`) | [p11/06](../../specs/p11/06-delivery.md) R1–R3, R6, R7, R13, R28, R29, R32 (the clock, a budget and a failure are kn-core's `authz_it::reports::schedules`) |
| `tests/reports/places.spec.ts` | Playwright `request` spec: `› P11.07 reports in other places` (`forSlice('p11/07')`, 6 cases; `MEMBER_TOKEN`) | [p11/07](../../specs/p11/07-everywhere.md) R2, R5, R7, R22, R25, R26 |
| `tests/reports/copies.spec.ts` | Playwright `request` spec: `› P11.06 copies of a report` (`forSlice('p11/06')`, 4 cases; `MEMBER_TOKEN`, whom it moves to a profile of its own and back) | p11/06 R21–R25 |
| `tests/views/agent-views.spec.ts` | Playwright `request` spec: `› P8.10 agent views` (one user collection and `acc.<prefix>-…` views) | R1, R2, R6, R7, R8, R18's API case, K4, K5 (the delegated cases are `platform-modules`' `mcp-saved-views.spec.ts`; R4, R5 are kn-core's `authz_it::agent_views`) |
| `tests/export.spec.ts` | Playwright `request` spec: `› P8.26 export` (`forSlice('p8/26')`, 4 cases; written, not yet run on a stack) | R20–R23, R25 (CSV and JSON, Accept, parameters, formula cells, the cap, the audit event) |
| `tests/record-entries/entries.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 6 cases) | R1–R5, R8, R11 (create, fields, size, read shapes, immutables) |
| `tests/record-entries/opt-in.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 2 cases) | R9 |
| `tests/record-entries/quota.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 1 cases) | R7 (the per-record cap) |
| `tests/record-entries/rules.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 4 cases) | R10–R13 |
| `tests/record-entries/scope.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 4 cases) | R5, R6, R8, R10 |
| `tests/record-entries/my-tasks.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 4 cases) | R15, R17, Q9 |
| `tests/record-entries/agent.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 1 cases) | R16 (kn-mcp's catalog tests are the rest) |
| `tests/record-entries/notify.spec.ts` | Playwright `request` spec: `› P8.25` (`forSlice('p8/25')`, 2 cases) | R18, R19 |

The describe takes `forSlice('p8/09')` (tag `@p8-09`). R1's `list_records` case, R7's delegated caller
and R12's delegated case need kn-mcp and are in
[`../platform-modules/tests/mcp-operations.spec.ts`](../platform-modules/README.md); R5's
`plan_config` case is in `mcp-config.spec.ts` there; R18's browser cases are
[`../ui-runtime/tests/metric-source.spec.ts`](../ui-runtime/README.md).

Environment as for slice p2/03 above, and `MEMBER_TOKEN` (a Standard User) for the member cases.
`ALLOW_MUTATION=1` and the platform operator (`PLATFORM_TOKEN`) for `› more than max-dimensions is
METRIC_INVALID`, `› max-groups applies to the union of keys (AGGREGATE_TOO_LARGE)` and the second
half of `› drivers rank values by abs(delta) and keep drivers-top`, which lower tenant A's
`query.metrics.max-dimensions`, `query.aggregate.max-groups` or `query.metrics.drivers-top` and
remove the value after, and for the second half of `› a boolean is labelled from ui-messages in
users.locale`, which adds a `fr` text of `kn.value.true` and sets the member's `users.locale` to
`fr_FR`, then restores both. `› a member's view validation with a metric is answered permissively`
makes a user of its own profile (API_ACCESS and CUSTOMIZE_APPLICATION, no VIEW_SETUP) and calls as
it through a PAT the admin mints; the user is deactivated after. Tenant A needs the defaults of
`query.metrics.max-dimensions` (10) and `query.aggregate.max-groups` (1000), and the packaged `en`
texts of `kn.value.true`, `kn.value.false` and `kn.chart.empty-key`.

## View check gaps (slice p8/11)

Spec: [`specs/p8/11-view-check-gaps.md`](../../specs/p8/11-view-check-gaps.md) §6. Three
definitions the view check used to pass that the runtime could not draw: a `$source` path that
misses the result's shape, record blocks outside `kn.record-detail`, and an `aggregate` source's
`timeBucket` without a bounded range. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/view-check-gaps.spec.ts` | Playwright `request` spec: `› P8.11 view check gaps` (its own one-collection fixture) | R1 (validation), R3 (publish and validation) |

The describe takes `forSlice('p8/11')` (tag `@p8-11`). The `show_view` cases of R1–R3 are in
[`../platform-modules/tests/mcp-view.spec.ts`](../platform-modules/README.md). Environment as for
slice p2/03 above.

## View source names (slice p8/35)

Spec: [`specs/p8/35-view-composition-gaps.md`](../../specs/p8/35-view-composition-gaps.md) §6. A
view's query, record and aggregate sources read a collection whose name has a hyphen.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/view-source-names.spec.ts` | Playwright `request` spec: `› P8.35 view source names` (its own one-collection fixture) | R1 |

The describe takes `forSlice('p8/35')` (tag `@p8-35`). Environment as for slice p2/03 above.

## Conditional fields (slice p8/13)

Spec: [`specs/p8/13-conditional-fields.md`](../../specs/p8/13-conditional-fields.md) §6. A field's
`applicableWhen` (a BOOLEAN formula over its record): a field that does not apply must be empty, a
`required` field that applies must be given, both judged on the merged record when a write touches
the field or a field its condition reads. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/conditional-fields.spec.ts` | Playwright `request` spec: `› P8.13 conditional fields` (its own employee-shaped collections per case) | R1–R5, R7–R9, R12, R13, R15, R16, C3 |

The describe takes `forSlice('p8/13')` (tag `@p8-13`). Environment as for slice p2/03 above.
`› a caller who cannot read the condition's source cannot write the field` also needs
`MEMBER_TOKEN`: it hides one field from the member's profile through
`/api/profile-field-permissions` and removes the grant after. The form cases are
[`../ui/tests/end-user/conditional-fields.spec.ts`](../ui/README.md). That case grants the member's
own profile access to its collection (the fixture's grant is the admin's alone).

### P8/15 line grid

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/views/related-list-grid.spec.ts` | Playwright `request` spec: `› P8.15 related list grid props` (a quotes and a lines collection, `acc.<prefix>-…` views) | R1's black-box case (every other refusal is kn-core's `core_views::tests::related_list_edit_props_are_checked`) |

The describe takes `forSlice('p8/15')` (tag `@p8-15`). Not yet run against a stack.

**Run (2026-12-05, slice p8/13 built):** `KN_PHASE=8 KN_SLICES=p8/13 ALLOW_MUTATION=1` on a local
all-in-one test stack (`compose.yaml` + `compose/overlays/test.yaml`) built from the slice's branch,
`API_TOKEN` a tenant admin's session token (the fixture's object grant refuses a PAT) and
`MEMBER_TOKEN` a Standard User's PAT: 15 passed.

## Derived values (slice p8/16)

Spec: [`specs/p8/16-reactive-record-forms.md`](../../specs/p8/16-reactive-record-forms.md) §6. A
field's `derive` (an expression over the record, with named lookups through single-valued
references): derived at stage 6c on create and on an update that supplies a source, refused when
the caller sends a non-editable one, and read like any stored field. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/derived-values.spec.ts` | Playwright `request` spec: `› P8.16 derived values` (its own products and lines collections per case) | R1–R4, R6, R8–R11, R13, R14, R17, R18 |
| `tests/rollups.spec.ts` | `› a rollup over a formula field names the derived alternative` | C6 |

The describe and the rollup case take `forSlice('p8/16')` (tag `@p8-16`). Environment as for slice
p2/03 above. `› a caller who cannot read a source` also needs `MEMBER_TOKEN`: it hides the products'
`listPrice` from the member's profile through `/api/profile-field-permissions`, grants the
member's profile access to both collections, and removes the grants after. The form cases are
[`../ui/tests/end-user/derived-values.spec.ts`](../ui/README.md) and `record-form-saved.spec.ts`.

## Formulas over related records (slice p8/40)

Spec: [`specs/p8/40-field-binder.md`](../../specs/p8/40-field-binder.md) §2 H and §6. A formula or a
validation rule reads a field through to-one references (`account.region`): checked against the
target's definition at save, read with the caller's own access, never stored. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/formulas/related.spec.ts` | Playwright `request` spec: `› P8.40 formulas over related records` (its own accounts and deals collections per case) | R43, R44, R46–R51, R53 |

The describe takes `forSlice('p8/40')` (tag `@p8-40`). Environment as for slice p2/03 above; the
access cases also need `MEMBER_TOKEN`: they grant the member's profile access to the fixture's
collections, hide a field from it, and scope the accounts to their creator.

## View and field checks at plan (slice p8/17)

Spec: [`specs/p8/17-mcp-view-authoring.md`](../../specs/p8/17-mcp-view-authoring.md) §6. A config
plan (`POST /api/admin/config/plans`) runs the definition-only save checks of `ui-views` and
`fields` (beside p8/09's `metrics`) against the plan's end state; any problem refuses the plan with
`422`, one error per problem, each with the apply's code, `meta.item` and a pointer into the
request. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/config/ui-record-actions.spec.ts` | Playwright `request` spec: `› P8.23 ui-record-actions` (`forSlice('p8/23')`; P8.26's two `scope` cases are in it, written, not yet run on a stack) | P8.23 R11–R14, R17; P8.26 R8, R10 |
| `tests/config/plan-checks.spec.ts` | Playwright `request` spec: `› P8.17 view and field checks at plan` (its own one-collection fixture, `acc.p817-view-…` views) | K2, K3, R9, R10, R12, R13's non-delegated case, R14, C1 |

The describe takes `forSlice('p8/17')` (tag `@p8-17`). Environment as for slice p2/03 above;
`API_TOKEN` must be a session token: cases apply config deletes (a field, and the views they
wrote), which a PAT may not without `config.apply.destructive-by-pat`.
`› past config.plan.max-problems meta.truncated` lowers the platform setting
`config.plan.max-problems` to 10 and puts the old value back with `ALLOW_MUTATION=1` and
`PLATFORM_TOKEN`; without them it plans 201 problems against the default (200). The delegated
cases of R13 (K4) are kn-core's `authz_it::delegated`.

## Icons and value display (slice p8/14)

Spec: [`specs/p8/14-icons-value-display.md`](../../specs/p8/14-icons-value-display.md) §6. Icon
names are checked against the one icon set on every write (`iconUnknown` at the member's pointer);
a collection and a picklist value take an icon; a field takes a `display` (a value format, an
icon, a flag binding, rules as BOOLEAN formulas) and a list view a `columnDisplay`. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/value-display.spec.ts` | Playwright `request` spec: `› P8.14 icons and value display` (its own collection per case) | R2–R4, R10, R11, R14, R16–R18, R22, R24, C1 |

The describe takes `forSlice('p8/14')` (tag `@p8-14`). Environment as for slice p2/03 above. The
display cases are [`../ui/tests/end-user/value-display.spec.ts`](../ui/README.md).

## Push devices (slice p8/02)

Spec: [`specs/p8/02-renderer-apple.md`](../../specs/p8/02-renderer-apple.md) R52, C4. kn-notify's
device registry, `/api/notify/push-devices` (kn-protocol `openapi/notify/push.yaml`): a user's own
devices, the token never answered, a token of an app id moving to its new caller. Kelta Next only.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `tests/push-devices.spec.ts` | Playwright `request` spec: `› P8.02 push devices` | R52, C4 |

The describe takes `forSlice('p8/02')` (tag `@p8-02`). `› refuses a platform outside the catalog`
needs only `API_TOKEN`. The other three set the platform setting `native.apple.app-ids` to the
test app id `ACCTEST001.io.example.kn-acceptance` (`ALLOW_MUTATION=1`, `PLATFORM_TOKEN`), wait for
kn-notify's `ConfigChanged`, delete their devices and put the old value back; `› a token
re-registered moves to the new caller` and `› delete another user's device answers 404` need
`MEMBER_TOKEN`. The APNs send, the pruning and the key's secrecy are kn-notify units
(`push::apns::tests`).

## Cases ported from the retired `@contract` suites

kn-acceptance's former `@contract` cases of `/api/me`, the record API, validation, `include`, the
extended field types and tenant isolation, at the cutover commit (kn-dev spec
`specs/ops/acceptance-in-kn-dev.md` §4, §8), ported as plain Kelta Next cases: no tag, no
`E2E_STACK` branch, Kelta Next's shape only, on this suite's support code and environment (no new
variable). Source paths are kn-acceptance's.

| Source | Here |
|---|---|
| `api/tests/endpoints/apps-me.spec.ts › /api/me contract` (6 of 7) | `me.spec.ts › /api/me identity and permissions` (same titles). A member is `MEMBER_TOKEN`, not a user the case claims. Not ported: `› a platform admin holds MANAGE_TENANTS` |
| `api/tests/errors/validation.spec.ts` (13 of 17 `@contract`) | `validation.spec.ts › P1.03 record validation` (same titles, shortened). Not ported: `pattern`, `unique` on create, "a PATCH checks only the attributes in its body", "an attribute the collection does not define is ignored" |
| `api/tests/records/record-crud.spec.ts` (13 of 24) | `record-crud.spec.ts › P1.08 record CRUD` (same titles). Not ported: PUT partial, get by id with an ETag, a missing id, every field served, a null relationship, PATCH partial, PATCH and DELETE of a missing id, the error envelope, JSON media types, a non-JSON content type |
| `api/tests/user-collection-storage.spec.ts › each basic type round-trips through a record` | `record-crud.spec.ts › P1.08 record CRUD › each basic type round-trips through a record` |
| `api/tests/records/list-query.spec.ts` (20 of 24) | `list-query.spec.ts › P1.08 list query (Kelta Next)` (same titles). Not ported: the default order, sort and filter on an unknown field, `isnull` with 0 and booleans |
| `api/tests/records/include.spec.ts` (4) | `include.spec.ts › P2.03 record include` (`forSlice('p2/03')`): the first four cases; has-many by the inverse name `contacts`, not the child collection's name (spec p2/03 C1, C2) |
| `api/tests/extended-field-types.spec.ts` (10 of 11) | `field-type-records.spec.ts › P2.05 extended field types on a record`, `› P2.05 composite unique key on a record` (`forSlice('p2/05')`). Not ported: GEOLOCATION round-trip |
| `platform/tests/tenant-isolation.spec.ts › a list holds only the tenant's own records` | `records.spec.ts › P1.08 record routes (Kelta Next) › a list holds only the tenant's own records` (`TENANT_B_*`) |

Each ported case asserts what Kelta Next answered when the Phase 1 gate passed them
(`E2E_STACK=kelta-next`), except where the date shape is now exact: a `DATE` is `YYYY-MM-DD` (spec
p1/08 → Values), where the case used to compare its first ten characters.

## JSON:API conformance (slice p2/40)

`tests/jsonapi-conformance.spec.ts` (kn-dev spec p2/40 → Conformance suite) checks every API
operation kn-protocol's OpenAPI lists against JSON:API 1.1, without a case per route. Every case is
`forSlice('p2/40')`: it skips until the stack has built slice p2/40 and is a gate case at
`KN_PHASE=2`.

- **`support/jsonapi.ts`**: the checker. Pure functions over one answer (status, headers, body)
  that list every violation with the rule it breaks (`media-type`, `top-level`, `resource`,
  `fields-namespace`, `reserved-member`, `relationship`, `links`, `error-object`, `duplicate`,
  `linkage`, `sparse`, `member-name`).
- **`conformance/operations.json`**: kn-protocol's `generated/jsonapi-operations.json`
  (`scripts/jsonapi-lint.mjs`), copied unchanged from kn-protocol `main` at `03456df` (109
  operations). Copy it again whenever kn-protocol's `/api` operations change. An operation another
  Phase 2 slice adds is probed once that slice is built too; every other one once p2/40 is. The
  owner of each is `operationOwner` in `../support/operation-owners.mjs`: audit events p2/11,
  tiers and per-tenant settings p2/06, email messages p2/07, the UI manifest p2/09a, aggregates
  p2/03, tokens p2/01, config types p2/08, config audit p2/19, exports p2/20, plans,
  applies and approvals p2/31, the config state p2/37, packaged items, item resets and UI messages
  p2/41, search p2/32, saved list views p2/28, personal settings p2/23, menus p2/22, view
  validation and render p2/29, record history p2/30, user delivery work p2/17. A new operation
  takes its owner there in the same PR that copies the file.
- **Cases**: `the checker` (no stack: conforming documents pass, each fault fails with its rule);
  `every listed operation is probed` (each path parameter has a resolver, each implementation
  parameter has a character outside `a-z`); one case per served operation running C1–C6 and
  C9–C11 of the spec; C7 (`fields[TYPE]`), C8 (pagination links), C12 (`Location`, client ids),
  C13 (`include`, from p2/03).
- **Writes**: no probe writes. Every refusal the cases expect (`406`, `415`, `400` on a query
  parameter, `409` on a type or id) comes before the handler writes (spec rule 6), and the probes
  of a `DELETE` carry an unknown parameter, so they stop at the query check. The fixture (three
  user collections, three accounts, one member token and, when tenant A stores no setting value,
  `users.locale.default` at its default `en_US` at tenant scope) is removed at the end.
- **Environment**: as the rest of `acceptance/api` (`API_BASE_URL`, `API_TOKEN`, `MEMBER_TOKEN`,
  `PLATFORM_TOKEN`; `OIDC_ISSUER_BASE` for kn-identity's two routes).

```bash
KN_PHASE=2 KN_SLICES=p2/40 npx playwright test tests/jsonapi-conformance.spec.ts --grep "the checker"   # no stack
KN_PHASE=2 npx playwright test tests/jsonapi-conformance.spec.ts                                         # a stack with p2/40
```

### Slice p2/15 (spec approved)

`tests/list-views.spec.ts` and one case of `tests/picklists.spec.ts` are kn-dev spec p8/36's (`forSlice('p8/36')`): the split mode
needs no field, and a picklist sorts by option order.

`tests/picklists.spec.ts` adds nine black-box cases gated with `forSlice('p2/15')`.
Typecheck/list validation only; not run against an implemented stack. Member/isolation case
requires MEMBER_TOKEN and TENANT_B credentials. Craig approved the spec on 2026-11-02; implementation is pending.

### Slice p2/16 (draft)

Ten HTTP cases in `tests/formulas.spec.ts` use `forSlice('p2/16')`. Typecheck and test
discovery are extraction checks; no deployed implementation pass is claimed. The permission
case needs MEMBER_TOKEN and TENANT_B credentials. Native and shipped WASM conformance
vectors remain implementation checks, not satisfied by the historical spike.

### Slice p2/11 technical-review draft

The 20 API audit cases remain proposed requirements, not deployed evidence: 15 from the first
draft and 5 from the review of PR 221 (spoofed client address, password change, tenant lifecycle,
paired platform row, flood isolation). On a disposable
stack, prepare the actual platform settings `identity.audit.coalesce-seconds=10` and
`edge.audit.coalesce-seconds=10` through the ordinary settings API, then restart the candidate
producers so their normal initial settings/follower readiness barrier loads those values.
Keep these values fixed for this suite. Do not replace the startup barrier with a sleep or
change production defaults merely for a test. The suite verifies effective values and each
actual first event's10s deadline; wrong/stale policy fails. Restoring the fixture's saved values
belongs in the preparation wrapper's unconditional cleanup, including preparation/startup failure.
The wrapper is still implementation work; no prepared/running11 stack is claimed here.

Run `npx playwright test tests/audit-events.spec.ts` with11 selected and the standard tenant,
member, second-tenant, platform and issuer fixtures. All are required once selected. Negative
coalescing evidence uses committed first/closed-window phases (including zero-repeat summaries),
exhausts pagination and accounts for both attempts across source replicas. It does not infer
absence from a2s/3s sleep. Protocol additions and all listed fault tests await review/build.

Positive collection/record fixture setup waits up to five seconds after each metadata write
for an authenticated GET of its exact owned definition (collection and field UUIDs/names).
Only this setup barrier polls transient 403/404/503; it never retries writes or grants access.
Raw write helpers and `wait=false` keep immediate-visibility assertions unchanged.

## Slice p2/21 executable specification

`tests/field-protection.spec.ts` holds the cases gated with `forSlice('p2/21')`, from
[the spec](../../specs/p2/21-field-protection.md). They passed on a local all-in-one stack with
`kn` patched to the kn-core branch; no gate run is implied.
