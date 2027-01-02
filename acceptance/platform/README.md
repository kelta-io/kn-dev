# acceptance/platform/ — Kelta Next platform services, black-box

Playwright specs for Kelta Next's platform services. Kelta Next only. The first specs are slice
p1/05's: the transactional outbox, the config broadcast and record-change events; slice p1/04's settings specs follow (see Settings), then slice p1/06's
provisioning probe (see Tenancy), slice p1/07's user-table and reconcile probes (see
Collections and fields), slice p1/08's cascade events (see Records), slice p1/09a's bootstrap
and startup scripts (see Identity), slice p1/09b's forced-change script and the test stack's
first-access and refresh-client steps (see Identity sessions)
and slice p1/10's edge lifecycle script (see Edge). Spec:
[`kn-dev/specs/p1/05-outbox-events.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/05-outbox-events.md).

None of slice 05's inventory rows is `contract: true` (spec Q32). The specs write over HTTP and
read the resulting messages straight from NATS JetStream with ordered consumers. The streams,
subjects and the `Kelta-Outbox-Seq` header they read are internal (spec Q32); the specs read them
because they are what this slice delivers. The realtime record-change events clients receive are
`tests/realtime.spec.ts`'s (slice p2/02), not these. The specs never publish to NATS and leave no
durable consumer behind.

**Phase 1 gate (2026-11-02): passed.** Every gate case of this folder passed twice in a row on
each topology it runs on (kn-dev `gate.yml` run 41391314036, kn-acceptance `80171bb`);
[`../gate/p1.yaml`](../gate/p1.yaml) lists the excluded cases with their reasons. The dated
**Status** notes below record the runs before the gate.

**Status (2026-11-01):** `tests/streams.spec.ts` passes on a NATS provisioned by `kn-core
migrate` (2 passed, 1 skipped until a later phase) and fails on an unprovisioned one. The rest of
the folder ran once on kn-dev's all-in-one test stack behind the real edge (Edge section below,
"The rest of this folder"); the Phase 1 gate (`acceptance/gate/p1.yaml`, kn-dev spec p1/12) runs it on
both topologies. With `KN_SLICES` set and without a slice a case needs, it
skips with "runs when … lands".

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/events.ts` | shared environment, slice gating, HTTP, NATS, envelope checks and fault commands | — |
| `support/slices.ts` | a later phase's slice gating for any spec: `forSlice('p2/02')` (the `@p2-02` tag and the skip until built), `sliceBuilt` (../gate/README.md → Later-phase cases) | — |
| `tests/record-events.spec.ts` | Playwright `request` spec + NATS reader | R1–R11, R27, R28; C4, C7, C8, C9, C10 (slim half) |
| `tests/lost-event.spec.ts` | Playwright `request` spec + NATS reader + fault commands | R26; C1, C2, C3, C5; the search part of the lost-event check (Q18) |
| `tests/streams.spec.ts` | NATS stream reads only | R13, R14; C15, C21 |
| `tests/config-events.spec.ts` | Playwright `request` spec + NATS reader | C16 |
| `tests/cascade-events.spec.ts` | Playwright `request` spec + NATS reader; slice p1/08 (see Records) | spec 08 C22 |

Cases, by name (the name is what Playwright reports as passed, failed or skipped):

| Spec › case | Rows | Runs when |
|---|---|---|
| `record-events.spec.ts › create publishes one record.created event` | R1, R3, R4, R5, R9, R11 | 08 lands |
| `record-events.spec.ts › update publishes one record.updated event` | R1, R6 | 08 lands |
| `record-events.spec.ts › delete publishes one record.deleted event` | R1, R7 | 08 lands |
| `record-events.spec.ts › refused writes publish nothing` | R2, R8 | 08 lands |
| `record-events.spec.ts › sequential updates arrive in order` | R28 | 08 lands |
| `record-events.spec.ts › an oversized record publishes a slim event` | R10, C10 (slim half) | 08 lands; `LARGE_EVENT=1` |
| `record-events.spec.ts › another tenant's filter sees none of these events` | R27 | 08 lands; tenant B |
| `record-events.spec.ts › userId is the acting user` | C7 | 08 lands; `SECOND_TOKEN` |
| `record-events.spec.ts › correlationId is set` | C8 | 08 lands |
| `record-events.spec.ts › eventId is a UUIDv7` | C9 | 08 lands |
| `record-events.spec.ts › Kelta-Outbox-Seq increases per record` | C4 | 08 lands |
| `lost-event.spec.ts › every committed write publishes exactly one event` | R26, C2, C5 | 08 lands |
| `lost-event.spec.ts › no event is lost or invented when a writer is killed` | C1 | 08 lands; `KILL_CMD`, `RECOVER_CMD` |
| `lost-event.spec.ts › writes during a NATS outage keep their events` | C3 | 08 lands; `NATS_KILL_CMD`, `NATS_RECOVER_CMD` |
| `lost-event.spec.ts › the search index sees every committed create` | none (Q18) | slice p2/32 (`@p2-32`); `SEARCH_CHECK=1` |
| `search-isolation.spec.ts › a tenant never finds another tenant's record` | spec p2/32 R14 | slice p2/32 (`@p2-32`); `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` |
| `streams.spec.ts › KELTA_RECORDS keeps its subjects, retention and duplicate window` | R13 | 05 (migrate provisions the stream) |
| `streams.spec.ts › the other kept streams keep their names, subjects and retention` | R14 | `KN_PHASE` 3 (`KELTA_EVENTS`; `KELTA_TRIGGERS` is dropped by spec p3/09 C4) and 6 (availability, video session) |
| `streams.spec.ts › KN_CONFIG and KN_INVAL replace KELTA_CONFIG` | C15, C21 | 05 |
| `config-events.spec.ts › creating a collection publishes one kn.config event with ids only` | C16 | 03 / 07 land |
| `config-events.spec.ts › adding a field publishes one kn.config event naming its collection` | C16 | 03 / 07 land |
| `config-events.spec.ts › a refused config write publishes nothing` | C16 | 03 / 07 land |
| `cascade-events.spec.ts › a parent delete publishes one event per cascaded child` | spec 08 C22 | 05 / 07 / 08 land |
| `cascade-events.spec.ts › a cleared lookup publishes record.updated` | spec 08 C22 | 05 / 07 / 08 land |
| `cascade-events.spec.ts › a lookup to a cascaded child is cleared with an event` | spec 08 C22 | 05 / 07 / 08 land |

Two §6 rows named black-box drafts of kn-dev's `acceptance-drafts/` (retired 2026-12-08; in history at
`50de55f98`): R22 is `p1-03/kn/platform/config-broadcast.sh` and this folder's `settings-propagation.sh` (slice 04, below), and R24 is the Phase 3 flow slice's `flows/publish-event.spec.ts`. Every other row of §6
is a kn-sdk-rust or kn-core test and is not repeated here: R12, R15–R21, R23, R25, C6, C11–C14,
C17–C20, C22–C27, and the internal halves of the rows above.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/platform/`; kn-dev's `extract_acceptance.py` reads this
table as `kn-dev:acceptance/platform/<test>`; a probe script is one entry for all its cases (`PASS`
lines), and the Phase 1 parity report (kn-dev spec p1/12) maps each gate case to the rows of its
file. Slice p1/05's specs, by spec 05 §6: `streams.spec.ts` checks the streams every consumer
subscribes to, which `kn-core migrate` provisions (R13, `KELTA_RECORDS`; R14; C15; C21,
`KN_CONFIG`). The settings specs and the probes follow, by the §6 of slices p1/03, 04, 06, 07,
09a, 09b and 10. `identity-first-access.sh` and `identity-refresh-client.sh` are setup steps with
no cases, so they have no row.

| Test | Inventory rows |
|---|---|
| `tests/record-events.spec.ts` | `core.events.record-change-events` |
| `tests/field-protection-events.spec.ts` | `core.authz.field-encryption`, `core.authz.server-only-fields` |
| `tests/lost-event.spec.ts` | `core.events.record-change-events` |
| `tests/streams.spec.ts` | `core.events.record-change-events`, `core.events.config-broadcast`, `core.events.subscription-infra` |
| `tests/config-events.spec.ts` | `core.events.config-broadcast` |
| `tests/search-isolation.spec.ts` | `core.search.full-text` |
| `tests/cascade-events.spec.ts` | `core.query.record-crud` |
| `tests/settings-api.spec.ts` | `core.settings.tenant-settings`, `core.settings.platform-properties` |
| `tests/tenant-settings.spec.ts` | `core.settings.tenant-settings`, `core.tenancy.tenants` |
| `tests/tier-precedence.spec.ts` | `core.tenancy.governor-limits`, `core.settings.platform-properties` |
| `tests/tiers.spec.ts` | `core.tenancy.governor-limits` |
| `tests/tenant-values.spec.ts` | `core.tenancy.governor-limits`, `core.settings.tenant-settings` |
| `tests/quotas.spec.ts` | `core.tenancy.governor-limits` |
| `tests/rate-limits.spec.ts` | `edge.rate-limiting`, `core.tenancy.governor-limits` |
| `tests/realtime.spec.ts` | `edge.realtime`, `core.storage.rls` |
| `tests/email.spec.ts` | `notify.email-send`, `notify.email-templates` |
| `settings-propagation.sh` | `core.settings.tenant-settings`, `core.events.config-broadcast` |
| `package-rows.sh` | `core.metadata.system-collections-package`, `core.metadata.field-types`, `core.storage.migrate-job` |
| `provisioning.sh` | `core.tenancy.tenants` |
| `user-tables.sh` | `core.storage.physical-ddl`, `core.storage.rls`, `core.metadata.field-types`, `core.metadata.relationships` |
| `reconcile.sh` | `core.storage.physical-ddl`, `core.storage.migrate-job` |
| `identity-bootstrap.sh` | `identity.bootstrap-admin`, `identity.password-login` |
| `identity-startup.sh` | `identity.oidc-provider`, `identity.direct-login` |
| `identity-sessions.sh` | `identity.password-change` |
| `edge-lifecycle.sh` | `platform-ops.health-shutdown`, `edge.routing` |

## SQL probes (slice p1/03 onward)

Some behavior has no HTTP surface: system definition rows, provenance and install state live
in the database. Those cases are bash + psql probes run as a Postgres superuser, one `PASS`,
`FAIL` or `SKIP` line per case; a script exits non-zero only when a case failed.

| File | Kind | Spec rows |
|---|---|---|
| `lib.sh` | sourced helpers: connections, catalog discovery, fixture tenants (`plant_tenant`, removed on exit with every row that names them), output | — |
| `package-rows.sh` | bash + psql + jq; with `MIGRATE_CMD` it plants a bare tenant, runs migrate twice and reads its JSON-lines report | p1/03 R2, R21, R22, C1, C4, C5, C20, C30 |

**Status (2026-11-01):** `package-rows.sh` passes on kn-dev's dev stack (all-in-one `kn` on
kn-core `v0.6.0`, migrated up from `v0.5.0`): 12 passed, twice in a row, fixtures removed.
`setting-values` is checked since slice p1/04 shipped its table, and the fixture tenant's
edition is the first `tier` code. Spec:
[`kn-dev/specs/p1/03-kernel-metadata.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/03-kernel-metadata.md).

| Case | Row |
|---|---|
| `the migrate report names each tenant` | C30 |
| `each tenant has one active definition row per served system collection`, `field rows follow the projection`, `indexed means unique or reference`, `constraints keys are the known six` | R21 |
| `audit field rows come first` | R2 |
| `system field types are catalog keys` | C5 |
| `kernel and package rows exist after migrate` | C1 |
| `core records have provenance rows` | C20 |
| `a second migrate keeps every id` | R22 |
| `a second migrate writes nothing` | C4 |
| `a second migrate reports nothing` | C30 |

Environment: `PGHOST`, `PGPORT` (default 5432), `PGDATABASE`, `ADMIN_USER`, `ADMIN_PASSWORD`
(a superuser; the probes connect to Postgres directly, never through PgBouncer); optional
`MIGRATE_CMD` (runs one migrate to completion; without it the migrate cases skip and the row
cases check the tenants the stack has), `MIGRATE_TIMEOUT`, `TENANT_STATUS` (default `ACTIVE`),
`TENANT_EDITION` (default `acc`, used while there is no `tier` table), `PACKAGE_COLLECTIONS`,
`CORE_PROFILES` (see the script header). `MIGRATE_CMD` must keep migrate's stdout and stderr
apart (`-T`, no TTY): stdout is the report, logs are on stderr. Needs bash 3.2+, psql 15+, jq.

On kn-dev's dev stack, from the host (the migrate one-shot service is `kn-migrate`):

```bash
export PGHOST=127.0.0.1 PGPORT=5432 PGDATABASE=kelta_next ADMIN_USER=postgres ADMIN_PASSWORD=postgres
export MIGRATE_CMD="docker compose -p kelta-next -f <kn-dev>/compose.yaml run --rm --no-deps -T kn-migrate"
./package-rows.sh
```

Run it once per topology (split `kn-core migrate`, all-in-one `kn migrate`).

## Settings (slice p1/04)

Spec: [`kn-dev/specs/p1/04-settings.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/04-settings.md).
Kelta Next only: settings, governor limits and the tenants admin API are outside the external
contract (spec Q15).

**Status (2026-11-01):** slice 04 is built (kn-core `v0.6.0`): the tables, the seeded
definitions and tiers, the write paths, the broadcast and `/internal/settings/layers`. Its public
routes (`/api/me/settings`, `/api/admin/settings`) are built but mounted by slice 06, which
resolves the caller and decides the platform-admin grant (spec Q23); callers sign in through 09a
and reach core through the edge (10); generic CRUD on `setting-values` is 08's. So every case here
skips with "runs when 04 / 06 / 08 / 09a / 10 land" until `KN_SLICES` lists them; none has run.
Meanwhile kn-core's `settings::it` tests check the same rules in-process (the `api_*` tests
serve the routes with a test caller source).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/settings.ts` | callers, preconditions, the slice gate (`SETTINGS_SLICES`), helpers, the seeded definitions | — |
| `tests/settings-api.spec.ts` | Playwright `request` spec | R1–R4, R6, R7, R9, R10, R12, R13, C2–C6, C8, C13, C14, C18–C20 |
| `tests/tenant-settings.spec.ts` | Playwright `request` spec | R2, R3, R4, C7 |
| `support/quotas.ts` | the core quotas and their tier values, `meta.usage`, the platform admin's tenant routes, tiers (spec p2/06) | — |
| `tests/tier-precedence.spec.ts` | Playwright `request` spec, slice p2/06 (spec p2/06 carries spec 04's R2, R5–R7, R9) | p2/06 R1–R3, R9–R11, R14, C2, C7, C14 |
| `tests/tiers.spec.ts` | Playwright `request` spec, slice p2/06 | p2/06 R3, R9, C9 |
| `tests/tenant-values.spec.ts` | Playwright `request` spec, slice p2/06 | p2/06 C8 |
| `tests/quotas.spec.ts` | Playwright `request` spec, slice p2/06 | p2/06 R4, R5, R12, C1, C12 |
| `settings-propagation.sh` | bash + curl + jq | R8, R9, C10, C16 |

Every case also waits for slices 04, 06, 08, 09a and 10. "Also waits" names what else a case
needs; without it the case skips with that reason. A case that waits for a later phase's slice
(`p2/05`, …) takes `forSlice('p2/05')` (`support/slices.ts`): it is tagged `@p2-05`, skips with "runs
when p2/05 lands" until the stack has the slice, and is out of the Phase 1 gate by rule
(`../gate/README.md` → Later-phase cases).

| File › case | Rows | Also waits |
|---|---|---|
| `settings-api.spec.ts › a tenant value round-trips with its JSON type` | R1 | |
| `› member cannot write a tenant value` | R2, C5 | |
| `› permission is checked before the body` | R2 | |
| `› anonymous settings read is 401` | R3 | |
| `› a value in one tenant is invisible in another` | R4 | `TENANT_B_*` |
| `› unknown tier code is 400` | R6 | `PLATFORM_TOKEN` |
| `› precedence chain user to default` | R7, C2 | `PLATFORM_TOKEN`, `ALLOW_MUTATION`; the user and profile steps need `KN_PROFILE_USER_VALUES` (spec p2/23) |
| `› a write answers the stored value` | R9 | |
| `› seeded defaults` | R10 | platform-exposure keys: `PLATFORM_TOKEN` |
| `› map settings are client settings` | R12, C18 | slice p2/05 (`@p2-05`) |
| `› P2.13 edge and identity settings › each new setting has its definition and default`, `› max-request-bytes is 2048–4096, default 4096` | spec p2/13 R1, R6–R8 | slice p2/13 (`@p2-13`); `PLATFORM_TOKEN` |
| `› P2.13 edge and identity settings › the new settings refuse values outside their schema` | spec p2/13 R6–R8 | slice p2/13 (`@p2-13`); `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› portal user cannot read admin settings` | R13 | slice p2/25 (`@p2-25`), `PORTAL_TOKEN` |
| `› unknown key is 404` | C3 | |
| `› schema violation is 400 with pointer and constraint` | C3 | |
| `› scope not allowed is 400 SCOPE_NOT_ALLOWED` | C4 | |
| `› tenant admin cannot write a protected value` | C5 | |
| `› tenant admin cannot write the platform value` | C5 | |
| `› member edits own user value` | C5 | slice p2/23 (`@p2-23`), `KN_PROFILE_USER_VALUES`; `/api/me/setting-values` |
| `› me lists client settings only` | C6 | |
| `› me hides admin keys as 404` | C6 | |
| `› admin read shows source and chain` | C6 | |
| `› no definition is secret or restart-required` | C8 | platform-exposure definitions: `PLATFORM_TOKEN` |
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
| `tier-precedence.spec.ts › a tenant's quotas resolve from its tier` | p2/06 R1, R10 | slice p2/06 (`@p2-06`), `PLATFORM_TOKEN` |
| `› a tenant value wins over the tier value key by key` | p2/06 R1, R11 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a tier change moves the tenant's limits` | p2/06 R2, R11, R14, C7 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› UNLIMITED has no limits` | p2/06 C2 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› an unknown edition is 400 enum` | p2/06 C7 | p2/06, `PLATFORM_TOKEN` |
| `› a tenant admin cannot write its own quota` | p2/06 R3, R9, C14 | p2/06 |
| `tiers.spec.ts › only a platform admin reaches tiers` | p2/06 R3, R9 | p2/06; the list half: `PLATFORM_TOKEN` |
| `› a tier is created, renamed and deleted` | p2/06 C9 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› a duplicate or malformed code is refused` | p2/06 C9 | p2/06, `PLATFORM_TOKEN` |
| `› a tier in use cannot be deleted` | p2/06 C9, Q3 | p2/06, `PLATFORM_TOKEN` |
| `› a new tier's values apply to its tenants` | p2/06 C9 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `tenant-values.spec.ts › only a platform admin reaches another tenant's settings` | p2/06 C8 | p2/06, `TENANT_B_*` |
| `› a platform admin sets, changes and removes another tenant's protected value` | p2/06 C8 | p2/06, `PLATFORM_TOKEN`, `ALLOW_MUTATION` |
| `› the write lands in the target tenant only` | p2/06 C8 | p2/06, `PLATFORM_TOKEN`, `TENANT_B_*`, `ALLOW_MUTATION` |
| `› the nested routes take scope tenant only` | p2/06 C8 | p2/06, `PLATFORM_TOKEN` |
| `› an unknown tenant is 404` | p2/06 C8 | p2/06, `PLATFORM_TOKEN` |
| `quotas.spec.ts › the core quotas are protected settings with a counter` | p2/06 C1 | p2/06 |
| `› quota settings carry their usage` | p2/06 R5, D3 | p2/06 |
| `› a member cannot read quotas` | p2/06 R4 | p2/06 |
| `› request concurrency is a protected tenancy setting` | p2/06 R12, C12 | p2/06 |
| `settings-propagation.sh › writes are visible on the writing replica at once` | R9 | |
| `› every replica sees the write within the budget` | R8, C10, C16 | two replicas |
| `› every replica sees the delete within the budget` | C10 | two replicas |

Every other row of spec 04 §6 is a kn-core or kn-sdk-rust test (precedence internals, the cache
rule, the stale-fill guard, the backstop, the latency budgets, the definition checks, the
storage isolation, the outbox rows) and is not repeated here.

### Callers

| Variable | Who | Why |
|---|---|---|
| `API_BASE_URL` | tenant A's base URL through the edge (`<edge>/<tenant A slug>`) | every HTTP case |
| `ADMIN_TOKEN` | a tenant A user with the System Administrator profile, without the platform-admin grant (the suite checks first and stops if it has it) | `VIEW_SETUP`, `CUSTOMIZE_APPLICATION`, `MANAGE_USERS` |
| `MEMBER_TOKEN` | a tenant A user with the Standard User profile | R2's caller without the permission |
| `PLATFORM_TOKEN` (+ `PLATFORM_BASE_URL`, default `API_BASE_URL`) | a principal with the platform-admin grant (slice 06 decides who holds it) | platform and tier values, platform-exposure settings |
| `PORTAL_TOKEN` | a tenant A portal user | R13 |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | R4's cross-tenant cases |
| `API_TOKEN`, `POD_URLS` | the tenant A admin, and each all-in-one `kn` replica's own base URL (with tenant A's slug) | `settings-propagation.sh` only |
| `ALLOW_MUTATION` | `1` on a throwaway stack | writes platform and tier values of `query.page-size.default`, which every tenant sees; each case puts back what it changed |
| `KN_PROFILE_USER_VALUES`, `MEMBER_USER_ID`, `MEMBER_PROFILE_ID` | on a platform with profile and user values (spec p2/23) | the user and profile steps |

A read after a write may reach another replica through the edge: such reads retry for up to
`SETTLE_MS`. `settings-propagation.sh` addresses each replica's own public listener with the same
`Authorization: Bearer` token a client sends through the edge; there is no replica-private header
and no back door. It prints one `PASS`, `FAIL` or `SKIP` line per case and exits non-zero only
when a case failed.

`settings-propagation.sh` runs on the all-in-one topology only (kn-dev spec p1/12, X1): each `kn`
replica runs its own edge in front of its own core, so a client's token is accepted on each
replica's listener. In the split topology a `kn-core` replica accepts only the edge's signed
`Kn-Assertion` and refuses a bearer token sent straight to it, and the one edge in front of the
core replicas does not say which replica served a read; there every gate case runs against two
core replicas instead. A `401` on the first read says `POD_URLS` names split core replicas.

**Status (2026-11-01):** ran once on kn-dev's all-in-one test stack behind the real edge, with
one replica (Edge section below, "The rest of this folder"). The Phase 1 gate (`acceptance/gate/p1.yaml`,
kn-dev spec p1/12) runs the specs on both topologies and `settings-propagation.sh` on the
all-in-one stack's two `kn` replicas.

```bash
export API_BASE_URL=http://kn-edge:8080/<tenant A slug> ADMIN_TOKEN=<…> MEMBER_TOKEN=<…>
export PLATFORM_TOKEN=<…> PORTAL_TOKEN=<…> TENANT_B_BASE_URL=<…> TENANT_B_TOKEN=<…>   # optional
npx playwright test tests/settings-api.spec.ts tests/tenant-settings.spec.ts
ALLOW_MUTATION=1 npx playwright test tests/settings-api.spec.ts                 # throwaway stack only
KN_PHASE=2 KN_SLICES=p2/06 npx playwright test tests/tier-precedence.spec.ts tests/tiers.spec.ts tests/tenant-values.spec.ts tests/quotas.spec.ts   # once slice p2/06 is built
POD_URLS=http://<kn replica 1>:8080/<slug>,http://<kn replica 2>:8080/<slug> API_TOKEN=<…> ./settings-propagation.sh   # all-in-one
```

Limits: no case reads the database or NATS (C9 and C22 are kn-core's integration tests); no
Phase 1 setting has an edge or identity effect a client can see, so C10/C21 propagation to those
services is `kn_settings::client::*`; Phase 1 seeds no tenant-scope boolean, array or object
setting, so R1's round trip covers numbers and strings. The governor-limits endpoints are gone
(spec p2/06 C7): the p2/06 cases read limits and usage through the settings API, change a
tenant's edition through the platform tenant API, and write tenant A's quotas as the platform
admin under `/api/admin/tenants/{id}/…`; spec 04 R11's `aiEnabled` case moved to kn-ai (Phase 5).

## Tenancy (slice p1/06)

Spec: [`kn-dev/specs/p1/06-tenants-users-me.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/06-tenants-users-me.md).
Kelta Next only. The HTTP side of tenants, users and `/api/me` is the
[`../api/`](../api/README.md) suite; this folder holds the database side of provisioning.

**Status (2026-11-01):** `provisioning.sh` ran once on kn-dev's all-in-one test stack behind the
real edge, 7 passed (Edge section below, "The rest of this folder"); the Phase 1 gate
(`acceptance/gate/p1.yaml`, kn-dev spec p1/12) runs it on both topologies. It creates a tenant
through the platform tenant API, so it needs that API through the edge (slice 10) and a platform
admin's token (09a's bootstrap admin) on top of slice 06: with `KN_SLICES` set and without one of
them, every case prints `SKIP` "runs when 06 / 09a / 10 land". kn-core's provision tests check the
same rows in-process.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `provisioning.sh` | bash + curl + jq + psql, sources `lib.sh` | R3, R4, C1, C7, C8, C17, C26 |
| Case | Rows | Also waits |
|---|---|---|
| `a created tenant is ACTIVE with its data schema name` | R3, C7 | |
| `a created tenant has the current core package` | R3 | |
| `a created tenant has one admin on the admin profile` | R4, C8 | |
| `provisioning stamps no actor in the new tenant` | C26 | |
| `profile grants are installed read-only` | C17 | |
| `a failed create leaves nothing` | C1 | |
| `tenancy.admin-profile refuses a name that is not a core profile` | C8 | `ALLOW_MUTATION=1` |

Environment: `lib.sh`'s connection variables (`PROBE_PASSWORD` is not needed), plus
`PLATFORM_BASE_URL` (`<edge>/<slug of a tenant the platform admin belongs to>`),
`PLATFORM_TOKEN` (a platform admin, spec C10), and optional `ALLOW_MUTATION`, `KN_SLICES` and
`KN_PHASE`. The created tenant is set `DECOMMISSIONED` on exit; its row stays (spec 02 Q11). The
admin profile's name comes from `GET /api/admin/settings/tenancy.admin-profile`, with the seeded
`System Administrator` as the fallback.

```bash
export PGHOST=127.0.0.1 PGDATABASE=kelta_next ADMIN_USER=postgres ADMIN_PASSWORD=postgres
export PLATFORM_BASE_URL=http://<kn edge>/<platform admin's tenant slug> PLATFORM_TOKEN=<platform admin token>
./provisioning.sh
ALLOW_MUTATION=1 ./provisioning.sh   # throwaway stack only
```

## Collections and fields (slice p1/07)

Spec: [`kn-dev/specs/p1/07-collections-fields.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/07-collections-fields.md)
(Storage contract, Reconcile contract). Kelta Next only. The HTTP side of
collections and fields is the [`../api/`](../api/README.md#collections-and-fields-slice-p107)
suite; this folder holds the database side: the shape of a user table and the migrate step that
reconciles every tenant's user tables to their definitions.

**Status (2026-11-01):** both scripts ran once on kn-dev's all-in-one test stack behind the real
edge, `user-tables.sh` 10 passed and `reconcile.sh` 5 (Edge section below, "The rest of this
folder"); the Phase 1 gate (`acceptance/gate/p1.yaml`, kn-dev spec p1/12) runs them on both topologies.
Both define their collections through the wizard API with a tenant admin's token through the
edge, so they need slices 06, 07, 08, 09a and 10: with `KN_SLICES` set and without one of them,
every case prints `SKIP` "runs when 06 / 07 / 08 / 09a / 10 land". Before landing, both ran green
against a stand-in (a mock HTTP client and migrate on PostgreSQL 15, tables built as kn-db renders
them), which checks the catalog queries and the report parsing, not kn-core. kn-core's storage
and reconcile tests check the same rules in-process (slice 07's build, kelta-io/kn-core#10).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `user-tables.sh` | bash + curl + jq + psql, sources `lib.sh` | R14, R16, R17, C1, C3–C6, C17 (Storage contract) |
| `reconcile.sh` | bash + curl + jq + psql + `MIGRATE_CMD`, sources `lib.sh` | R24, R25, C21 (Reconcile contract) |
| Case | Rows |
|---|---|
| `user-tables.sh › data schema is t_ and the tenant id` | C3 |
| `› system columns and keys`, `› RLS is forced with one tenant_isolation policy`, `› owned by kn_platform, DML only for the app role` | C4 |
| `› field columns have their storage type` | R14 |
| `› field columns are nullable with no default` | C5 |
| `› column names are stored snake_case` | C6 |
| `› every field row has its column` | C1 |
| `› reference keys are composite with SET NULL or CASCADE` | R16, R17 |
| `› unique and reference indexes` | C17 |
| `› the tenant id is pinned by a CHECK, not a foreign key` (from slice p2/12; the reference case then expects no `fk_<t>_tenant`) | spec p2/12 R1, R2 |
| `reconcile.sh › a second migrate creates nothing`, `› the report lines are well formed` | R24, C21 |
| `› a missing column is recreated` | R25 |
| `› an orphan is reported and kept`, `› a type mismatch fails migrate` | C21 |

`user-tables.sh` defines two collections (every Phase 1 type, a unique field, a LOOKUP and a
MASTER_DETAIL) and reads the catalog; it expects the object names of the Storage contract, item 9
(`pk_<t>`, `tk_<t>`, `fk_<t>_tenant` before slice p2/12 and `ck_<t>_tenant` from it, `fk_<t>_<c>`, `ix_<t>_<c>`,
`uq_<t>_<c>`, policy `tenant_isolation`), for short names only: the hashed form of a long name is kn-core's unit test.
`reconcile.sh` defines one collection, then damages its table as the superuser (drops a column,
adds an orphan column and table, changes a column's type), runs migrate after each change and
reads the step's report lines (`"step": "reconcile-collection-tables"`): the item lines' `object`
kinds and actions, `collection` on every line but an orphaned table's and the schema's, `detail`
on `FAILED` only, and one summary with the `CREATE`, `ORPHANED` and `FAILED` counts and the
tenant counts. It repairs what it damaged; run it only against a stack of its own, since it makes
migrate fail on purpose once. Both delete their collections on exit.

Environment: `lib.sh`'s connection variables (`PROBE_PASSWORD` is not needed), plus
`API_BASE_URL` (`<edge>/<tenant A slug>`), `API_TOKEN` (a tenant A admin), `APP_ROLE` (the app
role's name, `user-tables.sh`), `MIGRATE_CMD` (`reconcile.sh`; without it every case skips) and
optional `MIGRATE_TIMEOUT` (default 300), `CURL_TIMEOUT` (default 30), `KN_SLICES` and `KN_PHASE`.

```bash
export PGHOST=127.0.0.1 PGDATABASE=kelta_next ADMIN_USER=postgres ADMIN_PASSWORD=postgres
export API_BASE_URL=http://<kn edge>/<tenant A slug> API_TOKEN=<tenant A admin token>
APP_ROLE=kn_app ./user-tables.sh
MIGRATE_CMD="docker compose -p kelta-next -f <kn-dev>/compose.yaml run --rm --no-deps -T kn-migrate" ./reconcile.sh
```

## Records (slice p1/08)

Spec: [`kn-dev/specs/p1/08-record-crud.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/08-record-crud.md)
(reviewed 2026-11-01), C22 and Q12 (which decides spec 07 Q12). Kelta Next only. The record API's
other suite is [`../api/`](../api/README.md#records-slice-p108), which also holds the former
`@contract` cases of kn-acceptance's `api/tests/records/`
([ported](../api/README.md#cases-ported-from-the-retired-contract-suites)).

**Status (2026-11-01):** not yet run. `tests/cascade-events.spec.ts` skips every case with "runs
when 05 / 07 / 08 land" until `KN_SLICES` lists them; like the record cases above, it needs a
tenant admin's token through the edge, so in practice it first runs at the Phase 1 gate.

Deleting a record publishes `record.deleted` for every record a MASTER_DETAIL cascade deletes with
it (recursively, once each), with the deleted record as `data` and a null `previousData`. LOOKUP
references to a deleted record, or to a cascaded child, are cleared through the engine: each
referencing record gets a new `updatedAt` and one `record.updated` event. Today's Kelta cascades
in the database and publishes nothing for the children. The cascade limit (`409
CASCADE_TOO_LARGE`) is a kn-core test: a black-box case would need more than 10000 records. The
file reads events as the record cases do (below), on fixture collections named `acc_p108…`, and
uses the same environment (`NATS_URL`, `API_BASE_URL`, `API_TOKEN`).

## Identity (slice p1/09a)

Spec: [`kn-dev/specs/p1/09a-identity-core.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/09a-identity-core.md)
(reviewed 2026-11-01). Kelta Next only. The HTTP side of kn-identity is
the [`../identity/`](../identity/README.md) suite, which also holds the OIDC provider's former
`@contract` cases (`../identity/tests/oidc.spec.ts`). These two
scripts cover what has no HTTP surface: the `kn bootstrap` and `kn identity-client-secret`
commands, what they store and log, and kn-identity's refusals at startup.

Both need slice 09a: until `KN_SLICES` lists 09a, every case prints `SKIP` "runs when 09a lands".
They run each command in a one-off container of the stack's `kn` image (`compose run --no-deps`,
the P1.01 pattern), so `COMPOSE` must name the stack's compose project and files.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `identity-bootstrap.sh` | bash + docker compose + psql + curl + jq + `script` (util-linux) + `htpasswd` (apache2-utils), sources `lib.sh` | R13, R23, C6, C16, C18, P3 |
| `identity-startup.sh` | bash + docker compose + curl + jq + node 20+ (test keys) | R15, R22, C4, C17, Q8 |

**Status (2026-11-01):** each ran once on kn-dev's test stack (`compose.yaml` of kelta-io/kn-dev#54
plus `compose/overlays/test.yaml`, the all-in-one `kn` behind the test edge):

- `identity-bootstrap.sh`: 9 passed, 4 skipped. The bcrypt case needs `DIRECT_LOGIN=1`, and the
  three client-secret cases need `CONFIDENTIAL_CLIENT_ID`. Neither is possible on any stack yet:
  kn-core installs no module's setting definitions (kn-dev spec p1/09a §9, items 2 and 9), so
  `identity.direct-login.enabled` and `identity.clients` keep their seeded values.
- `identity-startup.sh`: 9 passed, 1 failed, 1 skipped. `actuator info shows the direct-login
  keys` fails: kn's `/actuator/info` answers only `build`, without `identity.directLogin`
  (spec 09a, review finding 24). `direct login is 404 unless both keys are on` skips, because
  `GET /api/admin/settings/identity.direct-login.enabled` answers 404 (the same §9 item 2).

`identity-bootstrap.sh` cases:

| Case | Rows | Also waits |
|---|---|---|
| `a run without --claim-link-out provisions the tenant and mints no link` | R23, C18, P3 | |
| `--claim-link-out writes one link to a new 0600 file and nowhere else` | R23, P3 | |
| `an existing --claim-link-out file is refused` | review finding 2 | |
| `the bootstrap link expires within the bootstrap TTL` | review finding 2 | |
| `no claim token or password is stored or logged in clear` | claim links | |
| `the password variable sets a credential and is never printed` | R23, C18 | |
| `a rerun changes nothing` | C18 | |
| `a bcrypt credential signs in and is rehashed to argon2id` | R13, C6 | `DIRECT_LOGIN=1` |
| `with no effective platform admin a rerun grants again` | C18 | `ALLOW_MUTATION=1` |
| `--reset-admin-credential replaces the credential with a link` | review finding 17 | |
| `identity-client-secret without --out exits 2` | C16 | `CONFIDENTIAL_CLIENT_ID` |
| `a client secret is written only to its --out file and stored only as an HMAC` | C16 | `CONFIDENTIAL_CLIENT_ID` |
| `a second run replaces the secret` | C16 | `CONFIDENTIAL_CLIENT_ID` |

`identity-startup.sh` cases (each refusal: exit 78, the variable named, no key or secret printed):

| Case | Rows | Also waits |
|---|---|---|
| `a missing key set refuses to start` | C4 | |
| `a key under 2048 bits refuses to start` | C4 | |
| `two private keys refuse to start` | C4 | |
| `a non-RSA key refuses to start` | C4 | |
| `a key for encryption or another algorithm refuses to start` | C4 | |
| `an issuer base that is not https, or has a query or trailing slash, refuses to start` | Bootstrap config | |
| `a missing hash key refuses to start` | review finding 6 | |
| `a hash key under 32 bytes refuses to start` | review finding 6 | |
| `the direct-login opt-in logs a warning at start` | Q8 | |
| `actuator info shows the direct-login keys` | Q8 | `INFO_URL`, `STACK_DIRECT_LOGIN_ALLOWED` |
| `direct login is 404 unless both keys are on` | R22, C17 | `ALLOW_MUTATION=1`, `ISSUER`, `USERNAME`, `PASSWORD`, `PLATFORM_BASE_URL`, `PLATFORM_TOKEN`, `STACK_DIRECT_LOGIN_ALLOWED`; kn-core installing kn-identity's setting definitions |

Environment (each script's header has the full list):

- `identity-bootstrap.sh`: `lib.sh`'s connection variables (`PROBE_PASSWORD` is not needed),
  `ISSUER_BASE` (the stack's `KELTA_AUTH_ISSUER_URI` as the script reaches it), `COMPOSE`,
  `SERVICE` (default `kn`), and optional `DIRECT_LOGIN`, `ALLOW_MUTATION`,
  `CONFIDENTIAL_CLIENT_ID`, `BOOTSTRAP_LINK_TTL_MINUTES`, `KN_SLICES` and `KN_PHASE`. It
  provisions tenants `acc-boot-…` that stay (spec 02 Q11): run it on a throwaway stack. The
  grant case revokes every platform-admin grant for a moment.
- `identity-startup.sh`: `COMPOSE`, `SERVICE`, and for the last two cases `INFO_URL`,
  `STACK_DIRECT_LOGIN_ALLOWED`, `ISSUER`, `USERNAME`, `PASSWORD`, `PLATFORM_BASE_URL`,
  `PLATFORM_TOKEN` and `ALLOW_MUTATION`. The refusal cases start one-off `serve` containers and
  leave the running stack alone.

Neither prints a claim link, password, key or secret: a FAIL detail with the command's output
has token-shaped text replaced.

```bash
# kn-dev's test stack: compose.yaml + compose/overlays/test.yaml, under its own project name
export COMPOSE="docker compose -p <project> -f <kn-dev>/compose.yaml -f <kn-dev>/compose/overlays/test.yaml --project-directory <kn-dev>"
export PGHOST=127.0.0.1 PGPORT=<postgres port> PGDATABASE=<database> ADMIN_USER=<superuser> ADMIN_PASSWORD=<password>
export ISSUER_BASE=http://localhost:<KN_DEV_HTTP_PORT>/auth   # the edge in kn (slice 10)
export KN_SLICES=01,02,03,04,05,06,07,09a ALLOW_MUTATION=1   # throwaway stack only
./identity-bootstrap.sh
ISSUER=$ISSUER_BASE/<slug> USERNAME=<email> PASSWORD=<password> STACK_DIRECT_LOGIN_ALLOWED=true \
  INFO_URL=http://localhost:<KN_DEV_HTTP_PORT>/actuator/info PLATFORM_BASE_URL=http://localhost:<KN_DEV_HTTP_PORT>/<slug> \
  PLATFORM_TOKEN=<platform admin token> ./identity-startup.sh
```

## Identity sessions (slice p1/09b)

Spec: [`kn-dev/specs/p1/09b-identity-sessions.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/09b-identity-sessions.md)
(reviewed 2026-11-01). Kelta Next only. The HTTP side of slice 09b
(refresh, revocation, end-session, the refresh cookie, password change) is
[`../identity/`](../identity/README.md#sessions-and-password-change-slice-p109b). This script
covers the flagged bootstrap password at direct login, and makes the flagged accounts the
forced-change cases of `../identity/tests/password-change.spec.ts` sign in with.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `identity-sessions.sh` | bash + docker compose + psql + curl + jq, sources `lib.sh` | R14, C17 |
| `identity-first-access.sh` | bash + docker compose + tar + curl + jq; a setup step, no cases (below) | Q9, X10 |
| `identity-refresh-client.sh` | bash + curl + jq + openssl; a setup step, no cases (below) | Refresh tokens, Refresh cookie (the suites' refresh client) |
| `identity-token.sh` | bash + curl + jq + openssl; a setup step, no cases (below) | 09a Authorization code flow (the suites' access tokens) |

It needs slices 09a and 09b: until `KN_SLICES` lists both, its case prints `SKIP` "runs when 09b /
09a land". It runs `kn bootstrap` in one-off containers of the stack's `kn` image, as
`identity-bootstrap.sh` does, and reads the credential it wrote as a superuser. It bootstraps
tenants `acc-sess-…` that stay (spec 02 Q11): run it on a throwaway stack.

**Status (2026-11-01):** shellchecked; its one run, on kn-dev's all-in-one test stack behind the
real edge, skipped (direct login off; Edge section below). The Phase 1 gate (`acceptance/gate/p1.yaml`,
kn-dev spec p1/12) runs it on both topologies with direct login on.

| Case | Rows | Also waits |
|---|---|---|
| `a flagged credential gets credentials_expired at direct login` | R14, C17 | `DIRECT_LOGIN=1` |

With `FORCED_PASSWORD` set (at least 15 characters, 09a's password rules) it also bootstraps two
tenants whose admins have that password, flagged, and prints `FORCED_ISSUER`, `FORCED_USERNAME`,
`FORCED_REDIRECT_URI` and the same three with `FORCED_LOCKOUT_`, for `../identity/`. Each
redirect URI is the origin of `OIDC_REDIRECT_URI` (the CLI's loopback callback) plus
`/<slug>/auth/callback` of its own tenant. It never prints the password.

Environment: `lib.sh`'s connection variables (`PROBE_PASSWORD` is not needed), `ISSUER_BASE`
(the stack's `KELTA_AUTH_ISSUER_URI` as the script reaches it), `COMPOSE`, `SERVICE` (default
`kn`), and optional `DIRECT_LOGIN`, `FORCED_PASSWORD`, `OIDC_REDIRECT_URI`, `SETTLE_SECONDS`,
`RUN_TIMEOUT`, `KN_SLICES` and `KN_PHASE`.

```bash
# kn-dev's test stack, as for identity-bootstrap.sh above
export KN_SLICES=01,02,03,04,05,06,07,08,09a,09b DIRECT_LOGIN=1
FORCED_PASSWORD=<a new password> OIDC_REDIRECT_URI=http://127.0.0.1:53682/<slug>/auth/callback ./identity-sessions.sh
```

### First access to the test stack (X10)

`identity-first-access.sh` is a setup step, not a suite (bash + docker compose + tar + curl + jq;
no database variables). From 09b a password set by `kn bootstrap` must be changed at the first
sign-in (spec "Bootstrap", Q9), so kn-dev's `compose/overlays/test.yaml` runs its `kn-bootstrap` with
`--claim-link-out /tmp/kn-claim-link` and no password: the stack admin gets a claim link in a
file of the exited container, and nowhere else. The script:

1. copies the link out of that container (`$COMPOSE cp kn-bootstrap:/tmp/kn-claim-link -`, a tar
   stream) and reads the admin's email from the container's environment;
2. opens the claim page and posts its form as the page does in a browser: the token from the
   link's fragment, `OIDC_PASSWORD` twice, the page's `Origin` (the token and the password reach
   curl on stdin, never as arguments);
3. checks the "Password set" page and prints `OIDC_ISSUER=…` and `OIDC_USERNAME=…` on stdout,
   nothing else, so `export $(…)` sets them. It never prints the link, its token or the
   password.

The stack admin is the platform admin. With `TENANT_SLUG=<new slug>` the script runs one more
`kn bootstrap` in a one-off container of `kn-bootstrap` for that tenant instead, and gives its
admin `<slug>@example.com`, a tenant admin only, first access the same way: the account the
`../identity/` suites want as `OIDC_USERNAME`. The tenant stays: use a throwaway stack. A link
is single use, so run it once per account and stack; a used link answers "Link expired", and
the stack must start over (`down -v`).

Environment: `OIDC_PASSWORD` (required; 09a's password rules: at least 15 characters), `COMPOSE`
(the test stack's project and files), and optional `SERVICE` (default `kn-bootstrap`),
`LINK_PATH` (default `/tmp/kn-claim-link`), `TENANT_SLUG`, `AUTH_BASE_URL` and `RUN_TIMEOUT`.

```bash
export COMPOSE="docker compose -p <project> -f <kn-dev>/compose.yaml -f <kn-dev>/compose/overlays/test.yaml --project-directory <kn-dev>"
export OIDC_PASSWORD=<a new password>
./identity-first-access.sh                                  # the stack admin (platform admin)
export $(TENANT_SLUG=<new slug> ./identity-first-access.sh)  # a tenant admin: OIDC_ISSUER, OIDC_USERNAME
```

### Access tokens (P1.09a, P1.10)

`identity-token.sh` is a setup step, not a suite (bash + curl + jq + openssl; no database or
compose variables). The `kn/` suites call the API through the edge with real access tokens
(`API_TOKEN`, `PLATFORM_TOKEN`, `TENANT_B_TOKEN`, `MEMBER_TOKEN`, `NO_API_ACCESS_TOKEN`) and the
ID token of the same sign-in (`ID_TOKEN`); nothing in a suite signs a `Kn-Assertion`. The script
signs one account in with the code flow and PKCE as a native app does (the CLI client by default:
authorize, the sign-in form, the code, the tokens) and prints `ACCESS_TOKEN=…` and `ID_TOKEN=…`
on stdout, plus `REFRESH_TOKEN=…` when the client has refresh tokens, nothing else, so `sed`
renames them for the suite. The password reaches curl on stdin. Access tokens last 15 minutes:
take fresh ones before each run. From Phase 5 the seeded CLI client has refresh tokens (spec p5/19
C11): sign in with a copy without them (`OIDC_CLIENT_ID` from `identity-refresh-client.sh` with
`NO_REFRESH_CLIENT_ID`, below), or revoke the grant at the discovery document's
`revocation_endpoint` once done (RFC 7009, `token=<refresh token>&token_type_hint=refresh_token&client_id=…`;
spec p5/19 C12), as `../gate/fixtures.sh` does for its platform sign-in.

Environment: `ISSUER`, `USERNAME`, `PASSWORD` (defaults `OIDC_ISSUER`, `OIDC_USERNAME`,
`OIDC_PASSWORD`), and optional `CLIENT_ID` (default `OIDC_CLIENT_ID`, else `kelta-cli`),
`REDIRECT_URI`, `SCOPE`, `AUTH_BASE_URL` and `HTTP_TIMEOUT`.

```bash
# after first access: a tenant admin of tenant A, and the platform admin
export $(./identity-token.sh | sed 's/^ACCESS_TOKEN=/API_TOKEN=/')
export $(ISSUER=<platform admin's issuer> USERNAME=<email> PASSWORD=<password> ./identity-token.sh \
  | sed -n 's/^ACCESS_TOKEN=/PLATFORM_TOKEN=/p')
```

The member and Minimum Access accounts are users of tenant A made by its admin
(`POST /api/users` with the profile's id) and given a password through a claim link
(`POST <issuer>/claim-links`, then the claim page), then signed in the same way.

### The refresh client (P1.09b)

`identity-refresh-client.sh` is a setup step, not a suite (bash + curl + jq + openssl; no
database or compose variables). On Kelta Next the platform SPA keeps its refresh token in an
`HttpOnly` cookie, so the `../identity/` refresh and end-session cases need another public client
that gets its refresh token in the token answer's body. A client is an entry of the platform
setting `identity.clients` (spec 09a "Clients"), so the script adds one as an operator would:

1. signs the platform admin in with the code flow and PKCE through the stack's edge
   (`SIGN_IN_CLIENT_ID`, default `OIDC_CLIENT_ID`: the CLI client, whose access tokens reach the
   API), posting the sign-in form as a browser does (the password reaches curl on stdin, the
   access token in a header file of a private temporary directory);
2. reads `identity.clients` (`GET /api/admin/settings/identity.clients`) and copies the
   `TEMPLATE_CLIENT_ID` entry (default `OIDC_SPA_CLIENT_ID`) as `REFRESH_CLIENT_ID` (default
   `acc-refresh`) with `refreshTokens: true`, `refreshTokenCookie: false` and
   `postLogoutRedirectRule: redirect-origin`, replacing an entry with that id;
3. writes the list as the platform value (a `setting-values` resource: `PATCH /api/admin/setting-values/{id}` of the stored one, or `POST /api/admin/setting-values`;
   core checks it with `oidc-clients`), unless it already holds that entry;
4. waits until kn-identity's authorize endpoint accepts the client for the `OIDC_ISSUER` tenant,
   and prints `OIDC_REFRESH_CLIENT_ID=…` and `OIDC_REFRESH_REDIRECT_URI=…` (the SPA's callback
   origin plus `/<OIDC_ISSUER's slug>/auth/callback`) on stdout, nothing else. It never prints
   the password or a token.

With `NO_REFRESH_CLIENT_ID` (e.g. `acc-cli`) it also copies the `SIGN_IN_CLIENT_ID` entry (the
CLI client) under that id with `refreshTokens: false`, waits for it the same way and prints
`OIDC_CLIENT_ID=<that id>`: from Phase 5 the seeded CLI client has refresh tokens (spec p5/19 C11),
and the `../identity/` cases that need a client without them read `OIDC_CLIENT_ID` (C12). When its
own sign-in's token answer holds a refresh token, the script revokes that grant at the discovery
document's `revocation_endpoint` before it exits (C12), as kn-dev's `scripts/stack-origin.sh` does.

One write is enough: core broadcasts it after the commit, and kn-identity reads the settings
layers back from core's database (kn-core `v0.19.0`). The script fails when kn-identity has not
accepted the client within `SETTLE_SECONDS` (default 30).

Environment: `PLATFORM_ISSUER` and `PLATFORM_USERNAME` (required: the stack admin, from
`identity-first-access.sh` without `TENANT_SLUG`), `PLATFORM_PASSWORD` (default `OIDC_PASSWORD`),
`OIDC_CLIENT_ID`, `OIDC_SPA_CLIENT_ID`, and optional `OIDC_ISSUER` (the suites' tenant; default
`PLATFORM_ISSUER`), `PLATFORM_BASE_URL` (default: the issuer's origin plus `/<slug>`),
`SIGN_IN_CLIENT_ID`, `SIGN_IN_REDIRECT_URI`, `TEMPLATE_CLIENT_ID`, `REFRESH_CLIENT_ID`,
`NO_REFRESH_CLIENT_ID`, `AUTH_BASE_URL`, `SETTLE_SECONDS` and `HTTP_TIMEOUT`.

```bash
export OIDC_PASSWORD=<the password given above> OIDC_CLIENT_ID=kelta-cli OIDC_SPA_CLIENT_ID=kelta-platform
export $(./identity-first-access.sh | sed 's/^OIDC_/PLATFORM_/')  # the stack admin: PLATFORM_ISSUER, PLATFORM_USERNAME
export $(TENANT_SLUG=<new slug> ./identity-first-access.sh)         # the suites' account: OIDC_ISSUER, OIDC_USERNAME
export $(NO_REFRESH_CLIENT_ID=acc-cli ./identity-refresh-client.sh) # OIDC_REFRESH_CLIENT_ID, OIDC_REFRESH_REDIRECT_URI,
                                                                     # OIDC_CLIENT_ID=acc-cli (Phase 5, spec p5/19 C12)
```

**Status (2026-11-01):** run on kn-dev's test stack with kn-identity `v0.2.0`: the client was
accepted after the second write (the finding above), a rerun changed nothing, and the 09b suites
ran with it (`../identity/README.md`, Status).

## Edge (slice p1/10)

Spec: [`kn-dev/specs/p1/10-edge.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/10-edge.md)
(reviewed 2026-11-01), "Startup, readiness and shutdown" and "Listeners and trust". Kelta Next
only. The HTTP side of the edge is the [`../edge/`](../edge/README.md) suite.
`edge-lifecycle.sh` covers what needs a stack to stop and start: the edge's readiness while core
or NATS is down, and the PROXY listener.

It needs slice 10: with `KN_SLICES` set and without 10, every case prints `SKIP` "runs when 10
lands". **Status (2026-11-01):** not run yet on a Kelta Next stack. The edge now runs inside the
all-in-one `kn` (kelta-io/kn-dev#81), where core, identity and the edge are one process: stopping
core alone needs the split topology. `bash -n` and shellcheck 0.10.0 are clean, and the slice gate
and the `CASES` switch print one `SKIP` line per case. The first run is the Phase 1 gate
(`acceptance/gate/p1.yaml`, kn-dev spec p1/12): the `lifecycle` group on the split stack, last, because it
stops services. The `proxy` group is not a gate case: it needs an edge behind a trusted PROXY
sender, the homelab front (kn-dev spec p1/12 §4); kn-edge's framing tests cover it.

**The rest of this folder behind the real edge (2026-11-01, slice 10).** On kn-dev's test stack
(kelta-io/kn-dev#81: kn-core `v0.19.0`, kn-identity `v0.4.0`, kn-edge `v0.1.3`),
`KN_SLICES=01,02,03,04,05,06,07,08,09a,09b,09b-p4,10`, tokens from `identity-token.sh`:

- Playwright specs: 34 passed, 7 failed, 22 skipped. Six events cases (`record-events`,
  `lost-event`, `config-events`) add a field with `POST /api/collections/{id}/fields`, which core
  does not serve (`404 No handler`); `tenant-settings.spec.ts › member cannot write tenant
  settings` sends `PATCH /api/tenants/{id}` (`405`). The skips wait for later phases or a second
  token.
- Scripts: `provisioning.sh` 7 passed, `reconcile.sh` 5, `user-tables.sh` 10,
  `identity-startup.sh` 11, `identity-bootstrap.sh` 9 passed and 4 skipped (direct login off, no
  confidential client), `identity-sessions.sh` 1 skipped (direct login off),
  `settings-propagation.sh` 1 passed and 2 skipped (one replica). `package-rows.sh` 10 passed and
  2 failed: `kn migrate`'s report has one summary line per kn-core step (5), and the script wants
  one.
- `identity-startup.sh` runs with `SERVICE=kn`; `identity-bootstrap.sh` and
  `identity-sessions.sh` with `SERVICE=kn-bootstrap`, their default.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `edge-lifecycle.sh` | bash + curl + docker compose | R18, R20, C19, C20 |
| Case | Rows | Group (`CASES`) and stack |
|---|---|---|
| `readiness stays 503 while core is down at start` | R18, R20, C19 | `lifecycle`: a split stack (kn-edge, kn-core and NATS as separate services) |
| `ready once core is up` | C19 | `lifecycle` |
| `readiness stays 200 when NATS goes down after start` | C19 | `lifecycle` |
| `a direct connection is refused when PROXY is required` | C20 | `proxy`: an edge with `KN_EDGE_PROXY_PROTOCOL=required`, reached from a host outside `edge.proxy-protocol.trusted-senders`; `HEALTH_URL` |
| `the health listener answers without PROXY` | C20 | `proxy`; `HEALTH_URL` |

The all-in-one `kn` starts the edge and core together, so it cannot run the `lifecycle` group.
The lifecycle cases stop and start the stack's services, and an exit trap starts NATS and core
and brings the edge up again whatever happens: run them on a throwaway stack. The PROXY direct
case passes only when the health listener answers, so a stack that is down never passes it.

Environment (the script's header has the full list): `EDGE_URL` (the public listener, no slug),
`HEALTH_URL` (`KN_EDGE_HEALTH_PORT`), `CASES` (`lifecycle`, `proxy` or both, default
`lifecycle`), `EDGE_SERVICE`, `CORE_SERVICE`, `NATS_SERVICE` (default `kn-edge`, `kn-core`,
`nats`), `COMPOSE`, `HOLD_SECONDS` (default 20), `RECOVER_SECONDS` (default 60), `KN_SLICES` and
`KN_PHASE`.

```bash
export COMPOSE="docker compose -p <project> -f <kn-dev>/compose.yaml --project-directory <kn-dev>"
EDGE_URL=http://<kn edge> CASES=lifecycle ./edge-lifecycle.sh
EDGE_URL=http://<kn edge> HEALTH_URL=http://<kn edge health> CASES=proxy ./edge-lifecycle.sh
```

## Realtime (slice p2/02)

Spec: [`kn-dev/specs/p2/02-realtime.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/02-realtime.md),
kn-core's part of the socket: the protocol, the events (no record data), the subscribe decision
(the list path's), the limits as settings, the close codes, and the fan-out over core replicas.
Kelta Next only. kn-acceptance's former `@contract` record-change cases of
`platform/tests/presence.spec.ts` are ported here (kn-dev spec `specs/ops/acceptance-in-kn-dev.md`
§4): subscribed collections only, an unsubscribed collection, and tenant isolation (its own
describe, `Realtime tenant isolation`). The handshake is
[`../edge/tests/realtime.spec.ts`](../edge/README.md). **Run (2026-11-02):** `KN_PHASE=2
KN_SLICES=p2/02 ALLOW_MUTATION=1` on a local test stack (kn-core `v0.23.0`, kn-edge `v0.2.0`, kn-identity `v0.5.1`, kn-sdk-rust `v0.14.0`, kn-shell `v0.2.0` (kelta-io/kn-dev#155's `kn`)), with
`PLATFORM_TOKEN`, `SOCKET_REVOCABLE_TOKEN` and a tenant B admin: 14 passed, 2 skipped (`MEMBER_TOKEN`,
`SHORT_LIVED_TOKEN`). The limit cases' restore finds the platform value with `filter[key]`, which
kn-core `v0.23.0` refuses until kelta-io/kn-core#48: on that core, delete the two
`realtime.socket.*` platform values by hand after a run.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/realtime.ts` | a socket client on Node's `WebSocket`, the token fixtures | — |
| `tests/realtime.spec.ts` | Playwright `request` spec + sockets | R2–R4, R8–R11, R14; C2, C5, C6, C9–C11, C16; tenant isolation |

The describe takes `forSlice('p2/02')` (`support/slices.ts`): every case is tagged `@p2-02` (out of
the Phase 1 gate by rule) and, below `KN_PHASE=2` or at `KN_PHASE=2` with a `KN_SLICES` that does
not name `p2/02`, skips with "runs when p2/02 lands". Beyond `API_BASE_URL` and `API_TOKEN`:

| Case | Also waits |
|---|---|
| a subscribe is answered as a list read of the collection is | `MEMBER_TOKEN` (a Standard User of tenant A) |
| the subscription limit is a setting; the connection limit per tenant is a setting | `PLATFORM_TOKEN` and `ALLOW_MUTATION=1`: they write the platform value and restore it |
| a revoked token's socket is closed with 4001 | `SOCKET_REVOCABLE_TOKEN`: a tenant A access token from its own sign-in with a public client, used by nothing else |
| a socket is closed with 4001 when its token expires | `SHORT_LIVED_TOKEN`: a tenant A access token that expires 30 s to 240 s after the case starts |
| Realtime tenant isolation › a subscriber receives its own tenant's changes only | `TENANT_B_BASE_URL` and `TENANT_B_TOKEN` (a tenant B admin): a collection of the same name in each tenant |

## Email (slice p2/07)

Spec: [`kn-dev/specs/p2/07-notify-minimal.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/07-notify-minimal.md):
kn-notify's send (`POST /api/notify/email-messages`) and log (`GET`), core's `message-templates`
config type (locale variants, a tenant edit of a package template, the template validator), and
the mail as the stack's Mailpit received it. Kelta Next only. Not run yet (2026-11-02).

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/email.ts` | the send, the log reads, template fixtures, a Mailpit API reader | — |
| `tests/email.spec.ts` | Playwright `request` spec + Mailpit | R1–R4, R6–R9, R11, R12, R14; C1–C4, C6, C7, C9, C11, C12 |
| `tests/email.spec.ts › Designed mail` | the same, `forSlice('p8/45')` ([spec p8/45](../../specs/p8/45-one-authoring-system.md)): a template's `body`, its refusals, the preview and the mail as it arrived | p8/45 R27–R30, R32–R36, R40 |

Validation cases require the exact protocol field code, status/title and source pointer:
`required`, `templateSyntax`, `undeclaredVariable`, `secretVariable`. Syntax detail carries its
line and safe parser message as well as `meta.line`; other template details name identifiers,
never values/source. `VALIDATION_FAILED` is only the uncoded-validator fallback, not an outer
error that wraps these constraints (approved p1/04 and protocol error catalog).

Every describe takes `forSlice('p2/07')`: the cases are tagged `@p2-07` (out of the Phase 1 gate by
rule) and skip until the stack has built p2/07. Beyond `API_BASE_URL`, `ADMIN_TOKEN` (a System
Administrator, who holds `SEND_EMAIL` and `VIEW_EMAIL_LOG`) and `MEMBER_TOKEN`:

| Case | Also waits |
|---|---|
| every case that reads mail | `MAILPIT_URL`: the stack's Mailpit API (`http://localhost:8025` on a dev stack, `http://mailpit:8025` from the gate runner), with the stack's `notify.smtp.*` platform values pointing kn-notify at it |
| Email › another tenant's message is not found | `TENANT_B_BASE_URL` and `TENANT_B_TOKEN` (a tenant B admin) |

Each case mails a fresh `@example.com` address and creates its own template keys, and deletes the
templates it made. `a tenant edit of a package template is used, and a revert restores it`
edits tenant A's `user.password_changed` (`en`) row and reverts it to version 1 (the package's)
before it ends.

## How the specs read events

- **One subject per case.** Every record case makes its writes on a fixture collection with a
  random name (`acc_p105_…`), so the collection's subject carries only the case's own events. A
  case notes the stream's next sequence before its first write and reads its subject from there.
- **Setup writes settle first.** The outbox publishes after the commit (spec C1, C13), so a
  write's event can reach the stream after its HTTP response. A case that writes a setup record
  (or collection) before the writes under test waits for that event (`seqAfter` in `support/events.ts`)
  and starts its reads after it.
- **Tenant A has no other writer.** The refused-config-write case cannot filter by id (a refused
  create has none), so it reads every `kn.config.collections.changed.<tenant A>` event after its
  setup. Nothing else may write tenant A's collections while the suite runs.
- **Only tenant events.** Every write here is a tenant admin's write, so every event checked is
  a tenant event: `tenantId` and `X-Tenant-Id` name tenant A. Platform events
  (`kn.config.<resource>.changed`, `tenantId` `null`, no `X-Tenant-Id`; spec C27) have no HTTP
  writer and are checked by `kn_outbox::it::platform_event_has_no_tenant` and
  `core_events::it::platform_config_change_reaches_second_process`.

Output: Playwright reports each case as passed, failed or skipped, with the skip reason (for
example `runs when 08 lands`, `needs SECOND_TOKEN`). A skip means the stack has not built what
the case needs, or an optional input is missing; it is never a pass. The load cases record their
outcome counts as Playwright annotations.

## Waiting for other slices

Spec §6 keeps the rows that need slice 03, 07 or 08 in this suite, marked "runs when … lands".
`KN_SLICES` lists the Phase 1 slices the stack under test has built (`01,02,05`); a file whose
slices are not all listed skips every case with that reason. Unset, or with `KN_PHASE` 2 or
later, it means every Phase 1 slice: the gate run, where nothing skips for this reason and a
missing slice fails. Every record case waits for 08, since it writes through the write pipeline
on a collection slice 07 serves; the config cases wait for 03 (`ConfigChanged` emission) and 07
(collection and field writes). `streams.spec.ts` needs only this slice.

The HTTP cases also need a tenant admin's token and the edge in front of kn-core (slices 06,
09a and 10), so in practice they first run at the Phase 1 gate.

## Prerequisites

1. A Kelta Next stack started from kn-dev's pinned `distribution.yaml`, with the `kn-migrate`
   one-shot service completed: its `provision-streams` step creates the streams (spec C15), and
   `serve` is not ready until they exist.
2. The stack's NATS reachable from the runner, with credentials that may read stream info and
   create ordered consumers on `KELTA_RECORDS`, `KN_CONFIG` and `KN_INVAL` (the JetStream API
   and an inbox). Under the deploy template's per-service permissions (spec Q12, C23), give the
   runner a read-only user; it needs no publish right on any event subject.
3. `npm ci` in this folder: `@playwright/test` and `nats` (nats.js 2.x, 2.17 or later for
   `js.consumers.get(stream, { filterSubjects, deliver_policy, opt_start_seq })`). nats.js 3 moved
   to `@nats-io/*` packages; the move is a later change.

## Environment

| Variable | What | Why |
|---|---|---|
| `NATS_URL` | the stack's NATS server, e.g. `nats://nats:4222` | every case |
| `NATS_CREDS_FILE`, or `NATS_USER` / `NATS_PASS`, or `NATS_TOKEN` | NATS credentials, when the stack's NATS needs them | reading the streams |
| `API_BASE_URL`, `API_TOKEN` | tenant A's base URL through the edge (`<edge>/<tenant A slug>`) and a tenant A admin's token | every HTTP case |
| `SECOND_TOKEN` | a second tenant A admin, a different user | C7: an update's event names the editor, not the creator |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | a tenant B admin | R27: tenant B's subject filter sees none of tenant A's events |
| `KN_PHASE` | the highest phase the stack has built (default 1) | R14's later streams; the search check |
| `KN_SLICES` | the Phase 1 slices the stack has built (default: all) | "runs when … lands" |

Optional inputs that are missing make their cases skip. Point `NATS_URL` only at the stack
under test, never at a shared server. Timeouts and load sizes are in `support/events.ts`.

## Running

Run from this folder (`acceptance/platform/`), in a container on the stack's compose network so service
names resolve, or from the host against the published ports.

```bash
export NATS_URL=nats://nats:4222
npx playwright test tests/streams.spec.ts           # from slice 05: needs only NATS

export API_BASE_URL=http://kn-edge:8080/<tenant A slug>    # split; all-in-one: http://kn:8080/<tenant A slug>
export API_TOKEN=<tenant A admin token>
export SECOND_TOKEN=<second tenant A admin token>                                                   # optional
export TENANT_B_BASE_URL=http://kn-edge:8080/<tenant B slug> TENANT_B_TOKEN=<tenant B admin token>  # optional
npx playwright test tests/record-events.spec.ts tests/config-events.spec.ts tests/lost-event.spec.ts
LARGE_EVENT=1 npx playwright test tests/record-events.spec.ts
KN_PHASE=2 SEARCH_CHECK=1 npx playwright test tests/lost-event.spec.ts   # from Phase 2

KN_SLICES=01,02,05 npx playwright test                    # before the gate: the rest skip
```

On kn-dev's dev stack (`docker compose up --build --wait`, which runs `kn migrate` first), from
the host:

```bash
npm ci
NATS_URL=nats://127.0.0.1:4222 KN_SLICES=01,02,05 npx playwright test   # KN_DEV_NATS_PORT moves 4222
```

Run each once per topology: split (`kn-core` replicas behind `kn-edge`) and all-in-one (`kn`);
the Phase 1 gate does both (`acceptance/gate/p1.yaml`, kn-dev spec p1/12).
The flow part of the lost-event check ("a flow still sees the change") is added to
`lost-event.spec.ts` by the Phase 3 flow slice.

### Fault cases (throwaway stack only)

The writer-kill and NATS-outage cases run shell commands from the environment. They change the
stack: use them only on a stack nothing else is using.

```bash
# Writer kill: kill one kn-core process mid-load (all-in-one: the kn process), then bring it back.
export KILL_CMD='docker kill <kn-core container>' RECOVER_CMD='docker start <kn-core container>'
# NATS outage: stop NATS without deleting its JetStream store, then start it again.
export NATS_KILL_CMD='docker stop <nats container>' NATS_RECOVER_CMD='docker start <nats container>'
npx playwright test tests/lost-event.spec.ts --repeat-each=5
```

Never use `docker compose down -v` or anything else that deletes the NATS store as
`NATS_KILL_CMD`: the case would then see every stream emptied. One passing run says little about
the writer kill, since the kill lands at one point of the write path; repeat it
(`--repeat-each=5`) so it lands at different points, and in the split topology run it once per
kn-core replica. A longer outage (`sleep` in `NATS_KILL_CMD`) or a heavier load (`LOAD_RECORDS`)
makes the NATS-outage case harder.

## What the specs do not do

- They do not read the database: outbox depth, dead rows and the partition table are kn-sdk-rust
  and kn-core tests (C12, C14, C24, C27), as are the relay's wake-up, poll and timeouts (C13,
  C14).
- They do not test consumers: the broadcast and work consumers, the tenant check, the stale
  filter and the `reloaded` delivery are kn-sdk-rust tests (R12, R15–R19, C17–C20).
- They do not check metrics (R21, C22) or platform events (C27; see above).
- They do not check that an operator's change to `events.stream.<slug>.*` reaches a stream
  (`kn-core streams sync`, C15 and Q33): that is a kn-core test. `streams.spec.ts` expects the
  seeded defaults, so run it on a stack where no operator changed them.

## First-run notes

- The fixture uses field types `string` and `text` and a `required` flag, as the p1-03 drafts
  do. If slice 07 wants another shape, fix the fixture, not the expectation.
- Updates are sent without a version. If slice 08's optimistic locking requires one, add it to
  `updateRecord` in `support/events.ts`.
- The acting-user case reads `createdBy` and `updatedBy` from the record's attributes. If slice 08
  names them differently, adjust the case.
- A new user collection is expected to have `ownerScoped: false` and no masked field.
- `ownTenantId` reads `GET /api/tenants`, narrowed to the caller's own row, as today. If slice 06
  serves a tenant admin's tenant id elsewhere, change `ownTenantId`.
- The oversized case sends a body just over the slim limit: with `events.max-payload-bytes` at
  its default `0`, the server's `max_payload` minus 65 536 bytes (about 1 MB by default). If the
  edge refuses that request size, raise its limit on the test stack or set `LARGE_EVENT_BYTES`;
  the slim threshold, not the HTTP limit, is under test.
- The search check reads `/api/_search?filter[text]=…` (spec p2/32), so it needs slice p2/32 on
  the stack (`KN_PHASE=2`, `KN_SLICES` listing `p2/32`).
- Header names are compared without regard to case.

## Limits (spec 05 §6)

- **C8 is checked only as a non-empty string.** The spec makes `correlationId` the writing
  request's id, the one error bodies carry as `meta.requestId`. A successful write shows no
  request id the case could compare with. If kn returns it on every response (a header), the
  case can assert equality.
- **C3 through the edge.** The NATS-outage case writes through kn-edge, so it assumes the edge
  authenticates without NATS on the request path. Slices 09a and 10 decide that; until then
  `crash_nats_kill` in kn-sdk-rust is C3's gate.
- **`KELTA_PRESENCE`.** The stream is dropped (spec 05 §4; presence moves to core NATS in the
  edge slice). The C15/C21 case asserts it is absent.

### P2/14 deliberate outage behavior change

The historical P1 NATS-outage case remains reproducible when P2/14 is not built. With
P2/14 enabled, every ordinary create/update after the observed outage must instead return
403/503, no refused operation may add a record/event, and writes succeed again after
read/config admission recovers. The case records this phase-specific assertion as a
`deliberate-change` annotation; no case is silently skipped. Production write/outbox durability
while the relay is paused with config healthy, followed by broker loss and replay, is tested
separately by `acceptance/authz/tests/runtime-faults.spec.ts`. No live P2/14 pass is claimed.

## Proposed P2/18 rate limits (draft, no live pass)

`tests/rate-limits.spec.ts` adds ten Next-only executable requirements, tagged `@p2-18`.
The [slice18 spec](../../specs/p2/18-rate-limits.md) records the reference jobs,
Next spike findings, proposed settings/behavior, product decisions and full unit/integration
map. Every budget defaults to unlimited (Craig, 2026-11-06), so each finite case sets its own
limit and restores it. The default-unlimited case's read of `quota.api-calls-per-day` needs the
spec's kn-core seed change, which has landed. Finite cases need the `compose/overlays/p2.yaml` stack, whose
PostgreSQL has the clock provider and whose `kn-rate-admission` service installs the authority.
No fleet accuracy result is claimed: spec p2/18's status line says what has run.

Run on a disposable stack, one suite at a time, with existing platform/tenant A/member/tenant B
credentials and `ALLOW_MUTATION=1`. The operator must sign in through a separate platform
  tenant: the suite temporarily makes only that control tenant's quota unlimited, restores
  it afterward, and captures target tenant UUIDs before intentionally throttling them. Use `KN_PHASE=2 KN_SLICES=p2/18 npx playwright test
tests/rate-limits.spec.ts --retries=0` from this directory. The cases restore stored settings
through the separate platform tenant even when the target tenant is throttled. They deliberately
fail on missing required fixtures once selected; no selected skips substitute for evidence.

Additional fixture inputs: `RATE_LIMIT_TEST_PROXY_CIDRS` is a JSON literal array of the runner's
actual trusted proxy peer CIDRs; `RATE_LIMIT_EXEMPT_TEST_CIDR` is a literal host/CIDR containing
the runner's real socket source; `OIDC_ISSUER` is the complete issuer URL for the login-page
case. Only this disposable fixture grants trust to injected TEST-NET-3 forwarded addresses.
Do not broaden production trusted proxies or exemptions to run tests. The later gate fixture
must derive exact project-scoped addresses and record its non-secret source graph. Proposed
public tests do not replace real three-Edge Core/PostgreSQL membership/debt/fault tests or the
central-GCRA accuracy oracle required by the spec, on both deployment topologies.
