# P2.06 — Quotas and tiers as settings

> **Delivery update (2026-11-02):** Quotas/tiers (kn-core#61) and request concurrency (kn-core#62) are merged. The limiter pins released Rust SDK `v0.15.2` (middleware from kn-sdk-rust#27/#28, connection-wait fix from #29). Core release, compatible service/kn pins, distribution integration and full slice acceptance remain.
>
> **Update (2026-12-02):** C12a: a request over `tenancy.request-concurrency` waits for a slot (`tenancy.request-concurrency-wait-ms`) before the `503`.
>
> **Status:** Implementation merged; release integration and full slice acceptance remain. Extracted 2026-11-02. §5 holds three
> product questions with recommendations.
> **Repos:** kn-core (settings, write pipeline, tenancy), kn-protocol; tests in kn-dev
> `acceptance/` · **Extractor session:** subagent of the kn-dev orchestrator session, 2026-11-02 ·
> **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505` — trust the code at
> that SHA over any doc.

Reference paths are relative to that checkout. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`UI/` = `kelta-ui/app/src/`.
"Spec p1/NN" is a Phase 1 spec in `specs/p1/`; "README" is `specs/p2/README.md`; "spec 40" is
[`40-jsonapi-conformance.md`](40-jsonapi-conformance.md). Usage numbers are the inventory's
aggregates (`core.tenancy.governor-limits`: 22 requests in 30 days); no identifier is copied here.

Not a security slice (README → Security slices): it touches no rule-10 path. It does add platform
admin routes; their grant check is spec p1/06's, reused unchanged.

## 1. Scope

Inventory row: `core.tenancy.governor-limits`.

Today a tenant's limits are a Java table of tier defaults (`W/service/TenantTierQuotas.java`) and a
`tenant.limits` JSON override, read by a handful of hooks and shown on the governor-limits page.
Phase 1 already built every piece this needs except the quota itself: settings with a tier scope
(spec p1/04), the `tier` table, a tenant's `edition`, platform admins (spec p1/06). This slice
makes the job work on those pieces, with no new catalog:

- **Quotas are settings.** Each core quota is a setting definition `quota.<key>` with scopes
  platform, tier and tenant, `protected`, whose new `quota` field says how its usage is counted
  (Quota definition contract). The limit is the setting's effective value (spec p1/04 precedence);
  `null` means unlimited.
- **Tier values are tier-scope setting values**, seeded once from core's package (Seed content).
  A platform admin changes them through the settings API like any tier value.
- **Usage counters.** A `count` quota counts live rows of a collection; a `period` quota adds up
  a counter per UTC day or month in the tenant table `quota_usage` (Usage).
- **Enforcement where a quota is consumed**: one generic write-pipeline stage for `count`
  quotas (users, portal users, collections, fields per collection); the period counter and its
  internal report route for `quota.api-calls-per-day`, which slice 18's edge consumes.
- **Usage on the reads.** Each quota's `effective-settings` resource carries `meta.usage`; the
  governor endpoints go (slice 19's settings editor shows the quota group).
- **The tier admin API** `/api/admin/tiers`: platform admins create, rename and delete tiers.
- **Another tenant's protected values** (spec p1/04 Q23, spec p1/06 X10): a platform admin reads
  and writes a tenant's settings under `/api/admin/tenants/{tenantId}/…`.
- **`tenancy.request-concurrency`**: today's per-tenant in-flight cap, a live setting.

Gate suites it moves: `acceptance/platform/` (tier precedence, tiers, another tenant's values,
quota reads) and `acceptance/api/` (enforcement), every case `forSlice('p2/06')`.

Out of scope, owned elsewhere:

- **Slice 18:** the edge's daily API budget (GCRA from `quota.api-calls-per-day`), and feeding the
  `api-calls` counter through this slice's internal route.
- **Slice 19:** the settings editor's quota group (limits, source, usage), replacing the
  governor-limits page; the platform admin's tenants page.
- **Spec 40:** the own-tenant write routes `/api/admin/setting-values` (this slice's nested routes
  follow its resource design).
- **Module quotas** (Phase 4–6): AI tokens and `ai.enabled` (kn-ai), campaign emails
  (kn-campaigns), video minutes and the telehealth toggles (kn-telehealth). Each module declares
  its definitions with a `quota` field in its own namespace (Not ported).
- **Storage quota**: with its consumer, the files slice (Not ported).

### Terms

| Term | Meaning |
|---|---|
| quota | A setting definition with a `quota` field. Its effective value is the limit. |
| limit | The quota's effective value for a tenant: an integer ≥ 0, or `null` (no limit). |
| counter | How a quota's usage is measured: `count` (live rows of a collection) or `period` (a sum per UTC day or month). |
| usage | The counter's current value for a tenant: the matching rows now (`count`), or the sum for the current period (`period`). |
| consume | A write that would raise a `count` quota's usage, or a `QuotaMeter::consume` call. |
| seed content | Platform content a package creates once and never changes afterwards (Seed content). |
| target tenant | On the `/api/admin/tenants/{tenantId}/…` routes, the tenant named in the path. |

### Quota definition contract

A quota is an ordinary setting definition (spec p1/04 → Definition contract) with one new
optional field, `quota`. It is data in the owning package, like every other field; there is no
`quotas` catalog (README → Cut or merged). kn-protocol `setting-definition.v1` gains it (§7).

| `quota` member | When | Rule |
|---|---|---|
| `counter` | always | `count` or `period`. |
| `collection` | `count` | The name of a collection of the owner's package with tenancy `tenant` (core: a kernel or core package collection). |
| `where` | `count`, optional | An object: field name → a non-empty array of values. A row counts when, for every listed field, its value is one of the listed values. Each field is a non-reference field of `collection`; each value is a JSON scalar of that field's type. |
| `per` | `count`, optional | A `LOOKUP` or `MASTER_DETAIL` field of `collection`: the limit applies to each value of that field separately (fields per collection). |
| `period` | `period` | `day` or `month`: UTC calendar periods. |

Definition checks (spec p1/04 → Definition checks) gain check 7, run by `migrate` and by the
package build test, every failure reported before `migrate` fails:

7. A definition with `quota`: `schema` is exactly `{"type": ["integer", "null"], "minimum": 0}`
   (an optional `maximum` and `title`/`description` are allowed); `allowedScopes` is a subset of
   `platform`, `tier`, `tenant`; `protected` is true; `category` is `quota`; `exposure` is
   `admin` or `platform`. A `count` quota names an existing collection of the owner's package,
   and its `where` and `per` fields exist with the types above; a `period` quota has no
   `collection`, `where` or `per`.

The `quota.` namespace stays core's (spec p1/04 Appendix B.3 called it the quotas catalog's).
A module's quota lives in the module's own namespace (`ai.quota.tokens-per-month`); the `quota`
field and the category, not the key, make it a quota.

### Seeded definitions (core)

Owner `core`, category `quota`, exposure `admin`, `protected: true`, scopes P T N, schema
`{"type": ["integer", "null"], "minimum": 0}`. The default is the `PROFESSIONAL` value, today's
fallback tier (spec p1/04 R5). Tier values are seed content (below).

| Key | `quota` | Default | FREE | PROFESSIONAL | ENTERPRISE | UNLIMITED | Today |
|---|---|---|---|---|---|---|---|
| `quota.max-users` | `count` `users` where `userType` ∈ [`INTERNAL`], `status` ∈ [`ACTIVE`, `LOCKED`, `PENDING_ACTIVATION`] | 100 | 5 | 100 | 1000 | `null` | `maxUsers`, shown, never enforced |
| `quota.max-portal-users` | `count` `users` where `userType` ∈ [`PORTAL`], `status` ∈ [`ACTIVE`, `LOCKED`, `PENDING_ACTIVATION`], `signupPendingUntil` null or in the future (kn-dev spec p5/11: the quota's `expires`) | 1000 | 25 | 1000 | 10000 | `null` | `maxPortalUsers` (`W/service/PortalUserService.java:108-116`) |
| `quota.max-collections` | `count` `collections` where `systemCollection` ∈ [`false`], `active` ∈ [`true`] | 200 | 10 | 200 | 2000 | `null` | `maxCollections` (`W/listener/CollectionQuotaEnforcementHook.java:49-61`) |
| `quota.max-fields-per-collection` | `count` `fields` where `active` ∈ [`true`], per `collectionId` | 500 | 50 | 500 | 1000 | `null` | `maxFieldsPerCollection` (`W/listener/FieldQuotaEnforcementHook.java:50-78`) |
| `quota.api-calls-per-day` | `period` `day` | `null` | `null` | `null` | `null` | `null` | `apiCallsPerDay` (`G/ratelimit/RateLimitFilter.java:38-39`) |

Two more definitions, not quotas:

| Key | Schema | Default | Scopes | Exposure | Read by | Today |
|---|---|---|---|---|---|---|
| `tenancy.request-concurrency` | integer 1–10000 | 10 | P T N, protected | admin | core's concurrency layer (Request concurrency) | `kelta.worker.tenant-concurrency-limit` (`W/service/TenantConcurrencyLimiter.java:36`); spec p1/04 Appendix A.6 |
| `tenancy.request-concurrency-wait-ms` | integer 0–30000 | 2000 | P T N, protected | admin | core's concurrency layer (Request concurrency): how long a request over the cap waits for a slot | new (2026-12-02): today refuses at once |

### Seed content

Spec p1/03's platform-content rule updates a row whenever the package's content for it changes,
and re-creates an absent row. That is right for definitions, which only packages write; it would
undo an operator's edit of a tier or a tier value. This slice adds one apply mode:

- A platform file may declare `"apply": "seed"` (kn-protocol `package.v1`, §7). Its records are
  **seed content**: `migrate` creates a record when its natural key has no provenance row, records
  provenance with `state` `SEEDED`, and never updates, re-creates or orphans it afterwards, except
  through a named once-only migrate step (spec p2/18's `remove-api-call-tier-seeds`). The
  operator owns it from then on. A seeded row the operator deleted stays deleted.
- `package_platform_resource.state` gains `SEEDED` (its `CHECK`).
- Core's `platform/tiers.json` becomes seed content. This slice's migration sets the existing
  `tiers` provenance rows to `SEEDED`, so a deployment from Phase 1 keeps its four tiers and owns
  them.
- New seed file `platform/tier-setting-values.json` (resource `setting-platform-values`, natural
  key `(scope, tier, key)`): the 16 tier values of the table above. A record names its tier by
  code; the loader maps it to the `tier` id. A record whose tier no longer exists is skipped and
  reported (`SKIPPED`), never an error: an operator may have deleted that tier.
- Each `CREATE` emits the platform `ConfigChanged` of its resource, as today.

### Usage

**`count` quotas** are counted live, never stored: one `COUNT` over the collection with the
`where` filter, in the tenant's `TenantTx` (RLS applies), through core-query's count, so a module
collection (Phase 4) works the same way. A stored counter could drift from the rows; the count
cannot, and every counted collection has an index on `tenant_id`. With `per`, usage is reported
for the parent with the most rows.

**`period` quotas** are a tenant table, created by this slice's kn-core migration:

```sql
CREATE TABLE quota_usage (
  id            uuid PRIMARY KEY,                       -- UUIDv7 from the application
  tenant_id     uuid NOT NULL REFERENCES tenant (id),
  key           text NOT NULL CHECK (char_length(key) <= 128),
  period_start  timestamptz NOT NULL,                   -- UTC midnight of the day or month
  used          bigint NOT NULL CHECK (used >= 0),
  created_at    timestamptz NOT NULL DEFAULT now(),
  updated_at    timestamptz NOT NULL,
  UNIQUE (tenant_id, key, period_start)
);
```

RLS: spec 02's `tenant_isolation` policy. It is not a collection: no generic CRUD route reaches
it. Rows accrue until Phase 3's job types; a sweep then drops periods older than a seeded
setting (one row per tenant, key and day: small). Built: `core.quota-usage.retention`, spec p3/04 C13.

`kn-core` exposes one port for consumers, `core_tenancy::QuotaMeter`, on a `TenantTx`:

- `consume(tx, key, amount) -> Result<Usage, QuotaExceeded>`: adds `amount` to the current
  period's row in one upsert that refuses when `used + amount` would exceed the limit (`null`
  never refuses). For a consumer that must refuse before doing work (Phase 4's module
  `quota/consume` route, kn-ai's token budget).
- `record(tx, key, amount) -> Usage`: adds without refusing. For usage already admitted
  elsewhere: the edge's API calls (slice 18), reported in batches.

`consume` and `record` refuse a key without a `period` counter (a programming error).

**Internal report route** (kn-protocol `openapi/internal/quotas.yaml`; internal only, never
routed by the edge; authenticated as every internal call, spec p1/04 Q6):

`POST /internal/quota-usage` with `{"entries": [{"tenantId", "key", "periodStart", "amount"}]}`:
at most 1000 entries; `key` a `period` quota; `periodStart` a period boundary of that key, not
after the current period; `amount` 1 to 10⁹. Any invalid entry fails the whole call `400`
(nothing recorded). Entries are grouped by tenant and recorded with `record`, one `TenantTx` per
tenant (rule 4); an entry for an unknown or `DECOMMISSIONED` tenant is skipped. The answer is
`200` `{"recorded": n, "skipped": m}`. A report is a delta, so a retried call counts twice: the
caller sends each batch once. API-call usage is advisory (the edge's budget enforces it), so a
lost or doubled batch only moves the displayed number.

### Enforcement: the quota stage

Slice 08's write engine gains one stage for every collection a `count` quota names: **8b.
Quota**, after the validator hooks (stage 8) and before the stamp (stage 9) of spec p1/03's
pipeline. Core builds the map collection → quotas from the settings registry, so it changes
only in the registry's `ConfigChanged` handler (rule 3).

For a create, and for an update or restore, of a row of such a collection, for each quota on it:

1. If the new row does not match `where`, skip. On an update, skip too when the stored row
   already matched it with the same `per` value: the write adds nothing (a reactivation does
   add, C4).
2. Take a transaction-scoped advisory lock on (tenant, quota key, `per` value), through kn-db's
   lock API (the kind `LAST_PLATFORM_ADMIN` uses), so two concurrent consumes cannot both see
   room (C5).
3. Read the limit from the tenant's settings snapshot. `null`: allow.
4. Count the other matching rows (the same `per` value). When the count is at or above the
   limit, refuse: `409` `QUOTA_EXCEEDED`, title `Quota exceeded`, detail `Quota '<label>' allows
   <limit>; <used> in use`, `meta.quota` the key, `meta.limit`, `meta.used` (and `meta.parentId`
   with `per`). No `source` (spec 40 rule 7: `meta.path`).

The stage runs for every actor except `Actor::Platform` (`migrate`, the Phase 7 converter, a
package install): bundles and `apply` (slices 31, 36) go through it like the UI. A count error
fails the write (C11). Deletes and writes that remove a row from the count are never checked.
Lowering a limit below current usage removes nothing; only the next consume is refused (R15).

### Reads with usage

Each `effective-settings` resource of a quota on an admin read (`GET /api/admin/settings`,
`/api/admin/settings/{key}` and the tenant routes below) carries resource `meta.usage` for the
resolved tenant:

```json
{
  "type": "effective-settings",
  "id": "quota.max-fields-per-collection",
  "attributes": {"key": "quota.max-fields-per-collection", "value": 500,
                 "source": {"scope": "tier", "scopeId": "PROFESSIONAL"}, "definition": {"…": "…"}},
  "meta": {"usage": {"counter": "count", "used": 37, "per": "collectionId", "parentId": "<id>"}}
}
```

`usage` members: `counter`; `used` (an integer); `periodStart` and `periodEnd` (RFC 3339, UTC)
for `period`; `per` and `parentId` for a `per` quota (`parentId` absent when no row counts).
`/api/me/settings` never carries it (quotas are not `client`). `?filter[category][eq]=quota`
lists exactly the quotas: that list, plus the tenant's edition from `GET /api/tenants`, is
today's governor-limits read (R5). One count per quota per read; the read needs `VIEW_SETUP` as
every admin settings read (R4).

### Tier admin API (`/api/admin/tiers`)

Platform admins only: the grant check of spec p1/06 → Platform tenant API (re-read in a
`PlatformTx`, `403` `FORBIDDEN` `Platform admin required` before the body is read). Every route
follows spec 40's rules. Resource `tiers`: `id` = the code; attributes `code`, `label`;
`links.self` `/{slug}/api/admin/tiers/{code}`. Writes run in one `PlatformTx` labelled
`tiers-write`, enqueue the platform `ConfigChanged` `kn.config.tiers.changed`, and write one
`security` log line (spec p1/06 C26: platform actions leave a trail).

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/tiers` | Every tier, ordered by code. Not paged (a handful of rows); `sort`, `page[…]` and `include` are `400`. |
| GET | `/api/admin/tiers/{code}` | One tier; `404` when none. `{code}` is trimmed and upper-cased (spec p1/04 write check 5). |
| POST | `/api/admin/tiers` | Attributes `code` (required; trimmed, upper-cased, then `^[A-Z][A-Z0-9_]{0,63}$`, else `400` `pattern`), `label` (required, 1–200). An existing code → `409` `DUPLICATE`. `201`, `Location`. A new tier has no tier values: its tenants resolve each setting from the platform value or the default. |
| PATCH | `/api/admin/tiers/{code}` | `label` only; a different `code` → `400` `immutable`. `200`. |
| DELETE | `/api/admin/tiers/{code}` | `409` `TIER_IN_USE` while a tenant's `edition` names it (any status: a suspended tenant comes back) or the effective platform value of `tenancy.default-tier` names it; `meta.tenants` is the count, `meta.defaultTier` true when the setting names it. Otherwise deletes the tier and its tier values in the same transaction (also `kn.config.setting-platform-values.changed`) and answers `204`. The tenant check reads the tenant list in that `PlatformTx` (spec p1/06 X9: a read of the tenant list). |

A tenant whose edition stops naming a tier (a race with a delete) resolves as the default tier,
as an unknown edition always does (spec p1/04 R5), so the race is harmless.

A tenant's tier changes through `PATCH /api/admin/tenants/{id}` with `edition` (spec p1/06,
platform admin): that replaces `PUT /api/governor-limits/tier`. Tier values are written through
the settings API at scope `tier` (spec 40's `/api/admin/setting-values`, platform admin).

### Another tenant's settings (`/api/admin/tenants/{tenantId}/…`)

Spec p1/04 Q23 and spec p1/06 X10 left one job open: a platform admin sets a protected value of
a tenant they are not signed in to (today: a tenant's limits). The platform tenant API gains
two nested resources. Platform admins only (the same grant check, before the body is read);
`{tenantId}` is a tenant id (`404` `NOT_FOUND`, `source.parameter` `tenantId`, when none). Every
read and write runs in the target tenant's `TenantTx`, resolved by the tenant registry, never
the caller's.

| Method | Path | Does |
|---|---|---|
| GET | `/api/admin/tenants/{tenantId}/settings` | As `GET /api/admin/settings`, resolved for the target tenant (its tier, its tenant values; no profile or user), every exposure, `meta.usage` on quotas. Filters `filter[key][in]`, `filter[category][eq]`. |
| GET | `/api/admin/tenants/{tenantId}/settings/{key}` | One setting with its `chain`, as `GET /api/admin/settings/{key}`. |
| GET | `/api/admin/tenants/{tenantId}/setting-values` | The target tenant's tenant-scope values (`setting-values` resources), `filter[key]`. Paged like spec 40's lists. |
| POST | `/api/admin/tenants/{tenantId}/setting-values` | Attributes `key`, `scope` (must be `tenant`; else `400` `enum`, pointer `/data/attributes/scope`), `value`. A value already stored for the key → `409` `CONFLICT` with `meta.id` (spec 40). `201`, `Location`. |
| GET, PATCH, DELETE | `/api/admin/tenants/{tenantId}/setting-values/{id}` | Read; `PATCH` `value` only → `200`; `DELETE` → `204`. An id that is not a value of the target tenant → `404`. |

`setting-values` resources here have `links.self` under the nested path and the relationship
`tenant` (`tenants`). The checks are spec p1/04's write checks 2, 3 and 6 in that order after the
grant (key exists, scope allowed, value size and schema); check 4 (permission, `protected`) is
the grant itself. A `DECOMMISSIONED` target tenant is read-only: writes answer `404`. Each write
goes through the write pipeline with `Actor::PlatformAdmin` (spec p1/03 stage 9: `NULL` audit
stamps, history `change_source` `SYSTEM`), so it is versioned in the target tenant's history,
broadcast by its `ConfigChanged`, and answered read-after-write on the writing pod. Each write
also writes one `security` log line naming the platform admin, the target tenant and the key,
never the value (spec p1/06 C26).

A platform admin's own tenant keeps the own-tenant routes (spec 40); the nested routes accept it
too.

### Request concurrency

Today each worker pod caps a tenant's in-flight requests at 10, so one tenant cannot hold the
whole connection pool (`W/filter/TenantConcurrencyFilter.java:31-75`). Kelta Next keeps the job
with the live setting `tenancy.request-concurrency`:

- One tower layer in core's router, on every `/api/**` route, after the caller's tenant is bound;
  `/internal/**` and the health routes are exempt (today: `/actuator/**`, `/internal/**`).
- Per process: an in-flight counter per tenant. A request whose tenant already has as many in
  flight as the tenant's effective value waits in a first-in, first-out line for a slot, for at
  most `tenancy.request-concurrency-wait-ms` (C12a). A slot that frees goes to the oldest waiter
  still waiting, never to a newer request. A request still waiting at the end of that time is
  refused: `503` `TENANT_CONCURRENCY_LIMIT`, title `Too many concurrent requests`,
  `Retry-After: 1`, spec 40's error document. `0` refuses at once, as today. The counter is
  released when the response body ends or the request is dropped; a waiter that is dropped
  (its client went away) leaves the line, and a slot handed to it as it left is passed on.
- The cap still bounds the work in flight, so one tenant still cannot hold the connection pool: a
  waiting request holds no connection and has read nothing but its assertion. The wait only
  spares a normal burst (a record page sends more API calls at once than the default cap) the
  `503`s that it would otherwise meet whenever handlers are slower than usual, as on a pod that
  has just started. Today's Kelta refuses at once; its shell retried, and the user saw failed
  requests in the console.
- The limit and the wait are read at each request from the settings snapshot, so a change applies
  to the next request with no restart (C12). A raised limit lets waiters in at the next admission
  or release. A tenant's counter entry is dropped when nothing is in flight and nobody waits.
- A rejection increments the metric `kn_core_tenant_concurrency_rejected_total` (no tenant label:
  the tenant id goes in the `info` log line, as today's comment suggests for high tenant counts).
  A request that had to wait increments `kn_core_tenant_concurrency_queued_total` (no labels),
  whether it was admitted or refused.

### Migration (Phase 7)

`tenant.limits` keys become tenant values (spec p1/04 Appendix B.5 step 3) with these changes:
`maxUsers`, `maxPortalUsers`, `maxCollections`, `maxFieldsPerCollection` and `apiCallsPerDay`
map to the keys above; a value ≥ 2147483647 becomes `null`; `maxWorkflows` and `maxReports` are
dropped and reported (Not ported); the module keys go to their modules. A tenant already over a
limit imports unchanged: the converter writes as `Actor::Platform`.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Each limit is a tier default, which a tenant override replaces key by key; a key without an override keeps the tier value. | `W/service/TenantTierQuotas.java:144-158` |
| R2 | The tier is the tenant's edition; a blank or unknown edition is the default tier (spec p1/04 R5, kept). | `W/service/TenantTierQuotas.java:22-32` |
| R3 | Only a platform admin changes a tenant's tier or limits; a tenant admin cannot raise its own. | `W/controller/GovernorLimitsController.java:40-48`, `:62`, `:98-113` |
| R4 | Reading limits and usage needs `VIEW_SETUP`. | `W/controller/GovernorLimitsController.java:65`, `:128-134` |
| R5 | The read reports the tier, each limit, and usage: users, collections and today's API calls (UTC day). | `W/controller/GovernorLimitsController.java:136-175`, `:345-360` |
| R6 | A collection create is refused when the tenant's active non-system collections are at the limit. | `W/listener/CollectionQuotaEnforcementHook.java:49-61`; `W/repository/GovernorLimitsRepository.java` `COUNT_ACTIVE_COLLECTIONS` |
| R7 | A field create is refused when its collection's fields are at the limit. | `W/listener/FieldQuotaEnforcementHook.java:50-78` |
| R8 | A portal user create is refused at the portal seat limit, counted apart from staff seats. | `W/service/PortalUserService.java:108-116`; `W/service/TenantTierQuotas.java:47-48` |
| R9 | The permission check of a limit or tier write runs before the body is read. | `W/controller/GovernorLimitsController.java:98-99` |
| R10 | The tier values are today's table (spec p1/04 Appendix B.3 for the core keys), but for `quota.api-calls-per-day`, which is unlimited with no tier values (spec p2/18). | `W/service/TenantTierQuotas.java:62-141` |
| R11 | A limit or tier change is visible on every process at the next read (spec p1/04 R8, C9, C10). | `W/controller/GovernorLimitsController.java:216`, `:241-248` |
| R12 | A tenant has at most N requests in flight per process (default 10); one more answers `503` `TENANT_CONCURRENCY_LIMIT` with `Retry-After: 1` (since C12a, after waiting for a slot); health and internal routes are exempt. | `W/filter/TenantConcurrencyFilter.java:40-75`; `W/service/TenantConcurrencyLimiter.java:36` |
| R13 | API-call usage is counted per tenant per UTC day. | `G/ratelimit/RedisRateLimiter.java:145-150` |
| R14 | The tier write is trimmed and case-insensitive (spec p1/04 R6, now on `edition`). | `W/controller/GovernorLimitsController.java:202` |
| R15 | Lowering a limit below usage removes nothing; only new creates are refused. | the hooks run on create only (`beforeCreate`) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A quota is a setting definition with a `quota` field (counter as data); the limit is its effective value, tier values are tier-scope values. No `limits` JSON, no `quotas` catalog, one generic enforcement stage instead of a hook per key. | yes: settings API instead of `/api/governor-limits` | README → Cut or merged; rule 1 |
| C2 | No limit is `null`, not `Integer.MAX_VALUE`; `UNLIMITED`'s values are `null`. | yes | `2147483647` is a number a client must special-case; `null` says it |
| C3 | `quota.max-users` is enforced and counts `INTERNAL` users in `ACTIVE`, `LOCKED` or `PENDING_ACTIVATION`; portal users count only toward `quota.max-portal-users`, with the same statuses. Today `maxUsers` is display only and counts every non-`SERVICE` `ACTIVE` user, portal users included, while `maxPortalUsers` counts portal users in every status. A self-signup whose `signup_pending_until` has passed does not count (spec p5/11 → The seat count). | yes | The inventory's finding; a seat held by an invited or locked user is still held (§5 Q1) |
| C4 | An update that makes a row count (a reactivation, an `active` field turned back on) is checked like a create. Today only creates are. | yes | Deactivate, create, reactivate bypassed every limit |
| C5 | Concurrent consumes of one quota are serialized by an advisory lock, so usage never passes the limit. Today two creates can both pass the check. | no | Correctness |
| C6 | A refusal is `409` `QUOTA_EXCEEDED` with `meta.quota`, `meta.limit`, `meta.used`. Spec p4/13 C6 adds `meta.kind`: `tenant` for these quotas, `member` for its member quotas. Today the collection and field hooks answer a generic save error, the portal invite `429`. | yes | One code clients can act on; `429` is for rate limits |
| C7 | The governor endpoints go. Limits and usage: `GET /api/admin/settings?filter[category][eq]=quota` (`meta.usage`); a tenant's tier: `PATCH /api/admin/tenants/{id}` `edition`, answering `400` `enum` at `/data/attributes/edition` instead of `MISSING_TIER` / `INVALID_TIER`; a limit: a `setting-values` write. | yes | One settings API (spec p1/04); the tenants API already writes `edition` (spec p1/06) |
| C8 | A platform admin reads and writes another tenant's settings under `/api/admin/tenants/{tenantId}/…`, in that tenant's `TenantTx`, with `NULL` audit stamps and a `security` log line. Today a platform admin acts on another tenant through the gateway's header rebinding. | yes | Spec p1/04 Q23, spec p1/06 X10; rule 4 |
| C9 | Tiers are data with an admin API (`/api/admin/tiers`); the four tiers and their values are seed content an operator owns after install. Today tiers are a Java enum. | yes | ROADMAP catalogs: "platform operator edits tiers"; rule 1 |
| C10 | The field quota counts active fields. Today it counts every field row of the collection. | yes (rarely) | A removed field holds no capacity |
| C11 | A count that fails fails the write. Today the field hook allows the write when its count throws, and the resolver falls back to `PROFESSIONAL` defaults on any error. | no | Fail closed |
| C12 | `tenancy.request-concurrency` is a live setting at scopes P T N, protected, read per request. Today it is one startup property for every tenant. | operators: yes | Rule 1; a tenant on a bigger plan may need more |
| C12a | A request over the cap waits first-in, first-out for a slot up to `tenancy.request-concurrency-wait-ms` (default 2000 ms) before the `503`. Today it is refused at once, and a record page's burst of API calls meets `503`s whenever handlers are slow (staging, 2026-12-02: 10 to 24 in every 5-minute window from 12:00 to 16:00, from one user's record-page loads; 16 in the two minutes after a rollout). | operators: yes | Same job (one tenant cannot hold the pool), without failing an ordinary page load |
| C13 | API-call usage lives in `quota_usage` (Postgres), reported by the edge in batches. Today it is a Redis key per day. | no | Redis is gone (ROADMAP → Redis) |
| C14 | A tenant admin cannot change its own quotas even downwards (`protected`). Today the same, through `MANAGE_TENANTS`. | no | §5 Q2 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `maxWorkflows`, `maxReports` | Defined, never read. Flows (Phase 3) or reports add a quota with their engine if a tenant needs one. | inventory finding; no reader outside `TenantTierQuotas` and the governor page |
| `storageGb` | Its one consumer is the attachment upload, built later; the files slice declares `quota.storage-bytes` with a counter then (README design call 3: entries join with their engines). Today's fallback to a hardcoded 10 GB is a reference bug. | inventory finding; `W/controller/AttachmentUploadController.java` |
| `aiTokensPerMonth`, `aiEnabled`, `campaignEmailsPerDay`, `videoMinutesPerMonth`, `telehealthEnabled`, the three telehealth retention keys | Module-owned (spec p1/04 Appendix B.3): each module declares them in its namespace. | ROADMAP → reverse coupling |
| `/api/governor-limits` (`GET`, `PUT`, `PUT /tier`), the gateway route, the `/:tenantSlug/governor-limits` page | Replaced by the settings API and slice 19's editor (C7). | 22 requests in 30 days |
| The governor write's record event to the gateway | `ConfigChanged` reaches every process (spec p1/04 C10). | `W/controller/GovernorLimitsController.java:267-285` |
| The `PROFESSIONAL` fallback on a resolver error | Fail closed (C11). | `W/service/TenantQuotaResolver.java:40-60` |

## 5. Open questions

### Questions for Craig

- **Q1. Who takes a seat?** Today's `maxUsers` (never enforced) counts `ACTIVE` users only.
  *Recommendation:* a user takes a seat while `ACTIVE`, `LOCKED` or `PENDING_ACTIVATION`; an
  `INACTIVE` or `ANONYMIZED` user frees it. Otherwise a tenant could invite past its limit (an
  invitee is `PENDING_ACTIVATION`) or lock users to free seats. It is the `where` of one
  definition, so changing it later is a package edit.
- **Q2. May a tenant admin change its own quotas?** *Recommendation:* no, not even to lower one:
  quotas are the platform operator's commercial terms (`protected`, as today's `MANAGE_TENANTS`
  gate). A tenant that wants a lower cap for itself asks the operator.
- **Q3. Deleting a tier that tenants use.** *Recommendation:* refuse (`409` `TIER_IN_USE`, with
  the count): the operator moves those tenants first, a choice with commercial meaning that the
  platform should not make by moving them to the default tier.

### Design calls (recommended; the reviewer may overturn)

- **D1. No `quotas` catalog.** The README's call, made concrete: a `quota` field on the setting
  definition holds the counter, so a quota is one row of data, a module adds one with its
  definitions, and the editor, history, precedence and broadcast are the settings ones.
- **D2. `count` usage is counted, not stored.** A stored counter needs a write on every create,
  delete and status change of three collections, and drifts. The live count runs only on a
  consume (under the lock) and on an admin read, over indexed tenant rows.
- **D3. Usage is resource `meta`** on `effective-settings`, not a governor resource: it is
  information about the setting's subject, not part of the setting (JSON:API `meta`), and slice
  19's editor already reads `effective-settings`.
- **D4. Seed content** (`"apply": "seed"`) instead of new tier columns or an operator flag: one
  general rule for any platform data a package starts and an operator then owns.
- **D5. Nested tenant routes** for another tenant's settings, not a `tenant` relationship on the
  own-tenant routes: a value id alone cannot find its tenant (a `TenantTx` needs the tenant
  first, and nothing reads tenant tables across tenants), so the tenant is in the path.
- **D6. Tier ids are codes**: codes are immutable natural keys and every other reference (the
  edition, a tier value, the chain's `scopeId`) uses the code.
- **D7. The concurrency cap stays in core, per process.** It protects core's connection pool,
  which the edge cannot see; slice 18's budgets limit rates, not in-flight work.
- **D8. Period counters are deltas** reported once per batch; exactly-once would need a reporter
  id and a sequence per batch, for a number that is advisory (the edge's budget enforces).

## 6. Test map

Every black-box case is a Kelta Next case declared `forSlice('p2/06')` (tag `@p2-06`): a Phase 2
gate case, skipped until the stack has built the slice. The platform-admin cases need
`PLATFORM_TOKEN`; the writes need `ALLOW_MUTATION=1` (the gate sets both).

| Rule | Test | Where |
|---|---|---|
| R1, R10 | `tier-precedence.spec.ts › a tenant's quotas resolve from its tier`, `› a tenant value wins over the tier value key by key` | `acceptance/platform/` |
| R2, R14, C7 | `tier-precedence.spec.ts › a tier change moves the tenant's limits`, `› an unknown edition is 400 enum` | `acceptance/platform/` |
| R3, R9, C14 | `tier-precedence.spec.ts › a tenant admin cannot write its own quota`; `tiers.spec.ts › only a platform admin reaches tiers` | `acceptance/platform/` |
| C2 | `tier-precedence.spec.ts › UNLIMITED has no limits`; `quota-enforcement.spec.ts › a null limit lets every create through` | `acceptance/platform/`, `acceptance/api/` |
| R4, R5, D3 | `quotas.spec.ts › quota settings carry their usage`, `› a member cannot read quotas` | `acceptance/platform/` |
| C1 | `quotas.spec.ts › the core quotas are protected settings with a counter`; `core_settings::definition::tests::quota_field_checks` (check 7: schema, scopes, protected, category, collection and fields exist) | `acceptance/platform/`; kn-core unit |
| R6 | `quota-enforcement.spec.ts › a collection create at the limit is 409 QUOTA_EXCEEDED` | `acceptance/api/` |
| R7, C10 | `quota-enforcement.spec.ts › a field create at the per-collection limit is refused` | `acceptance/api/` |
| R8, C3 | `quota-enforcement.spec.ts › a portal user create at the portal seat limit is refused`, `› a user create at the seat limit is refused` | `acceptance/api/` |
| C4 | `quota-enforcement.spec.ts › a reactivation at the seat limit is refused` | `acceptance/api/` |
| R15 | `quota-enforcement.spec.ts › a limit below usage keeps every row` | `acceptance/api/` |
| C5 | `kn_core::quota::it::concurrent_consumes_never_pass_the_limit` (20 concurrent creates against a limit of 5: exactly 5 commit) | kn-core integration |
| C6 | every `quota-enforcement.spec.ts` refusal checks `409`, the code and `meta` | `acceptance/api/` |
| C11 | `kn_core::quota::it::a_failing_count_fails_the_write` | kn-core integration |
| — (stage scope) | `core_metadata::pipeline::tests::quota_stage_skips_platform_actor`, `::quota_stage_checks_update_that_starts_counting`, `::quota_stage_ignores_update_that_adds_nothing` | kn-core unit |
| R11 | `kn_core::settings::it::two_instances_see_write_within_budget` (spec p1/04, unchanged); `tier-precedence.spec.ts › a tier change moves the tenant's limits` reads through the edge, any replica | kn-core integration; `acceptance/platform/` |
| C8 | `tenant-values.spec.ts › only a platform admin reaches another tenant's settings`, `› a platform admin sets, changes and removes another tenant's protected value`, `› the write lands in the target tenant only`, `› the nested routes take scope tenant only`, `› an unknown tenant is 404` | `acceptance/platform/` |
| C8 (audit) | `kn_core::tenancy::it::nested_setting_write_stamps_null_and_logs` (`NULL` stamps, `change_source` `SYSTEM`, one `security` line without the value) | kn-core integration |
| C9 | `tiers.spec.ts › a tier is created, renamed and deleted`, `› a duplicate or malformed code is refused`, `› a tier in use cannot be deleted`, `› a new tier's values apply to its tenants` | `acceptance/platform/` |
| C9 (seed) | `core_metadata::loader::tests::seed_content_created_once`, `::seed_content_never_updated_or_recreated`, `::seed_value_of_missing_tier_skipped`; `kn_core::schema::tests::phase1_tiers_become_seeded` | kn-core integration |
| R12, C12 | `kn_core::concurrency::it::over_the_limit_is_503_with_retry_after`, `::limit_change_applies_to_next_request`, `::internal_and_health_are_exempt`, `::slot_released_when_client_disconnects`; `quotas.spec.ts › request concurrency is a protected tenancy setting` | kn-core integration; `acceptance/platform/` |
| C12a | `kn_core::concurrency::it::a_burst_over_the_limit_waits_and_all_pass`, `::a_waiter_past_the_wait_is_503`, `::slots_go_to_the_oldest_waiter`, `::a_dropped_waiter_leaves_the_line`, `::a_raised_limit_admits_waiters`, `::zero_wait_refuses_at_once` | kn-core integration |
| R13, C13, D8 | `kn_core::quota::it::record_adds_per_utc_day`, `::consume_refuses_past_the_limit`, `::internal_report_records_per_tenant`, `::internal_report_refuses_a_bad_entry_whole`, `::internal_report_skips_unknown_tenant`, `::internal_report_requires_internal_auth` | kn-core integration |

## 7. Contracts touched

kn-protocol (one PR, before the code):

- `schemas/settings/setting-definition.v1.schema.json`: the optional `quota` member (Quota
  definition contract) and a quota example.
- `schemas/settings/effective-setting.v1.schema.json`: resource `meta.usage`
  (`schemas/settings/quota-usage.v1.schema.json`, new).
- `schemas/settings/tier.v1.schema.json`: writable through the tier admin API; seed content.
- `schemas/metadata/package.v1.schema.json`: a platform file's optional `apply` (`seed`).
- `openapi/core/tiers.yaml` (new): `/api/admin/tiers`.
- `openapi/core/tenant-settings.yaml` (new): `/api/admin/tenants/{tenantId}/settings` and
  `/setting-values`.
- `openapi/internal/quotas.yaml` (new): `POST /internal/quota-usage`.
- `errors.yaml`: `QUOTA_EXCEEDED` (409), `TIER_IN_USE` (409), `TENANT_CONCURRENCY_LIMIT` (503).

kn-core content: the six definitions (`platform/setting-definitions.json`), `platform/tiers.json`
as seed content, `platform/tier-setting-values.json`.

## 8. Docs to update

- kn-core `CLAUDE.md` / `.claude/docs/`: the quota stage, `QuotaMeter`, seed content, the tier
  and nested tenant routes, the concurrency layer.
- Spec p1/04: Q8 and Q23 point here; Appendix B.3's "quotas catalog" sentence becomes "the
  `quota` field"; the R5, R6 and R11 rows of its test map point at this spec's cases (the
  `aiEnabled` case moves to kn-ai, Phase 5). Spec p1/03: the seed apply mode beside the
  platform-content rule. Spec p1/06 X10: done here.
- `inventory/features.yaml` `core.tenancy.governor-limits`: the spec line; the row turns green
  when this slice's cases pass at the Phase 2 gate.
- This status line.

## 9. As built

(Filled in by the implementer.)

## Request concurrency delivery (2026-11-02)

[kn-core #62](https://github.com/kelta-io/kn-core/pull/62) completes R12/C12's core enforcement.
The middleware verifies the tenant assertion before counting an API request, reads the effective
live setting, and admits or refuses immediately. A permit lasts through response-body completion,
body error or cancellation; idle tenant counter entries are removed. Health/internal routes and
realtime sockets are exempt. The rejection has the contracted JSON:API title/detail, status 503
and `Retry-After: 1`; its metric has no tenant label.

Eight router checks cover the envelope, default 10, live increases/decreases, tenant overrides,
exempt/unverified paths, empty/completed/error/abandoned bodies, handler cancellation and twenty
simultaneous requests against five slots. These are focused Rust checks, not evidence that the
black-box slice suite or the Phase 2 gate has passed. Delivery still needs a core release,
compatible service/kn pins and a matching distribution, then complete slice acceptance on both
topologies. The slice 04/14 distribution constraint still applies.

The first limiter CI run stopped before the new tests at an existing NATS fixture connection
wait. Rust SDK `v0.15.2` fixes the lost wakeup: async-nats 0.51 can emit Connected before its
state update. A paused-clock regression fails with the old event-only wait and passes with
the fixed wait; the original timeout remains enforced. This reliability fix is separate from
tenant request admission.

A subsequent run exposed a separate fixture server-readiness timeout with no NATS server logs.
Nextest now bounds heavyweight core fixtures to four parallel tests. The pure limiter tests
keep normal scheduling, timing tests still run alone, and readiness deadlines and assertions
are unchanged. This scheduling limit is test infrastructure, not the application's tenant cap.

Validation: [core CI run 41525075182](https://github.com/kelta-io/kn-core/actions/runs/41525075182)
passed all five checks: 613 tests passed (all eight limiter tests included; one existing test
skipped), doc tests, formatting/clippy, dependency checks, wiring and the production image build.
PR #62 merged as `3817133`. [SDK CI run 41522439490](https://github.com/kelta-io/kn-sdk-rust/actions/runs/41522439490)
passed 289 tests (six existing skips), doc tests, clippy, dependency and semver checks before
`v0.15.2` was tagged. Neither run replaces the integrated slice acceptance or Phase 2 gate.
