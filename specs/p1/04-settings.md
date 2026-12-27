# P1.04 — Settings service: definitions, values, precedence, cache + NATS invalidation

> **Status:** ✅ Built (kelta-io/kn-protocol#5, kelta-io/kn-sdk-rust#7 `v0.6.0`,
> kelta-io/kn-core#7 `v0.6.0`, kelta-io/kn-acceptance#11, kelta-io/kn-dev#47) on
> 2026-11-01. Where the build departs from the text, §9 "As built" says so and the text is marked
> "(build 2026-11-01)". The HTTP black-box cases wait for slices 06, 08, 09a and 10 (slice 06
> mounts the settings routes); their inventory rows stay open until they pass.
> Spec reviewed 2026-11-01 by the main Claude session under Craig's delegation ("use your best judgement"): every §5 recommendation accepted, amended by "Review decisions" below.
> Revised 2026-11-01 for spec 02's new database and schema conventions
> (no system tenant, no shared rows, platform tables, `uuid` ids; spec 02 Q16). Text changed by
> the review is marked "(review 2026-11-01)".
> Fixed 2026-11-01 (§9 item 14, kelta-io/kn-core#29 `v0.19.0`): the internal layers
> endpoint reads the database, not core's registry, so a reader that reacts to a `ConfigChanged`
> always reads the write.
> **Repos:** kn-core, kn-sdk-rust, kn-protocol · **Extractor session:** subagent of the "Kelta Rust rewrite plan" session (local_459fbf38), 2026-10-31 · **Implementer session:** subagent of the "Kelta Rust rewrite plan" session, 2026-11-01
> **Reference:** `kelta-io/kelta` at `ef88109646df22b979fea913a0791732a4f6e0df` — trust the code at that SHA over any doc.

Reference paths below are relative to the `kelta-io/kelta` checkout at that SHA. Short forms:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `G/` = `kelta-gateway/src/main/java/io/kelta/gateway/`,
`A/` = `kelta-auth/src/main/java/io/kelta/auth/`, `AI/` = `kelta-ai/src/main/java/io/kelta/ai/`,
`RC/` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `UI/` = `kelta-ui/app/src/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`. Paths that start with `homelab-argo/` are
deployment manifests in the `homelab-argo` repo at `41f0edfc` (read on 2026-10-31; cited by path
only). Spike h is `kn-dev/spikes/h-no-redis/`.

## 1. Scope

Inventory rows: `core.settings.tenant-settings`, `core.settings.platform-properties`.

This slice gives Kelta Next one mechanism for every runtime knob: a typed definition, values at
five scopes, one precedence rule, an in-memory snapshot and a NATS broadcast that keeps every
process current. It delivers:

- (revised 2026-11-01) **Four tables in one kn-core migration**, `NNNN_settings.sql`, whose
  number is the migration head + 1 when this slice is built (after slice 03's
  `NNNN_kernel_metadata.sql`, spec 03 Q1; no number is fixed here). They follow spec 02's
  schema conventions:
  - `setting_value`, a tenant table: tenant, profile and user values. It backs the system
    collection `setting-values`, declared in core's metadata package (slice 03 format) and
    served by slice 03's generic CRUD, history and `ConfigChanged` framework.
  - `setting_definition`, `setting_platform_value` (platform values and tier values) and
    `tier` (the tier list, Q28), three **platform tables**: RLS on and no policy, so only a
    `PlatformTx` reads them. They are not collections. Core loads them into the in-memory
    registry, and tenant requests see them only through that registry and the settings API
    (Cache and invalidation contract).
- (2026-11-06) **Profile and user values are built by slice p2/23**, which changes the design
  marked "(not in Phase 1, Q29)" below: own writes are `/api/me/setting-values`, no admin route
  reaches a user value, nothing caches one, and a user value writes no history and no event
  (spec p2/23 C1–C4). Where that spec and this one differ, spec p2/23 rules.
- (review 2026-11-01) **Phase 1 builds platform, tier and tenant values only** (Q29 accepted).
  The resolver and the definition format keep all five scope names and the fixed order. The
  profile and user parts of this spec stay as the design for when the first setting needs them
  and are not built in Phase 1: `setting_value.profile_id` / `user_id` and Q26's foreign keys,
  the user cache and `settings.cache.max-users`, `PUT`/`DELETE /api/me/settings/{key}`, the
  `profiles` and `users` write paths of `/api/admin/settings`, `/internal/settings/users/{userId}`
  and the profile part of `PrincipalScopes`. Each is marked "(not in Phase 1, Q29)" below.
- **`kn-settings`** (kn-sdk-rust): the resolver, the registry and snapshot cache, and the
  `ConfigChanged` handler. Core, kn-edge and kn-identity resolve with this one crate, and core
  uses it to resolve the values it sends modules (Phase 4), so resolution never differs between
  processes.
- **`core-settings`** (kn-core): the definition loader and checks, the value validator, the
  database loader behind `kn-settings`, the read and write API, and the internal layers endpoint
  that other processes load from.
- **The core definitions this slice seeds** (§1 Seeded definitions). Slices 01, 02, 03, 05 and 08
  read them instead of constants. (review 2026-11-01) This slice also wires slice 03's kernel:
  the validator hook that checks `tenants.edition` against the `tier` registry, and the
  defaults-stage entries that fill `edition` from `tenancy.default-tier` and `users.locale` /
  `users.timezone` from `users.*.default` (spec 03 Q24, C32).
- **Appendix A**: a class for every one of the 357 `property:*` items in the inventory (bootstrap,
  setting, credential, module-owned or dropped), with the setting key, scopes, default, owner and
  the slice or phase that introduces it.
- **Appendix B**: today's tenant setting columns, `settings` JSON keys, feature toggles and other
  settings stores, mapped to setting keys, with the cutover migration (Phase 7).

Gate suites moved: none of the Phase 1 e2e gate. This slice adds the Kelta Next drafts in
`acceptance-drafts/p1-04/` (`acceptance/platform/`; review 2026-11-01) and the
`setting-values` rows of the new-stack-only `metadata-contract/` suite (ROADMAP → The metadata
contract): contract items 1, 2, 5 and 6, as for every config collection (§6; review
2026-11-01: the first draft promised "settings precedence" rows there; precedence is tested in
`acceptance/platform/`).

Out of scope, owned elsewhere: the generic settings editor UI (`JsonSchemaForm`, metadata contract
item 3, Phase 2); MCP and CLI descriptors (item 4, Phase 2); Cedar policies for settings (item 10,
Phase 2; this slice checks system permissions in the handler, like today's admin controllers);
the `quotas` catalog and the rest of the `tiers` catalog (Phase 2, Q8; revised 2026-11-01: this
slice creates only the `tier` table and seeds it, Q28); `scheduled-jobs` rows (Phase 3); module manifest
`settingDefinitions[]` (Phase 4); config-health rules (Phase 2); and each knob's consumer, which
lands with the slice or module named in Appendix A.

Dependencies: slice 03 (package format and loader, write pipeline, history, `ConfigChanged`,
`ConfigRegistry`, provenance), slice 05 (outbox relay and the config stream), slice 02
(`TenantTx`, `PlatformTx`, policies, schema conventions). The tier, the principal's profile and
the platform-admin grant are read through ports (revised 2026-11-01): this slice's adapters
read the tier and profile from slice 03's tables (Q16), and slice 06 implements the
platform-admin grant (Q23).

### Terms

| Term | Meaning |
|---|---|
| setting | A named, typed runtime knob: one definition plus zero or more values. |
| definition | A `setting_definition` row (a platform table; revised 2026-11-01): key, JSON Schema, default, allowed scopes, exposure, permissions, owner. |
| value | One JSON value of one setting at one scope (revised 2026-11-01): a `setting_value` row (scope `tenant`, `profile` or `user`; a tenant table) or a `setting_platform_value` row (scope `platform` or `tier`; a platform table). |
| platform-level value | A platform value or a tier value (new 2026-11-01). Platform data: it belongs to no tenant. |
| scope | Where a value applies: `platform`, `tier`, `tenant`, `profile` or `user`. |
| scope id | Which platform, tier, tenant, profile or user: `platform`, a tier code, a tenant id, a profile id or a user id. Used by the API and the effective-settings document; storage uses typed columns (revised 2026-11-01). |
| tier | (revised 2026-11-01) The tenant's edition. A row of the platform table `tier` (Q28): a `uuid` id and a `code`. `migrate` seeds `FREE`, `PROFESSIONAL`, `ENTERPRISE` and `UNLIMITED` (R5). APIs, events and the effective-settings document name a tier by its code; storage references it by id. |
| context | The tenant, tier, profile and user a lookup resolves for. |
| effective value | The value the resolver returns for a setting in a context. |
| source | Where the effective value came from: a scope and scope id, or `default`. |
| chain | The allowed scopes of a setting in resolution order, each with its stored value or none, then the default. |
| registry | Process-wide state: every definition, every platform value and every tier value, plus the tier list. All of it is platform data, loaded by core through a `PlatformTx` (revised 2026-11-01). |
| tenant snapshot | Per-tenant state: the tenant's tier and every tenant value and profile value of one tenant, loaded in that tenant's `TenantTx`. |
| exposure | Who may read a setting's effective value: `client`, `admin` or `platform` (definition contract). |
| protected | A definition flag: a tenant- or profile-scope write also needs the platform-admin grant. |
| platform admin | (revised 2026-11-01) A principal that holds the platform-admin grant. Today that is a user whose profile grants `MANAGE_TENANTS`, and only the system tenant's admin profile has it: new tenants' System Administrator profile omits it (`W/listener/TenantProvisioningHook.java:199-210`; `MIG/V1__baseline.sql:3351`). Kelta Next has no system tenant (spec 02 C12, Q9). Slice 06 decides what confers the grant (Q23); this slice reads it from the principal through the `PrincipalScopes` port. |
| operator tenant | (revised 2026-11-01; replaces the first draft's "system tenant") A tenant whose users administer the platform, if slice 06 creates one (spec 02 Q9). It is an ordinary tenant: its values are tenant values of its own, and nothing in this slice treats it specially. |
| bootstrap value | An environment variable parsed into a typed bootstrap struct (slice 01). |
| credential | A vault entry (credentials vault, Phase 3). A secret is a credential, never a setting (kn rule 5). |
| job row | A `scheduled-jobs` row (Phase 3): its `enabled` flag and `schedule` replace today's sweep properties. |

### Definition contract (`setting_definition`, a platform table; revised 2026-11-01)

(revised 2026-11-01) Definitions are platform data. They live in the platform table
`setting_definition` (spec 02 convention 4: RLS enabled and forced, no policy), natural key
`key`. They are not a package collection: no tenant transaction can read them, and no generic
CRUD route serves them (Q27). (review 2026-11-01) They are platform content of core's package,
`kn-core/metadata/system/platform/setting-definitions.json`, with owner `core`: `migrate`
applies them once per deployment, in a `PlatformTx`, in slice 03's `load-core-metadata-package`
step before any tenant install, by spec 03's platform-content apply rule (create, update when
changed, mark `ORPHANED`, never adopt or delete), with provenance in `package_platform_resource`
(spec 03 C33). Module manifests add theirs in Phase 4 (protocol v2 `settingDefinitions[]`) and
system modules in Phase 1 through Q5. No API writes them. Tenants read them only through the
registry (Cache and invalidation contract) and the settings API, where every item carries its
definition. The field list below is the definition's shape in packages and in kn-protocol's
`setting-definition` schema; the columns are in Storage.

| Field | Field type | Rule |
|---|---|---|
| `key` | `STRING` ≤ 128, unique | Natural key. Pattern `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*){1,7}$`. The first segment is the namespace. (revised 2026-11-01) The namespaces a package owns are data in that package (`settingNamespaces` in its package manifest), not a list in code. Core's package lists `api`, `audit`, `cache`, `credentials`, `db`, `events`, `flows`, `history`, `jobs`, `metadata` (review 2026-11-01, spec 03 Q16), `modules`, `platform`, `query`, `scripts`, `security`, `service`, `settings`, `telemetry`, `tenancy`, `ui`, `users`. A module's package owns its module id without the `kn-` prefix (`edge.`, `identity.`, `notify.`, …). |
| `label` | `STRING` ≤ 200 | Required. |
| `description` | `STRING` ≤ 2000 | |
| `category` | `STRING` ≤ 100 | Required. Groups settings for search and the editor (`db`, `identity.sessions`, …). |
| `schema` | `JSON` | Required. A JSON Schema 2020-12 document, only the subset below. |
| `default` | `JSON` (column `default_value`) | Required. Must pass `schema`. |
| `allowedScopes` | `JSON` | Required. A non-empty array of distinct scope names. Order is ignored; resolution order is fixed. |
| `exposure` | `STRING`, enum `client` / `admin` / `platform` | `client`: any signed-in user of the tenant reads the effective value (`/api/me/settings`). `admin`: callers with `VIEW_SETUP`. `platform`: platform admins only. |
| `writePermission` | `STRING` ≤ 100 | Default `CUSTOMIZE_APPLICATION`. A system permission name. Needed for tenant- and profile-scope writes. |
| `userEditable` | `BOOLEAN` | Default false. When true and `user` is allowed, a user may write their own user value. |
| `protected` | `BOOLEAN` | Default false. When true, tenant- and profile-scope writes also need the platform-admin grant (Q2, Q23; revised 2026-11-01). |
| `secret` | `BOOLEAN` | Must be false. A definition with `secret: true` is refused (C8). |
| `restartRequired` | `BOOLEAN` | Must be false. A definition with `restartRequired: true` is refused (C8, C17). |
| `owner` | `STRING`, system-maintained | `core` or `module:<id>`. Set by the loader from the package's origin, never from the package body; equal to the record's provenance (metadata contract item 8). |

Allowed JSON Schema keywords: `type` (a single type or a type array, where `null` may appear),
`enum`, `const`, `minimum`, `maximum`, `exclusiveMinimum`, `exclusiveMaximum`, `multipleOf`,
`minLength`, `maxLength`, `pattern`, `format` (`uri`, `email`, `hostname`, `ipv4`, `ipv6`, and the
kn format `cidr`), `items`, `minItems`, `maxItems`, `uniqueItems`, `properties`, `maxProperties`, `propertyNames`, `required`,
`additionalProperties`, `title`, `description`, `examples`, and `x-kn-` annotations for the
editor. (approved 2026-12-26, p8/27 R29) `maxProperties` is a non-negative integer;
`propertyNames` is an object containing exactly one string `pattern`. The shared bounded regex
evaluator refuses invalid patterns and exhausted match budgets. The count violation points to
the object (`maxProperties`), and each name violation to its escaped member pointer
(`propertyNames`). (build 2026-11-01) One annotation is a check: `x-kn-check` names a value check beyond
JSON Schema that the server runs after the schema passes, so a rule like "names a tier" is data
in the definition, not code per key. The checks are `tier-code` (a `tier` code, any case;
constraint `enum`), `time-zone` (an IANA name; `format`), `log-filter` (a `tracing` filter;
`format`) and `{"name": "window-of", "sibling": "<last key segment>", "atLeast": <n>}` (at most
the sibling key's effective value, at least `atLeast` or the sibling's value when smaller;
`maxValue`, `minValue`). Definition check 2 refuses any other name (kn-protocol
`definition-schema.v1`). Every other keyword (`$ref`, `$defs`, `allOf`, `anyOf`, `oneOf`, `not`, `if`,
`patternProperties`, …) is refused, so the generic editor can render every setting (Q11).
Durations and sizes are integers whose key ends in the unit: `-ms`, `-seconds`, `-minutes`,
`-hours`, `-days` or `-bytes` (C15).

Definition checks (revised 2026-11-01). The definition loader runs them on every apply in
`migrate`, and slice 03's package checks run the same function at build time. `migrate` reports
every failing definition before it fails (`FAILED` lines, non-zero exit, as slice 03's package
step does):

1. `key` matches the pattern and sits in a namespace its owner's package declares, and no two
   packages declare the same namespace.
2. `schema` uses only allowed keywords and is itself valid.
3. `default` passes `schema`.
4. `secret` and `restartRequired` are false.
5. `allowedScopes` is non-empty and holds only the five scopes.
6. A key that already exists with a different owner is refused (a module cannot take over a core
   key, or another module's key). (build 2026-11-01) As built this is spec 03's platform-content
   rule, which never adopts a row another owner holds; the cross-package namespace check of
   check 1 runs when module packages arrive (Phase 4), since core's is the only package now.

A definition its package no longer has is reported `ORPHANED` and stays (slice 03
platform-content apply rule: nothing is deleted on upgrade). It keeps resolving, so a process
still on the previous version works during a rolling upgrade. Removing it for good is an
explicit kn-core migration, or the module's uninstall (Phase 6 removal decisions).

### Value contract (`setting-values` and platform-level values)

(revised 2026-11-01) Values live in two tables, split by owner (spec 02 conventions 4 and 5):

- **Tenant, profile and user values**: the tenant table `setting_value`, behind the package
  collection `setting-values` (tenancy `tenant`, kind `config`, natural key
  `["scope", "profileId", "userId", "key"]`). Every row belongs to one tenant, and spec 02's
  `tenant_isolation` policy keeps it there.
- **Platform and tier values**: the platform table `setting_platform_value` (RLS on, no
  policy; natural key `scope`, `tier_id`, `key`). It is not a collection, so no generic CRUD
  route reaches it. Only the platform and tier write paths of `/api/admin/settings` write it,
  in a `PlatformTx` opened after the platform-admin check. Core's registry loader reads it, also
  in a `PlatformTx`. Tenant requests see its rows only through the registry.

`setting-values` fields:

| Field | Field type | Rule |
|---|---|---|
| `id` | id (UUIDv7) | Primary key (slice 03 stage 9). |
| `tenantId` | tenant column | The bound tenant (slice 03 stage 3). |
| `scope` | `STRING`, enum `tenant` / `profile` / `user`, immutable | Required. |
| `profileId` | `LOOKUP` → `profiles`, immutable | Required when `scope` is `profile`, empty otherwise. A profile of `tenantId` (Q26). |
| `userId` | `LOOKUP` → `users`, immutable | Required when `scope` is `user`, empty otherwise. A user of `tenantId` (Q26). |
| `key` | `STRING` ≤ 128, immutable | Required. A defined key whose `allowedScopes` holds `scope`. |
| `value` | `JSON` | Required. Passes the definition's `schema`. At most `settings.value-max-bytes` bytes as compact JSON. |
| `createdAt`, `updatedAt`, `createdBy`, `updatedBy` | audit fields | Implicit, as every system collection (slice 03 R2). |

A `setting_platform_value` row has the same `key` and `value` rules, `scope` `platform` or
`tier`, and for `tier` a reference to a `tier` row (Q28).

A write to an existing natural key replaces the value. Every committed write gets a
`ConfigChanged`: tenant, profile and user values through slice 03's write pipeline, with a
version (history and broadcast come with `kind: config`); (review 2026-11-01) platform-level
values through the settings write path, with one platform `ConfigChanged` on
`kn.config.setting-platform-values.changed` (spec 05 C27, Q24) and no version: their history is
deferred (Q25).

Write checks, in this order. The `/api/admin/settings` and `/api/me/settings` handlers run
steps 1–5 before they call the write pipeline. On generic CRUD the route check (slices 08 and
10) first requires `VIEW_SETUP` for any `setting-values` write, so a caller without setup access
is refused before the body is read; then a validator hook bound to `setting-values` runs the same
function. The first failing check decides the response (error
table below), except that step 6 reports every failing schema keyword in one response:

1. The caller is signed in.
2. The key exists. For `/api/me/settings/{key}` it must also be `client` and `userEditable`.
3. The scope is in `allowedScopes`.
4. The caller holds the permission for the scope (read and write API contract). The body is
   not read before this check (R2).
5. (revised 2026-11-01) The scope id exists: the tier code names a `tier` row (codes are
   stored upper case; a code in the path or body is upper-cased before the lookup, so
   `/tiers/professional` names `PROFESSIONAL`, follow-up 2026-11-01); the profile or user belongs to the caller's tenant (the composite
   foreign key backs this check, Q26).
6. The value is at most `settings.value-max-bytes` bytes, then passes the schema, then (build
   2026-11-01) the check its schema names in `x-kn-check` (Definition contract).
7. (revised 2026-11-01) The write and its `ConfigChanged` outbox row commit in one
   transaction: a `TenantTx` through slice 03 stages 10–13 for tenant, profile and user values,
   with their version; (review 2026-11-01) a `PlatformTx` for platform-level values, which
   enqueues a platform event (`enqueue_platform`, spec 05 C25) and writes no version (Q25).

### Storage (kn-core migration `NNNN_settings.sql`)

(revised 2026-11-01) Kelta Next has its own database and schema (spec 02 C8, C9). Spec 02's
`0001` creates only `tenant`; every other table arrives with the slice that first uses it
(spec 02 Q7). This slice's migration is the migration head + 1 when it is built, so it follows
slice 03's; no number is fixed here. The tables follow spec 02's schema conventions: `uuid` ids
generated by the application (UUIDv7) with no column default, `tenant_id uuid NOT NULL
REFERENCES tenant(id)` on the tenant table, `text` with a `CHECK` where a length matters,
`timestamptz`, `jsonb`, no Postgres `ENUM` types, `created_at` defaulting to `now()` and
`updated_at` set by the application. The package collection file for `setting-values` declares
the same columns as `setting_value`; slice 03's package checks compare the two.

```sql
-- Platform table (Q28): the tier list is data. The Phase 2 `tiers` catalog extends this table.
CREATE TABLE tier (
  id          uuid PRIMARY KEY,
  code        text NOT NULL UNIQUE CHECK (code ~ '^[A-Z][A-Z0-9_]{0,63}$'),
  label       text NOT NULL CHECK (char_length(label) <= 200),
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL
);

-- Platform table.
CREATE TABLE setting_definition (
  id                uuid PRIMARY KEY,
  key               text NOT NULL UNIQUE CHECK (char_length(key) <= 128),
  label             text NOT NULL CHECK (char_length(label) <= 200),
  description       text NOT NULL DEFAULT '' CHECK (char_length(description) <= 2000),
  category          text NOT NULL CHECK (char_length(category) <= 100),
  schema            jsonb NOT NULL,
  default_value     jsonb NOT NULL,
  allowed_scopes    jsonb NOT NULL CHECK (jsonb_typeof(allowed_scopes) = 'array'
                      AND jsonb_array_length(allowed_scopes) > 0),   -- names checked by the loader
  exposure          text NOT NULL CHECK (exposure IN ('client','admin','platform')),
  write_permission  text NOT NULL DEFAULT 'CUSTOMIZE_APPLICATION'
                      CHECK (char_length(write_permission) <= 100),
  user_editable     boolean NOT NULL DEFAULT false,
  protected         boolean NOT NULL DEFAULT false,
  secret            boolean NOT NULL DEFAULT false CHECK (NOT secret),
  restart_required  boolean NOT NULL DEFAULT false CHECK (NOT restart_required),
  owner             text NOT NULL CHECK (owner = 'core' OR owner LIKE 'module:%'),
  created_at        timestamptz NOT NULL DEFAULT now(),
  updated_at        timestamptz NOT NULL
);

-- Platform table: platform values and tier values.
CREATE TABLE setting_platform_value (
  id          uuid PRIMARY KEY,
  scope       text NOT NULL CHECK (scope IN ('platform','tier')),
  tier_id     uuid REFERENCES tier (id),            -- set only for scope 'tier'
  key         text NOT NULL CHECK (char_length(key) <= 128),
  value       jsonb NOT NULL,                       -- JSON null is a value; SQL NULL is never stored
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL,
  created_by  uuid, updated_by uuid,                -- the platform admin; no foreign key: users are tenant rows
  CHECK ((scope = 'tier') = (tier_id IS NOT NULL)),
  UNIQUE NULLS NOT DISTINCT (scope, tier_id, key)   -- PostgreSQL 15+ (spec 02 supported servers)
);

-- Tenant table: tenant, profile and user values.
CREATE TABLE setting_value (
  id          uuid PRIMARY KEY,
  tenant_id   uuid NOT NULL REFERENCES tenant (id), -- ON DELETE RESTRICT (spec 02 Q11)
  scope       text NOT NULL CHECK (scope IN ('tenant','profile','user')),
  profile_id  uuid,                                 -- not in Phase 1 (Q29)
  user_id     uuid,                                 -- not in Phase 1 (Q29)
  key         text NOT NULL CHECK (char_length(key) <= 128),
  value       jsonb NOT NULL,                       -- JSON null is a value; SQL NULL is never stored
  created_at  timestamptz NOT NULL DEFAULT now(),
  updated_at  timestamptz NOT NULL,
  created_by  uuid, updated_by uuid,                -- audit columns as slice 03 defines them
  CHECK ((scope = 'profile') = (profile_id IS NOT NULL)),
  CHECK ((scope = 'user')    = (user_id IS NOT NULL)),
  UNIQUE NULLS NOT DISTINCT (tenant_id, scope, profile_id, user_id, key),
  FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id),       -- Q26; not in Phase 1 (Q29)
  FOREIGN KEY (tenant_id, user_id)    REFERENCES platform_user (tenant_id, id)  -- Q26; not in Phase 1 (Q29); table name as slice 03/06 fix it
);
```

RLS (spec 02 policy contract): `tier`, `setting_definition` and `setting_platform_value` are
platform tables, with RLS enabled and forced and no policy, so a `TenantTx` reads nothing from
them. `setting_value` is a tenant table with the `tenant_isolation` policy. Its unique index
leads with `tenant_id`, so a tenant snapshot load is one index range scan.

(revised 2026-11-01) The tier list is data (Q28): today's four are platform content of core's
package (`platform/tiers.json`, spec 03 C33), applied by `migrate`. (review 2026-11-01) Tiers
change only through `migrate` until the Phase 2 `tiers` catalog; no API or operator writes a
`tier` row. Seeded
`tier` and definition rows get UUIDv7 ids when first inserted and are matched by natural key
(`code`, `key`) afterwards; no id is a fixed literal (spec 02 C10, C14). Profile and user values
reference their parent by composite foreign key (spec 02 convention 3, Q26), `ON DELETE
RESTRICT`: slice 06's delete of a profile or user removes its values first, through the write
pipeline, so each removal is versioned and broadcast. `profile` and `platform_user` exist by
then: slice 03's migration creates them (spec 03 Q17).

#### Mapping from today's tables (Phase 7 converter)

(new 2026-11-01) What `kn-migrate-from-kelta` writes into each table (spec 02 C9):

| kn table | From today's Kelta | Converter |
|---|---|---|
| `tier` | nothing: today's tiers are code (`RC/model/system/CoreSystemCollections.java:34-37`; `W/service/TenantTierQuotas.java:18-32`) | not converted; `migrate` seeds it. A tenant's `edition` (a tier code on `tenant`, added by slice 03's migration, spec 03 Q17) names the `tier` row with that code; blank or unknown → `tenancy.default-tier` (R5) |
| `setting_definition` | nothing: definitions come from core's and modules' packages | not converted; `migrate` writes them |
| `setting_platform_value` | nothing per tenant: platform values are today's environment variables and code defaults (Appendix A); tier values are code (`W/service/TenantTierQuotas.java:62-141`, B.3) | not part of the per-tenant run; B.5 step 5 sets platform values once per deployment, and the Phase 2 `tiers` catalog seeds tier values |
| `setting_value` | `tenant.settings` keys (B.2), `tenant.limits` overrides (B.3), the B.1 columns that become settings | per tenant (B.5): new UUIDv7 ids, `tenant_id` from the converter's tenant id map, scope `tenant`. Today has no profile or user values |

### Resolution contract

```text
effective(key, context):
  definition = registry.definition(key)               -- unknown key: NotFound
  for scope in [user, profile, tenant, tier, platform]:
    if scope not in definition.allowedScopes: continue
    id = context.id(scope)                            -- none: skip (e.g. no user)
    if id is none: continue
    if a value exists at (scope, id, key):
      return (value, source = {scope, scopeId: id})
  return (definition.default, source = {scope: "default"})
```

- The order is fixed. A definition can only narrow it with `allowedScopes`.
- A value replaces the whole value below it. Objects and arrays never merge (C2).
- No value means inherit. A stored JSON `null` is a value, and only a schema that allows `null`
  accepts it (C13).
- The context comes from the request: the tenant from the `TenantTx` binding, the tier from the
  tenant's edition through the `TenantTierSource` port (blank or unknown → the platform setting
  `tenancy.default-tier`, seeded `PROFESSIONAL`, R5; revised 2026-11-01, Q28), the profile and
  user from the principal. A module's service principal has no profile or user.
- With no tenant bound (migrate job, platform jobs), only `platform` and the default apply.
- (revised 2026-11-01) Platform and tier values come from the registry, tenant and profile
  values from the tenant snapshot, user values from the user cache. A tenant's values apply to
  that tenant only. An operator tenant, if slice 06 creates one, is an ordinary tenant here: its
  values never apply to another tenant.

### Cache and invalidation contract

The settings caches follow slice 03's `ConfigChanged` contract (registry rule, startup, missed
events, idempotency, local echo); this section adds what is specific to settings.

- **How a tenant request sees platform data** (new 2026-11-01). Definitions, platform values,
  tier values and the tier list are platform tables with no policy, so a `TenantTx` reads
  nothing from them (spec 02 convention 5). A tenant request never reads them from the database.
  It reads the registry in memory. Core fills the registry in a `PlatformTx`
  (`db.begin_platform("settings.registry")`) at startup and again in its config-event handler
  when a platform `ConfigChanged` for one of its resources arrives (Q24; spec 05 C27); that
  handler is the only code that replaces it (agent guide rule 3). kn-edge and kn-identity fill
  theirs through the internal layers endpoint, which core answers (fix 2026-11-01, §9 item 14)
  from the database, not from its own registry.
- **Registry.** Definitions, platform values, tier values and the tier list, in one immutable
  map held by a `ConfigRegistry` (slice 03). A slice 01 startup task subscribes, then loads it
  (core: under `PlatformTx`; kn-edge and kn-identity: through the internal layers endpoint); the
  process is not ready until it has loaded once. Before that, a lookup of a
  core key returns the default compiled into the binary (core's metadata package is embedded,
  slice 03) with source `default`.
- **Tenant snapshot.** One tenant's tier, tenant values and profile values, in a (build
  2026-11-01: small purpose-built TTL map, not `moka`; §9) cache keyed by tenant id: capacity `settings.cache.max-tenants`, time to live
  `cache.backstop-ttl-seconds`. The first lookup for a tenant loads it (core: in that tenant's
  `TenantTx`, from `setting_value` only) with single flight (one query; concurrent lookups wait
  for the same load). (build 2026-11-01) The tenant's `TenantScope` (its data schema) comes from
  a `TenantScopes` port: slice 06's tenant registry implements it; until then
  `core_settings::TenantTable` reads the `tenant` row in a `PlatformTx`.
- **User values.** Cut by spec p2/23 C3: nothing caches one, and the two `/api/me` reads load them
  in the request. The design was a `moka` cache keyed by (tenant id, user id): capacity
  `settings.cache.max-users`, same time to live. A user with no values caches an empty map.
- **Lookups are memory only.** A hit does no I/O and does not await (latency budget).
- **Rule 3.** Only two code paths change the caches: `apply(&ConfigDelivery, …)` (slice 03),
  which removes entries or replaces the registry, and the read-through loader, which only fills
  an absent entry. The cache types expose no other mutating method, so a request handler cannot
  change them (a compile-fail test checks this, C9).
- **Events.** Slice 03's generic `ConfigChanged`, ids only, enqueued in the write's
  transaction: by write-pipeline stage 12 for `setting-values`, by the settings write path for
  platform-level values, by `migrate` for definitions and tiers. (review 2026-11-01) There is
  one `ConfigChanged` type. A change to platform data is a platform event (spec 05 C27):
  envelope `tenantId` `null`, no `X-Tenant-Id`, subject `kn.config.<resource>.changed`. The
  settings handler is bound in `main()` to the collections `setting-values` and `tenants` and
  the platform resources `setting-platform-values`, `setting-definitions` and `tiers` (spec 03
  C21), and subscribes to `kn.config.<name>.>` for each, which receives both tenant and platform
  events:

  | Subject | Sent when | The handler |
  |---|---|---|
  | `kn.config.setting-values.changed.<tenantId>` | a tenant, profile or user value of that tenant changes | drops that tenant's snapshot and its user entries |
  | `kn.config.setting-platform-values.changed` (platform event) | a platform or tier value changes | reloads the registry |
  | `kn.config.setting-definitions.changed` (platform event) | `migrate` applies a definition | reloads the registry |
  | `kn.config.tiers.changed` (platform event) | `migrate` (or, from Phase 2, the `tiers` catalog) changes a `tier` row | reloads the registry; drops every snapshot, because a snapshot holds its tenant's tier |
  | `kn.config.tenants.changed.<tenantId>` | a tenant row changes, for example its edition | drops that tenant's snapshot, because the snapshot holds the tier |
  | (a `reloaded` delivery, slice 03 "missed events") | the consumer reconnected or saw a sequence gap | drops every snapshot and user entry; reloads the registry |

  Every process with a settings cache receives them as a broadcast, not a queue group: every
  core replica, kn-edge and kn-identity. Consumers reload from the database, so an event never
  carries a value and event order does not matter.
  Core follows the five settings resources on a dedicated configuration subscription as
  well as the ordinary dispatcher, so queued metadata handlers cannot delay settings
  invalidation beyond R8. Both paths use the same settings handler and shared cache; the
  ordinary dispatcher continues to handle committed local echoes and full reloads. The
  settings subscription has its own reconnect/reload handling and is supervised alongside
  the ordinary and authorization-generation subscriptions. It does not run authorization
  handlers or change the primary follower's readiness and loss authority.
  `settings::it::settings_converge_while_the_primary_config_handler_is_blocked` verifies
  tenant write, delete and platform write convergence while the ordinary handler is blocked.
- **Stale fill guard.** Each tenant has an epoch counter. `apply` increments it before it
  removes the entry. A load that started under an older epoch drops its result and loads again,
  so a load that raced a write never sticks (C12).
- **Read-after-write.** After the write commits, the writing request calls `apply` with
  `local_echo(receipt)` (slice 03), so the next read on this pod already sees the value. The
  later NATS delivery of the same event is skipped by its `eventId` (slice 03 idempotency).
- **Reconnect.** A NATS reconnect produces the `reloaded` delivery, because events sent while
  disconnected are lost (`kn-dev/spikes/h-no-redis/RESULT.md:154-158`, `:259`).
- **Backstop.** Entries expire after `cache.backstop-ttl-seconds` (600); the registry reloads on
  the same period. A lost event is therefore stale for at most that long.
- **Bootstrapping the loader.** The loader's own transactions take `db.*` timeouts from the
  registry's platform layer, else the compiled-in default, never from a tenant snapshot.
- Changing `settings.cache.max-tenants` or `settings.cache.max-users` rebuilds that cache empty.

### Read and write API contract

| Method | Path | Caller needs | Does |
|---|---|---|---|
| GET | `/api/me/settings` | signed in (portal users included) | Effective values of every `client` setting for the caller. Optional `filter[key][in]=a,b`. |
| GET | `/api/me/settings/{key}` | signed in | One `client` setting. Any other key: 404 `NOT_FOUND`, so admin keys cannot be probed. |
| PUT, DELETE | `/api/me/settings/{key}` | signed in; the setting is `client`, `userEditable` and allows `user` | The caller's own user value. Never built: `/api/me/setting-values` (spec p2/23 C1). |
| GET | `/api/admin/settings` | `VIEW_SETUP` | Every `client` and `admin` setting (and `platform` ones for platform admins), effective at tenant level, with source and definition. Filters `filter[key][in]`, `filter[category][eq]`. |
| GET | `/api/admin/settings/{key}` | `VIEW_SETUP`; a platform admin for `platform` exposure (anyone else: 404) | One setting with its `chain`. `?profileId=` and `?userId=` preview those scopes. |
| PUT, DELETE | `/api/admin/settings/{key}/tenant` | `writePermission`; plus the platform-admin grant when `protected` (revised 2026-11-01) | The tenant value. |
| PUT, DELETE | `/api/admin/settings/{key}/profiles/{profileId}` | `writePermission`; plus the platform-admin grant when `protected` (revised 2026-11-01) | A profile value. Never built: `POST /api/admin/setting-values` with `scope: profile` (spec p2/23, p2/40 A20). |
| PUT, DELETE | `/api/admin/settings/{key}/users/{userId}` | `MANAGE_USERS` | A user value. Cut: no admin reaches one (spec p2/23 C2). |
| PUT, DELETE | `/api/admin/settings/{key}/tiers/{tier}` | platform admin | A tier value: a `setting_platform_value` row, written in a `PlatformTx` (revised 2026-11-01). `{tier}` is a tier code. |
| PUT, DELETE | `/api/admin/settings/{key}/platform` | platform admin | The platform value: a `setting_platform_value` row, written in a `PlatformTx` (revised 2026-11-01). |
| GET, POST, PATCH, DELETE | `/api/setting-values`, `/api/setting-values/{id}` | reads: `VIEW_SETUP`; writes: `VIEW_SETUP` at the route check, then as the matching `/api/admin/settings` write | Generic CRUD (slice 03) with the same write checks. (revised 2026-11-01) The collection holds only tenant, profile and user values: a `platform` or `tier` scope fails validation (400, constraint `enum`). Reads leave out values of `platform`-exposure settings for anyone but a platform admin. |
| GET, POST | `/api/setting-values/{id}/_history`, `/_history/{version}`, `/_diff`, `/_revert` | as a read of the value; `_revert` as a write | Slice 03 history (metadata contract item 5): who changed a setting, when, and from what. |

(revised 2026-11-01) There is no `/api/setting-definitions` route (Q27). Definitions are a
platform table; every item of `/api/admin/settings` carries its definition, served from the
registry.

`admin` and `me` are already reserved first segments under `/api`
(`W/interceptor/GatewayStaticRoutes.java:35-39`), so no tenant collection can shadow these paths.
Portal users never reach `/api/admin/**` (R13). Tenant, profile and user writes act on the
caller's own tenant; there is no tenant id in the path (R4). (revised 2026-11-01) Platform and
tier writes act on the platform table `setting_platform_value`: the handler checks the
platform-admin grant, then opens a `PlatformTx` (spec 02: a platform-scoped request opens a
`PlatformTx`). No tenant transaction can reach those rows. How a platform admin sets a protected
value of another tenant is slice 06's question (Q23).

Write body: `{"data": {"type": "setting-values", "attributes": {"value": <JSON>}}}`. A `PUT`
answers `200` with the same document a `GET` of that setting returns (read-after-write, R9). A
`DELETE` answers `204`, also when nothing was stored.

Read document (`GET /api/admin/settings/query.page-size.default?profileId=…`):

```json
{
  "data": {
    "type": "effective-settings",
    "id": "query.page-size.default",
    "attributes": {
      "key": "query.page-size.default",
      "value": 50,
      "source": {"scope": "tenant", "scopeId": "<tenant id>"},
      "chain": [
        {"scope": "profile",  "scopeId": "<profile id>", "set": false},
        {"scope": "tenant",   "scopeId": "<tenant id>",  "set": true, "value": 50},
        {"scope": "tier",     "scopeId": "PROFESSIONAL", "set": false},
        {"scope": "platform", "scopeId": "platform",     "set": true, "value": 25},
        {"scope": "default",  "value": 20}
      ],
      "definition": {
        "label": "Default page size", "description": "…", "category": "query",
        "schema": {"type": "integer", "minimum": 1, "maximum": 1000},
        "default": 20, "allowedScopes": ["platform", "tier", "tenant", "profile", "user"],
        "exposure": "client", "writePermission": "CUSTOMIZE_APPLICATION",
        "userEditable": true, "protected": false, "owner": "core"
      }
    }
  },
  "meta": {"requestId": "…"}
}
```

`/api/me/settings` items carry `key`, `value` and `source` only. The `chain` lists only allowed
scopes, in resolution order, then the default. Scopes the context has no id for (no `userId`
given) are left out.

Errors (envelope as slice 08 defines it; `meta.requestId` on every error). (follow-up 2026-11-01)
A validation failure has the record API's field-error shape (spec 03 R10): `code` is the
constraint, title `Validation Error`; there is no `meta.constraint`. One renderer serves both.

| Case | Status | `code` | `source` |
|---|---|---|---|
| not signed in | 401 | `UNAUTHORIZED` | — |
| unknown key; on `/api/me/settings` a key that is not `client` (and, for a write, not `userEditable` or without the `user` scope); on `/api/admin/settings` a `platform`-exposure key for anyone but a platform admin | 404 | `NOT_FOUND` | `parameter: key` |
| scope not in `allowedScopes` | 400 | `SCOPE_NOT_ALLOWED` (new) | `parameter: scope` |
| tier code that names no `tier` row (revised 2026-11-01) | 400 | `enum` | `parameter: tier` |
| profile or user not in the caller's tenant | 404 | `NOT_FOUND` | `parameter: profileId` / `userId` |
| caller lacks the permission | 403 | `FORBIDDEN` | — |
| body is not a JSON:API document with `attributes.value` | 400 | `INVALID_PAYLOAD` | — |
| value larger than `settings.value-max-bytes` | 400 | `maxBytes` (new) | `pointer: /data/attributes/value` |
| value fails the schema (one error per failing keyword) | 400 | the constraint, see below | `pointer: /data/attributes/value` + the instance location |
| generic CRUD on `setting-values` with scope `platform` or `tier` (revised 2026-11-01: was 403 for anyone but a platform admin) | 400 | `enum` | `pointer: /data/attributes/scope` |

Schema keyword → constraint `code`: `type` → `type`, or `nullable` when the value is `null`;
`enum`, `const` → `enum`; `minimum`, `exclusiveMinimum` → `minValue`; `maximum`,
`exclusiveMaximum` → `maxValue`; `minLength`, `maxLength`, `pattern` → the same name; `format`,
`multipleOf`, `required`, `additionalProperties`, `minItems`, `maxItems`, `uniqueItems` → the same
name (new constraint values). `meta.setting` carries the key. Example: a value `"abc"` for an
integer setting gives pointer `/data/attributes/value`, code `type`; an item `5` in an array
setting whose items need minimum 10 gives pointer `/data/attributes/value/2`, code `minValue`.

### Internal layers endpoint and the `kn-settings` client

kn-edge and kn-identity run their own request paths and have no database access to core's
tables. (review 2026-11-01) kn-identity writes no core table, the outbox included, until slice
09a decides how it reaches core's data (spec 05 Q4); it reads settings only through this
endpoint. They load through core:

- `GET /internal/settings/layers?prefix=edge.&prefix=identity.` → the definitions with those key
  prefixes, their platform values and tier values.
- `GET /internal/settings/layers?tenantId=<id>&prefix=…` → also that tenant's tier id, tenant
  values and profile values (profile values not in Phase 1, Q29).
- `GET /internal/settings/users/{userId}?tenantId=<id>&prefix=…` → that user's values (not in
  Phase 1, Q29).

(fix 2026-11-01, §9 item 14; was: the platform layers from core's registry and a tenant's from
its snapshot) Core answers from the database: the platform layers in one `PlatformTx`
(`settings.registry`), a tenant's layer in a `TenantTx` for the tenant named in the request,
never from its registry or snapshot cache. A caller reads the layers when a `ConfigChanged`
reaches it, and the outbox sends that event only after the write committed, so the database
always has the write; core's registry may not have applied the same event yet. The read runs
under core's request deadline `api.request-timeout-seconds` (`503` past it, agent guide rule 8).
The calling process never touches core's tables.

The endpoint is internal only (never routed by the edge) and authenticated as every internal call
(Q6). `kn-settings` loads through it, caches exactly as core does, subscribes to the same
subjects and resolves with the same code. A process asks only for the prefixes it owns plus the
`client` core settings it needs. Platform and tenant modules do not cache settings: under
protocol v2 core sends each invocation the module's resolved values (ROADMAP → Module protocol
v2), and core resolves them with the same crate (Phase 4). Contracts in kn-protocol (§7).

### Seeded definitions (this slice)

All `owner: core`, seeded from core's platform content `platform/setting-definitions.json`
(review 2026-11-01; spec 03 C33). Defaults equal today's values (cited) or slice 01 / 02 / 05
proposals. (revised 2026-11-01) The `db.*` origins cite spec 02 Q4, its timeout question since
the rewrite. `tenancy.default-tier` (Q28) and the two `users.*` defaults are new: spec 03 Q24
moves those values from code to settings. The four tiers are platform content
`platform/tiers.json`, written into the `tier` table, not defined in code. (review 2026-11-01)
The `events.*` rows are spec 05's keys (its Settings); stream keys use the stream's lower-case
slug (`KELTA_RECORDS` → `kelta-records`), and a module's streams take keys in the module's own
namespace. Spec 05's `events.consumer.*` keys come with the first work consumer (A.8).

| Key | Schema | Default | Scopes | Exposure | Read by | Origin |
|---|---|---|---|---|---|---|
| `db.tenant-tx.statement-timeout-ms` | integer 100–600000 | 30000 | P T N, protected | admin | kn-db `begin_tenant` | slice 02 Q4 |
| `db.platform-tx.statement-timeout-ms` | integer 100–3600000 | 120000 | P | platform | kn-db `begin_platform` | slice 02 Q4 |
| `db.idle-in-transaction-timeout-ms` | integer 1000–600000 | 60000 | P | platform | kn-db | slice 02 Q4 |
| `db.migrate.lock-timeout-ms` | integer 100–600000 | 10000 | P | platform | `kn-core migrate` (reads it once the settings migration is applied, else the default) | slice 02 Q4 |
| `db.pool.acquire-timeout-ms` | integer 100–120000 | 20000 | P | platform | kn-db pool acquire | `spring.datasource.hikari.connection-timeout` |
| `service.shutdown.drain-delay-ms` | integer 0–60000 | 5000 | P | platform | kn-service | slice 01 Q4 |
| `service.shutdown.deadline-ms` | integer 1000–300000 | 30000 | P | platform | kn-service | slice 01 Q4; keep below the pod grace period (slice 01 Q12) |
| `service.health.check-timeout-ms` | integer 100–30000 | 2000 | P | platform | kn-service | slice 01 Q4 |
| `service.startup.backoff-initial-ms` | integer 100–60000 | 1000 | P | platform | kn-service | slice 01 Q4 (today 2000, Q13) |
| `service.startup.backoff-max-ms` | integer 1000–300000 | 30000 | P | platform | kn-service | slice 01 Q4; `kelta.gateway.bootstrap-retry.max-delay-ms` |
| `service.log-filter` | string, `tracing` EnvFilter syntax, at most 1024 characters (build 2026-11-01: `x-kn-check` `log-filter`) | `info` | P | platform | kn-telemetry (reloadable filter) | slice 01 Q8; `KN_LOG` stays a startup override |
| `telemetry.traces.sample-ratio` | number 0–1 | 1.0 | P | platform | kn-telemetry | `management.tracing.sampling.probability` |
| `cache.backstop-ttl-seconds` | integer 10–86400 | 600 | P | platform | every NATS-invalidated cache | `W/cache/WorkerCacheManager.java:50` (10 min); spike h |
| `query.page-size.default` | integer 1–1000 | 20 | P T N R U, `userEditable` (spec p2/23) | client | slice 08 (clamped to `query.page-size.max-http`) | `RC/query/Pagination.java:38` |
| `query.page-size.max-http` | integer 1–1000 | 200 | P T | client | slice 08 | `RC/query/Pagination.java:62` |
| `query.page-size.max-internal` | integer 1–10000 | 1000 | P | platform | slice 08 | `RC/query/Pagination.java:50` |
| `settings.value-max-bytes` | integer 1024–1048576 | 65536 | P | platform | this slice | new (C19) |
| `settings.cache.max-tenants` | integer 100–1000000 | 10000 | P | platform | this slice | new |
| `settings.cache.max-users` | integer 100–10000000 | 100000 | P | platform | cut: no user cache (spec p2/23 C3) | new |
| `tenancy.default-tier` | string, a `tier` code (build 2026-11-01: `x-kn-check` `tier-code`, the code names a `tier` row) | `PROFESSIONAL` | P | platform | slice 03's defaults stage for a new tenant's `edition`, wired by this slice (spec 03 Q24, C32); `TenantTierSource` for a tenant whose edition is blank or unknown | `RC/model/system/CoreSystemCollections.java:34-37`; `W/service/TenantTierQuotas.java:18-32` (today constants); new key, Q28 |
| `users.locale.default` | string, at most 35 characters, pattern `^[a-z]{2,3}(_[A-Z]{2})?$` | `en_US` | P N | admin | slice 03's defaults stage for a new user's `locale`, wired by this slice (spec 03 Q24, C32, R14) | `users.locale` default today; new key (revised 2026-11-01) |
| `users.timezone.default` | string, at most 64 characters (build 2026-11-01: `x-kn-check` `time-zone`, an IANA time zone name) | `UTC` | P N | admin | slice 03's defaults stage for a new user's `timezone`, wired by this slice (spec 03 Q24, C32, R14) | `users.timezone` default today; new key (revised 2026-11-01) |
| `metadata.validation.regex-backtrack-limit` | integer 1000–100000000 | 1000000 | P | platform | slice 03's `pattern` check (`fancy-regex` backtrack limit) | new (review 2026-11-01, spec 03 Q16); `fancy-regex`'s own default |
| `events.max-payload-bytes` | integer 0–67108864 | 0 | P | platform | slice 05 slim rule; 0 = the server's `max_payload` minus 65 536 bytes | `kelta.nats.max-event-payload-bytes` (spec 05 Q23; review 2026-11-01) |
| `events.outbox.relay.tasks` | integer 1–64 | 4 | P | platform | slice 05 relay: drain tasks per process | spec 05 Q4 (review 2026-11-01) |
| `events.outbox.relay.batch-size` | integer 1–10000 | 500 | P | platform | slice 05 relay: rows per drain iteration | spec 05 (review 2026-11-01) |
| `events.outbox.relay.poll-ms` | integer 10–60000 | 100 | P | platform | slice 05 relay: poll fallback | spec 05 Q8 (review 2026-11-01) |
| `events.outbox.relay.ack-timeout-ms` | integer 100–60000 | 5000 | P | platform | slice 05 relay: per publish ack | spec 05 C14 (review 2026-11-01) |
| `events.outbox.relay.idle-in-transaction-timeout-ms` | integer 1000–600000 | 15000 | P | platform | slice 05 relay transaction guard | spec 05 C14 (review 2026-11-01) |
| `events.outbox.stats-interval-ms` | integer 1000–600000 | 15000 | P | platform | slice 05 relay: queue-depth gauges | (build 2026-11-01) slice 05 built it as a compiled default; A.8 missed it |
| `events.broadcast.idle-heartbeat-ms` | integer 1000–60000 | 5000 | P | platform | slice 05 broadcast consumer | spec 05 C17 (review 2026-11-01) |
| `events.subscribe.retry-ms` | integer 100–60000 | 5000 | P | platform | slice 05: retry of a failed subscribe at startup | today 5 s (spec 05 R18; review 2026-11-01) |
| `events.stale-filter.max-records` | integer 1000–10000000 | 100000 | P | platform | slice 05 `StaleFilter` | spec 05 Q33 (review 2026-11-01) |
| `events.stream.kelta-records.max-age-ms` | integer 60000–31536000000 | 86400000 | P | platform | slice 05 `provision-streams` | today 24 h (spec 05 R13; review 2026-11-01) |
| `events.stream.kelta-records.duplicate-window-ms` | integer 1000–31536000000 (build 2026-11-01: `x-kn-check` `window-of` `max-age-ms`, at least 2 min, or the max age when that is shorter) | 120000 | P | platform | slice 05 `provision-streams` | today 2 min (spec 05 R13; review 2026-11-01) |
| `events.stream.kn-config.max-age-ms` | integer 60000–31536000000 | 86400000 | P | platform | slice 05 `provision-streams` | spec 05 Q9 (review 2026-11-01) |
| `events.stream.kn-config.duplicate-window-ms` | integer 1000–31536000000 (as above) | 120000 | P | platform | slice 05 `provision-streams` | spec 05 (review 2026-11-01) |
| `events.stream.kn-inval.max-age-ms` | integer 60000–31536000000 | 300000 | P | platform | slice 05 `provision-streams` | spec 05 Q9 (review 2026-11-01) |
| `events.stream.kn-inval.duplicate-window-ms` | integer 1000–31536000000 (as above) | 120000 | P | platform | slice 05 `provision-streams` | spec 05 (review 2026-11-01) |

Scopes: P platform, T tier, N tenant, R profile, U user. Cross-setting rules (a default page size
above the HTTP maximum) are not schema rules: the consumer clamps.

### Latency budget

| Path | Budget (p99) | Checked by |
|---|---|---|
| Warm lookup (registry or snapshot hit) | ≤ 2 µs, no I/O, no await | `kn_settings::bench::resolve_warm` (criterion, CI gate) |
| Cold tenant snapshot load, 1,000 values in the tenant | ≤ 20 ms | (build 2026-11-01) `kn_core::settings::it::cold_load_p99` |
| Write commit → new value visible in every subscribed process | ≤ 1 s | `settings-propagation.sh`; (build 2026-11-01) `kn_core::settings::it::two_instances_see_write_within_budget`. Spike h measured 3 ms p99 staleness with invalidation (`kn-dev/spikes/h-no-redis/RESULT.md:243-245`); spike j's relay target is p99 < 100 ms (ROADMAP → Phase 0, spike j). |
| `GET /api/me/settings/{key}` inside core | ≤ 5 ms | Phase 7 replay |
| Settings reads on any request | ≤ 1 % of that endpoint's p50 | Phase 7 compare (ROADMAP → Risks, "Settings / catalog resolution") |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant's settings are stored per tenant, survive restarts and read back exactly as written: JSON strings, numbers, booleans, arrays and objects keep their types. | `UI/hooks/useTenantSettings.ts:50-73`; `RC/model/system/CoreSystemCollections.java:42-43`; `MIG/V1__baseline.sql:2532-2556` (`settings jsonb`) |
| R2 | A caller without the required permission cannot change a tenant-level setting. The answer is `403` and nothing is stored. The permission is checked before the body is validated. | `G/authz/RouteAuthorizationFilter.java:328-339`; `W/controller/GovernorLimitsController.java:94-113`, `:195`, `:235` |
| R3 | An anonymous caller never reads a setting. The anonymous `/api/tenants` view carries only `name` and `slug`: never settings, limits, edition or the IP allowlist. | `G/authz/RouteAuthorizationFilter.java:505-528`, `:551-555` |
| R4 | A signed-in caller sees only its own tenant. A request for another tenant's row answers `404`, not `403`, so it does not confirm the id exists. Settings of one tenant never appear in another. | `G/authz/RouteAuthorizationFilter.java:341-351`, `:486-503` |
| R5 | The tier is the tenant's edition: `FREE`, `PROFESSIONAL`, `ENTERPRISE` or `UNLIMITED`, default `PROFESSIONAL`. A blank or unknown edition, and a tenant with no row, resolve as `PROFESSIONAL`. (revised 2026-11-01: kept as data, Q28: the four tiers are seeded `tier` rows and the fallback is the platform setting `tenancy.default-tier`, seeded `PROFESSIONAL`.) | `RC/model/system/CoreSystemCollections.java:34-37`; `W/service/TenantTierQuotas.java:18-32`; `W/controller/GovernorLimitsController.java:290-296` |
| R6 | A tier change names one of the four tiers. A missing or blank tier answers `400`, title `Missing tier`, code `MISSING_TIER`; an unknown one answers `400`, title `Invalid tier`, code `INVALID_TIER`. The value is trimmed and case-insensitive. The permission check runs first. | `W/controller/GovernorLimitsController.java:190-209`; `kelta-platform/runtime/runtime-jsonapi/src/main/java/io/kelta/jsonapi/JsonApiResponseBuilder.java:126-135` (code derived from the title) |
| R7 | A lower scope's value wins over a higher scope's value key by key; a key without a lower value keeps the higher one. Today this holds for tenant overrides over tier defaults, for a tenant's alert webhook over the platform fallback, and for a tenant's AI config over the global row. | `W/service/TenantTierQuotas.java:144-158`; `W/service/availability/WebhookAlertSender.java:106-121`; `AI/controller/AiConfigController.java:27-38` |
| R8 | A change is visible on every pod at the next read. The writer evicts its own cache and broadcasts `kelta.config.feature.changed.<tenantId>`; every worker pod evicts on that subject. Without an event, a cached value lives at most 10 minutes. | `W/controller/GovernorLimitsController.java:216-217`, `:241-248`; `W/listener/SystemFeatureCacheInvalidationListener.java:36-56`; `W/config/NatsSubscriptionConfig.java:174-176`; `W/cache/WorkerCacheManager.java:50` |
| R9 | A write answers with the new state (read-after-write on the writing pod). | `W/controller/GovernorLimitsController.java:216-220`, `:250-251` |
| R10 | Seeded defaults equal today's code defaults, except where Appendix A says otherwise. | the `application.yml` files and `@Value` defaults cited per item in Appendix A |
| R11 | Feature toggles are tier defaults with tenant overrides. `FREE` has `aiEnabled` and `telehealthEnabled` false; the other tiers have them true. `GET /api/governor-limits` reports `aiEnabled` after the merge. With AI off, AI chat answers `403` `AI_DISABLED`. | `W/service/TenantTierQuotas.java:62-141`; `W/controller/GovernorLimitsController.java:170`; `AI/filter/TokenLimitFilter.java:51-58` |
| R12 | The map style defaults to `mapbox/dark-v11` when none is set. | `kelta-web/packages/components/src/detail/AddressMap.tsx:92` |
| R13 | Portal users never reach `/api/admin/**`. | `G/authz/RouteAuthorizationFilter.java:286-292` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Every configuration property becomes a bootstrap value, a setting, a credential, a module-owned setting or credential, or nothing, as Appendix A lists. | Operators: yes (environment variables go away; values move to the settings API). Clients: no | kn rules 1 and 6; ROADMAP → Unified settings |
| C2 | One precedence chain for every setting: user → profile → tenant → tier → platform → default, narrowed per definition. A value replaces the whole value below it; nothing merges. Kn-dev spec [p9/08](../p9/08-node-settings-and-branding.md) adds the `org-node` scope between profile and tenant: the caller's node path, nearest first. | yes: new scopes (profile, user, platform values in the database) | Today each feature has its own two-level fallback (R7) |
| C3 | Only defined keys can hold values. An unknown key answers `404`. A value is validated against the definition's JSON Schema; failures answer `400` with a pointer, and `code` is the constraint (spec 03 R10). Today `tenant.settings` accepts any JSON. | yes | A free-form bag has no schema, no per-key permission and no editor (`RC/model/system/CoreSystemCollections.java:42-43`) |
| C4 | A value at a scope the definition does not allow answers `400` `SCOPE_NOT_ALLOWED`. | yes (new error code) | Allowed scopes are part of each definition (ROADMAP → Unified settings) |
| C5 | Write permission is per definition: `writePermission` (default `CUSTOMIZE_APPLICATION`) for tenant and profile values, plus the platform-admin grant when `protected`, `MANAGE_USERS` for other users' values, the platform-admin grant for tier and platform values (revised 2026-11-01: the grant is whatever slice 06 defines, Q2, Q23; it is no longer "a user of the system tenant"). Today a write of `tenant.settings` through `/api/tenants/{id}` needs `MANAGE_TENANTS`, so a tenant's own admin cannot set its map token; only the portal-auth endpoint has its own gate, `MANAGE_USERS` (`W/controller/PortalAuthSettingsController.java:48`). `identity.direct-login.enabled` has platform scope only (Q20). | yes | `G/authz/RouteAuthorizationFilter.java:328-339`; the map page says "tenant admins" but demands `MANAGE_TENANTS` (`UI/App.tsx:1245-1256`) |
| C6 | New read API: `/api/me/settings` (effective `client` values for the caller) and `/api/admin/settings` (definition, effective value, source and chain). | yes (new endpoints) | The roadmap asks for "GET effective value + where it came from" |
| C7 | The `tenants.settings` and `users.settings` attributes are removed (slice 06). Their content moves to setting values and credentials at cutover (Appendix B). | yes: `GET /api/tenants/{id}` no longer returns `settings` | Q3; `users.settings` has no reader (only `W/controller/DelegatedUserAdminController.java:304` strips it) |
| C8 | Secrets are never settings. A definition with `secret: true` or `restartRequired: true` is refused at load. The secret paths of today's `tenant.settings` (`email.smtp.password`, `push.fcm.privateKey`, `push.apns.authKey`) become credentials and are never served. | yes: those values are no longer readable | kn rule 5; today any signed-in user of the tenant can read the whole bag (reference finding) |
| C9 | Every value write commits the value and its `ConfigChanged` outbox row in one transaction (revised 2026-11-01; review 2026-11-01): tenant, profile and user values, with their version, through slice 03's write pipeline in a `TenantTx`; platform and tier values through the settings write path in a `PlatformTx`, as a platform event (spec 05 C27, Q24) and with no version (the platform version table is deferred, Q25). `ConfigRegistry::apply` and the read-through fill are the only code that changes the settings caches. Today a governor write evicts its own pod, then publishes outside any transaction (`W/controller/GovernorLimitsController.java:216-217`). | no | kn rules 3 and 8 |
| C10 | Every process with a settings cache receives every change: core replicas, kn-edge and kn-identity; modules get fresh values on each invocation. A tenant's edition change drops its snapshot everywhere. Today the gateway learns of a tier change only through a `tenants` record event, which the tier write does not publish (only the limits write does). | yes: a tier change reaches the edge's budget within the latency budget | `W/controller/GovernorLimitsController.java:216-217`, `:246`; `G/listener/SystemCollectionRouteListener.java:65-69` |
| C11 | Every NATS reconnect flushes tenant snapshots and reloads the registry; a backstop TTL of `cache.backstop-ttl-seconds` (600) bounds a lost event. | no | spike h (`kn-dev/spikes/h-no-redis/RESULT.md:154-158`, `:317-319`) |
| C12 | A cache load that raced a write never sticks (per-tenant epoch). | no | Rule 3 with read-through caches |
| C13 | Delete means inherit, and `DELETE` is idempotent (`204`). A JSON `null` is stored only when the schema allows `null`; otherwise `400` constraint `nullable`. Today a `null` override is silently ignored. | yes | `W/service/TenantTierQuotas.java:151-155` |
| C14 | One row per value. Concurrent writes to different settings never lose each other. Today the UI rewrites the whole `settings` bag, so two concurrent edits of different keys lose one. | yes | `UI/hooks/useTenantSettings.ts:61-73` |
| C15 | Durations and sizes are integers with the unit in the key (`-ms`, `-seconds`, `-days`, `-bytes`), not Spring strings (`8h`, `PT2H`, `30s`, `10MB`). Lists are JSON arrays, not comma-separated strings. | Operators: yes | One term per thing; JSON Schema can bound integers |
| C16 | Latency budget (§1) holds, and lookups never do I/O on the request path. | no | ROADMAP → Risks |
| C17 | Platform operational knobs become live platform settings: database timeouts (slice 02 Q4; revised 2026-11-01, was Q5 in its first draft), shutdown and health timings (slice 01 Q4), the log filter (slice 01 Q8), the trace sample ratio, the pool acquire timeout, pagination clamps. Values that cannot change live (pool sizes, listen port, addresses needed to reach core) stay bootstrap. | Operators: yes | kn rule 6; `restartRequired` is always false |
| C18 | Map settings work: `ui.map.access-token` and `ui.map.style` are `client` settings the map component reads (Phase 2). Today the saved `map.*` values are never read; the component uses build-time variables only. | yes (from Phase 2) | `kelta-web/packages/components/src/detail/AddressMap.tsx:86-92`; no caller passes `mapboxToken` |
| C19 | A value is at most `settings.value-max-bytes` (64 KiB) as compact JSON. Today `tenant.settings` has no size limit. | yes | Snapshots are held in memory |
| C20 | (revised 2026-11-01) No API writes definitions: they come only from packages, through `migrate`, and there is no `/api/setting-definitions` route (Q27); `/api/admin/settings` items carry each definition. Generic CRUD on `setting-values` holds only tenant, profile and user values: a `platform` or `tier` scope answers `400` code `enum`. Platform and tier values are written only through `/api/admin/settings/{key}/platform` and `/tiers/{tier}`, by a platform admin. | yes | Definitions come from packages (provenance); platform and tier values are platform data (spec 02 C12) and apply to every tenant |
| C21 | kn-edge and kn-identity load settings through `/internal/settings/layers` and resolve with the shared `kn-settings` crate; modules receive resolved values per invocation (Phase 4). | no | One resolver; no database access to core tables outside core |
| C22 | (new 2026-11-01) Storage follows spec 02's conventions. Definitions, platform values, tier values and the tier list are platform tables (RLS on, no policy); tenant, profile and user values are a tenant table whose profile and user references are composite foreign keys (Q26); every id is a `uuid`. A tenant request never reads platform data from the database: it reads the registry, which core loads in a `PlatformTx` and replaces only in its `ConfigChanged` handler. Nothing belongs to a system tenant. | no | Spec 02 C8–C12, Q9; agent guide rules 3 and 4 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `kelta.config.feature.changed.<tenantId>` and `FeatureChangedPayload` | Replaced by slice 03's generic `ConfigChanged` on `setting-values` and `tenants`. Only the worker's own cache listens; the gateway listener its Javadoc names does not exist. No external poller uses it. | `W/listener/SystemFeatureEventPublisher.java:13-27`; `W/config/NatsSubscriptionConfig.java:174-176`; no `FeatureCacheInvalidationListener` in `G/` |
| The free-form `tenant.settings` bag (unknown keys round-trip) | Replaced by defined settings (C3, C7). Unknown keys found at cutover are reported (Q4). | `RC/model/system/CoreSystemCollections.java:42-43` |
| `users.settings` | No reader; the only code that touches it strips it from a write. | `RC/model/system/CoreSystemCollections.java:101`; `W/controller/DelegatedUserAdminController.java:304` |
| The `map.token` / `map.style` keys as stored today | Never read (C18); they become `ui.map.*` at cutover. | `kelta-web/packages/components/src/detail/AddressMap.tsx:86-92` |
| Dead properties: `kelta.storage.mode`, `kelta.gateway.security.permissions-cache-ttl-minutes`, `kelta.observability.request-logging.exclude-paths` / `sensitive-body-fields` / `sensitive-headers`, `kelta.auth.cookie-domain`, `kelta.internal.superset-*` (kelta-auth), `kelta.encryption.master-key` | No reader, a hardcoded value wins, or the key binds nothing (Appendix A notes). | Appendix A rows |
| Off switches for security controls: `kelta.gateway.security.permissions-enabled`, `kelta.gateway.ip-allowlist.enabled`, worker `kelta.gateway.security.permissions-enabled` | Authorization and the tenant IP allowlist are not optional; no deployment manifest sets them. | `homelab-argo/` (no match at `41f0edfc`) |
| The second internal-auth mechanism (`*.internal-auth.*`) | A rollout flag that no deployment enables; kn has one internal-call mechanism (Q6). | `homelab-argo/` (no match for `KELTA_*_INTERNAL_AUTH_ENABLED`) |
| Cerbos, Redis, Svix and JAR-module properties | Their systems are replaced (spikes b and h; kn-webhooks; external HTTP modules). | Appendix A rows |
| Spring profile overrides (`application-migrate.yml`) and the jar `application.properties` outranking service `application.yml` | The migrate binary never runs jobs; there are no layered property files. | `kelta-worker/src/main/resources/application-migrate.yml:22-24`; reference `.claude/docs/concerns.md:963-971` |
| `@ConditionalOnProperty` gating (native-image build-time freeze) | No conditional wiring in kn (rule 6); enable flags become settings or job rows. | reference `CLAUDE.md` pitfalls; `.claude/docs/concerns.md:1112-1116` |

## 5. Open questions

**Review decisions (2026-11-01).** Every recommendation below is accepted, amended by these
decisions of the cross-check of specs 03–05. The body above already follows them.

- **Platform events.** No `PlatformConfigChanged`: one `ConfigChanged` type, and a change to
  platform data is a platform event on `kn.config.<resource>.changed` (spec 05 C27; Q24).
- **IP allowlist.** `edge.ip-allowlist.enabled` and `.cidrs` stay settings; spec 03 drops the
  kernel fields (B.1).
- **Platform content.** `setting-definitions.json` and `tiers.json` are core's platform content
  `platform/<resource>.json`, applied by spec 03's platform-content rule (spec 03 C33; Q5).
- **Outbox settings.** The seeded definitions and Appendix A gain spec 05's keys as
  `events.outbox.relay.*`; `events.publish.max-in-flight` is dropped (A.5, A.8).
- **No defaults in code.** This slice adds the `edition` check against the `tier` registry and
  the defaults from `tenancy.default-tier` and `users.*.default` (spec 03 C32; Q7).
- **Registry home.** `kn_nats::config` (kn-sdk-rust) owns `ConfigChanged`, `ConfigRegistry`,
  `ConfigDelivery` and `local_echo` (spec 05 Q24; Q21).
- **Stream keys.** `events.stream.<slug>.*` with the stream's lower-case slug.
- **Retention keys.** Q22's `history.retention.*` is adopted by spec 03.
- **Test location.** Kelta Next tests live in `acceptance/platform/`; §6 adds the
  `setting-values` rows of `metadata-contract/` that §1 promises.
- **Deferred.** The platform version table and `GET /api/admin/settings/{key}/_history` (Q25).
- **kn-identity.** kn-identity writes no core table, the outbox included, until slice 09a
  decides (spec 05 Q4).
- **Tiers.** Tiers change through `migrate` until the Phase 2 `tiers` catalog; no operator row
  writes (Q28).
- **`@contract` boundary.** The anonymous `/api/tenants` view (R3) is not contract (Q15).
- **Phase 1 cut.** Q29 is accepted: profile and user values are not built in Phase 1 (§1).
- **Spec 02 follow-ups.** Stated in §8; spec 02's text is the p1/02 build session's.

- **Q1. Where do platform and tier values live?** (revised 2026-11-01) The first draft put them,
  and the definitions, in rows of the system tenant. Spec 02 now has no system tenant and no
  shared rows (its C12, Q9): platform-wide data is a platform table. *Recommendation:* the
  platform table `setting_platform_value`, next to the platform table `setting_definition`
  (Storage). Core loads both into the registry in a `PlatformTx`; tenant requests read the
  registry in memory, never the tables; a change reloads the registry through a platform
  `ConfigChanged` event (Q24; review 2026-11-01). The tenant snapshot load still runs in the
  tenant's own `TenantTx` and reads only `setting_value`. The event stays slice 03's ids-only
  payload: it does not carry the setting key, because dropping one tenant's snapshot and
  reloading it is one index range scan, and reloading the registry reads a few small tables.
- **Q2. `MANAGE_PLATFORM` or `MANAGE_TENANTS`?** The roadmap says protected settings need
  `MANAGE_PLATFORM` (ROADMAP → Risks), which does not exist today. Today `MANAGE_TENANTS` is the
  platform-admin grant, and only the system tenant's admin profile holds it. *Recommendation*
  (revised 2026-11-01): Phase 1 checks one platform-admin grant, read from the principal through
  the `PrincipalScopes` port. Slice 06 decides what confers it (Q23); a tenant can never confer
  it on itself by editing its own profiles. Phase 2's `permissions` catalog names it
  `MANAGE_PLATFORM` and moves platform, tier and protected writes to it.
- **Q3. Drop `tenants.settings`, or keep a read-only projection?** *Recommendation:* drop it
  (C7). Its writers are the admin UI (rewritten) and the portal-auth endpoint (moved to identity,
  Phase 5); its readers are server code. A projection would keep serving secrets (C8) and keep
  the bag alive. The today-only acceptance case retires with C7.
- **Q4. Unknown legacy keys at cutover.** *Recommendation:* no catch-all setting. The Phase 7
  migrator lists every `tenant.settings` key outside Appendix B per tenant in its dry-run
  report; each needs a decision before cutover.
- **Q5. How do system-module definitions arrive in Phase 1?** kn-identity and kn-edge need
  settings before module protocol v2 (Phase 4). *Recommendation:* kn-protocol holds each system
  module's settings package as a contract file; core's migrate job applies the packages of the
  pinned versions with `owner: module:kn-identity` / `module:kn-edge`. Phase 4 replaces this with
  manifests. (review 2026-11-01) Definitions are platform content: each package carries them in
  `platform/setting-definitions.json` and `migrate` applies them once per deployment by spec
  03's platform-content rule (spec 03 C33); its `settingNamespaces` lists the namespaces it
  owns.
- **Q6. Internal-call authentication and service addresses.** `/internal/settings/layers` needs
  an authenticated caller, and processes need each other's addresses. Today the live mechanism is
  the shared `KELTA_INTERNAL_TOKEN` (set in `homelab-argo/emf/` worker and auth manifests); the
  OAuth internal-auth flags are never enabled. *Recommendation:* one bootstrap secret
  `KN_INTERNAL_TOKEN` in Phase 1, replaced by service-principal tokens in Phase 4. A process's
  own address of core is bootstrap (`KN_CORE_URL`); every other address (identity's issuer, module
  base URLs) comes from the registry, not from a variable.
- **Q7. Tier source before the `tiers` catalog.** *Recommendation* (revised 2026-11-01): the
  tenant's edition, through a `TenantTierSource` port. Spec 02's `0001` creates `tenant`
  without an edition; slice 03's migration adds `edition` as a kernel field holding a tier code
  (spec 03 Q17, Q24). The port maps the code to a `tier` row (Q28). (review 2026-11-01) Slice
  03 stores `edition` as required text with no enum, `CHECK` or default (spec 03 C32); this
  slice adds the validator hook that checks it against the `tier` registry and the default from
  `tenancy.default-tier`. The Phase 2 catalog keeps the four seeded codes.
- **Q8. Quotas and settings.** `TenantTierQuotas` keys are tier defaults with tenant overrides,
  which is exactly a setting with scopes tier and tenant. *Recommendation:* the `quotas` catalog
  (Phase 2) defines each quota key and its counter; the limit values are settings `quota.<key>`
  with scopes `tier` and `tenant`, so precedence, history and invalidation come for free; the
  `tiers` catalog seeds the tier values. Decide in the Phase 2 governor-limits spec.
- **Q9. Is a Mapbox token a secret?** A Mapbox public token is designed to be sent to browsers.
  *Recommendation:* `ui.map.access-token` is a `client` setting. A tenant that wants a secret
  token needs a server-side tile proxy, which is a separate feature.
- **Q10. Duration format.** *Recommendation:* integers with the unit in the key (C15), not
  ISO 8601 strings: JSON Schema bounds integers, and one key never mixes units.
- **Q11. JSON Schema subset.** *Recommendation:* the keyword list in the definition contract. It
  covers every setting in Appendix A and keeps the generic editor simple. Craig approved the
  narrow `maxProperties` and pattern-only `propertyNames` amendment on 2026-12-26 for p8/27 R29.
  Revisit when a module needs `oneOf`.
- **Q12. Tenant-defined settings** (custom settings, as some platforms offer)? *Recommendation:*
  not before Phase 8; `owner` stays `core` or `module:<id>`.
- **Q13. Startup backoff default.** Today the gateway starts at 2000 ms; slice 01 Q4 proposes
  1000 ms. *Recommendation:* 1000 ms, as slice 01.
- **Q14. The ROADMAP bootstrap list is too short.** It names DB URL, NATS URL, the encryption key
  and the module signing key. Appendix A also keeps pool sizes, the listen port, telemetry
  endpoints, the identity issuer and signing keys, the internal-call secret, the edge's upstream
  pool size and geo database path, and each process's address of core as bootstrap.
  *Recommendation:* widen the ROADMAP and kn-dev `CLAUDE.md` rule 6 wording to "values needed
  before the settings service is reachable, values that cannot change while running, and secrets
  needed to reach the vault", as slice 01 Q3 proposes.
- **Q15. The inventory row says "untestable".** `core.settings.platform-properties` has
  `tests: []` and the note "untestable: configuration plumbing". Precedence, validation and
  propagation are black-box testable (`acceptance-drafts/p1-04/`). *Recommendation* (revised
  2026-11-01): list this spec's Kelta Next tests (§6) as the row's tests and drop the note. No
  test here is `@contract`: settings, governor limits and the tenants admin API are admin APIs,
  outside the external contract (ROADMAP → Guiding rule 1), so none has to pass on today's Kelta.
  The drafts were written to pass on today's stack. Once this spec is reviewed they are rewritten
  as Kelta Next tests in `acceptance/platform/`, and the today-only cases are dropped
  (ROADMAP → Acceptance: no new reference tests are written). (review 2026-11-01) The anonymous
  tenant view (R3) is not contract: its test stays here as a Kelta Next test. Also fix the
  extractor gaps listed in Appendix A.7.
- **Q16. Slice order.** `specs/p1/README.md` lists only slice 03 as a dependency. This slice also
  needs slice 05 (the outbox relay that delivers slice 03's `ConfigChanged`) and reads the tier,
  the profile and the platform-admin grant. *Recommendation:* depends on 03 and 05; build after
  05. The tier, profile and platform-admin grant come through ports (`TenantTierSource`,
  `PrincipalScopes`). (revised 2026-11-01) There is no baseline schema: `0001` creates only
  `tenant`. Slice 03's migration adds `tenant.edition` and creates `platform_user` (spec 03
  Q17), so this slice ships the adapters that read `tenant.edition` and
  `platform_user.profile_id`. The platform-admin grant is slice 06's (Q23); until then its
  adapter grants nobody, so no API caller can write a platform or tier value and every lookup
  falls through to tenant values and defaults. This slice's tests use in-memory adapters.
- **Q17. Other settings stores.** `observability_settings`, `ai_config`, `password_policy`,
  `tenant_module.settings`, `user_ui_preference` and the tenant email columns are owned by other
  inventory rows. *Recommendation:* each moves onto `setting-values` in its own phase spec, with
  the keys proposed in Appendix B.
- **Q18. The `/map-settings` route.** The inventory row owns `ui-route:/:tenantSlug/map-settings`.
  *Recommendation:* keep the URL (rule 2); from Phase 2 it opens the generic settings editor
  filtered to category `ui.map`. Add the setup-hub entry the row's finding says is missing.
- **Q19. Value size cap.** *Recommendation:* 64 KiB (`settings.value-max-bytes`). The largest
  value in Appendix A is a path-budget list of a few hundred bytes.
- **Q20. Test-only settings.** `identity.direct-login.enabled` is meant for e2e tests, and
  today it is on in a deployment (reference finding). *Recommendation:* platform scope only, so
  only a platform admin can set it, plus `protected` in case a later version widens its scopes
  (C5); in Phase 2 a config-health rule flags it when true. Slice 09a decides whether the
  endpoint also needs a second, bootstrap-level opt-in.
- **Q21. Where do `ConfigRegistry` and `ConfigDelivery` live?** Slice 03 puts them in kn-core's
  `core-events`. kn-edge and kn-identity need the same compile-time rule for their settings
  caches through `kn-settings` (kn-sdk-rust), which cannot depend on kn-core. *Recommendation*
  (first draft): move both types and the NATS dispatcher that creates deliveries into a
  kn-sdk-rust crate (`kn-config-events`); `core-events` re-exports them and keeps `local_echo`.
  *Decided* (review 2026-11-01, spec 05 Q24): the kn-sdk-rust module `kn_nats::config` owns
  `ConfigChanged`, `ConfigRegistry`, `ConfigDelivery`, the dispatcher that creates deliveries
  and `local_echo`; `core-events` re-exports them, and `kn-settings` depends on
  `kn_nats::config`.
- **Q22. Version-history retention: which keys and which phase?** Slice 03 Q7 proposes
  `history.max-age-days` and `history.max-versions-per-record` for a Phase 2 `core-audit` sweep;
  the ROADMAP puts job rows in the Phase 3 `scheduled-jobs` catalog. *Recommendation:* one
  namespace, `history.retention.*` (Appendix A: `max-age-days` 365, `max-versions-per-record` 0,
  `dry-run` true, `batch-size` 1000, `max-batches` 20), owner core, Phase 2 with the sweep. Until
  Phase 3 the sweep runs on a fixed hourly schedule; Phase 3 turns that into the
  `history-retention` job row. Slice 03 adopts the names. (review 2026-11-01) Adopted: spec 03
  uses `history.retention.*` and drops `history.max-age-days`.
- **Q23. Who is a platform admin without a system tenant?** (new 2026-11-01) Today a
  platform admin is a user whose profile grants `MANAGE_TENANTS`; only the system tenant's
  admin profile has it (`W/listener/TenantProvisioningHook.java:199-210`;
  `G/authz/RouteAuthorizationFilter.java:328-351`). Kelta Next has no system tenant (spec 02
  C12, Q9). This slice needs two answers from slice 06: what makes a principal a platform admin,
  and how a platform admin sets a protected value of another tenant (every `/api/admin/settings`
  write acts on the caller's own tenant, R4). *Recommendation:* the grant is platform data that
  no tenant can write: a platform table of platform-admin grants, written only in a `PlatformTx`
  by a platform admin or by the bootstrap admin step (slice 09a), never a permission inside a
  tenant's own profile. If slice 06 creates an operator tenant, its users become platform admins
  only through that table. The principal carries the grant as a flag, and this slice reads it
  through `PrincipalScopes`. For other tenants' protected values, slice 06's platform tenant API
  calls `core-settings`' write function with that tenant's `TenantTx` (agent guide rule 4); this
  slice adds no cross-tenant route. In Phase 1 the only protected setting with tenant scope is
  `db.tenant-tx.statement-timeout-ms`, which works at tier and platform level until then.
  (review 2026-11-01) Whichever process runs the bootstrap admin step, kn-identity writes no
  core table until slice 09a decides (spec 05 Q4). (follow-up 2026-11-01) A platform admin calls
  `/api/admin/settings` through the URL of any tenant they are signed in to. The `platform` and
  `tier` routes act on platform data in a `PlatformTx`, whatever the bound tenant is.
- **Q24. How is a change to platform data broadcast?** (new 2026-11-01) Spec 03's revision
  makes every `ConfigChanged` name one tenant (no "all tenants" event); the first draft sent
  platform and tier changes under the system tenant's id. Emitting one event per tenant to
  reload one registry would be wasteful. *Recommendation* (first draft): a separate event type,
  `PlatformConfigChanged`, on `kn.config.platform.<resource>.changed`. *Decided* (review
  2026-11-01, spec 05 C27): no separate type. There is one `ConfigChanged` type; a change to
  platform data is a platform event: envelope `tenantId` `null`, no `X-Tenant-Id`, subject
  `kn.config.<resource>.changed` in the `KN_CONFIG` stream. Tenant events stay on
  `kn.config.<resource>.changed.<tenantId>`, and a subscriber uses `kn.config.<resource>.>`.
  Resources here: `setting-definitions`, `setting-platform-values`, `tiers`. The settings write
  path and `migrate` enqueue it through the platform outbox in their `PlatformTx`. Slice 03's
  dispatcher turns it into a `ConfigDelivery` like any other, so the registry rule (agent guide
  rule 3) and `local_echo` work unchanged. The `platform-config-changed` schema and the
  `kn.config.platform.` subjects are withdrawn.
- **Q25. History of platform and tier values.** (new 2026-11-01) Slice 03's history (versions,
  `_history`, `_diff`, `_revert`) is per tenant, and platform-level values are no longer tenant
  rows. *Recommendation* (first draft): a platform twin of slice 03's version table, read at
  `GET /api/admin/settings/{key}/_history`. *Decided* (review 2026-11-01): deferred. Phase 1 has
  no platform version table and no `_history` route for platform and tier values: their writes
  are broadcast (C9) but not versioned. The slice that needs their history decides, with slice
  03's version format.
- **Q26. Profile and user values: composite foreign keys?** (new 2026-11-01) Spec 02 convention
  3 makes a child carry `tenant_id` and reference its parent by composite foreign key. The first
  draft held tier codes and tenant, profile and user ids in one text `scope_id` with no foreign
  key. *Recommendation:* `setting_value` gets `profile_id` and `user_id` (`uuid`, set only for
  their scope) with composite foreign keys to `profile` and the users table, `ON DELETE
  RESTRICT`. Slice 06's delete removes a profile's or user's values through the write pipeline
  first, so each removal is versioned and broadcast. The collection fields become `profileId`
  and `userId` instead of the ROADMAP sketch's `scopeId`; the effective-settings document keeps
  `scopeId` for display. Both parent tables come from slice 03's migration (spec 03 Q17), so
  the foreign keys are in this slice's migration. Q29 may defer both columns.
- **Q27. Drop `/api/setting-definitions`?** (new 2026-11-01) Generic CRUD reads tenant tables in
  a `TenantTx` (slice 03). Definitions are now a platform table, so the route would need its own
  handler and a reserved `/api` segment. *Recommendation:* drop it. Every `/api/admin/settings`
  item already carries its definition, served from the registry, and no client outside Kelta
  Next reads definitions (a new route, not in the external contract). The Phase 2 editor, MCP
  and CLI descriptors read `/api/admin/settings`.
- **Q28. The tier list and the default tier as data.** (new 2026-11-01; Craig's 2026-11-01 "no
  hard coding wherever possible") The first draft kept today's four tiers in a `CHECK` and the
  `PROFESSIONAL` fallback in code, as today does (`W/service/TenantTierQuotas.java:18-32`).
  *Recommendation:* a small platform table `tier` (`id`, `code`, `label`), created here and
  seeded by `migrate` from core's package with today's four codes. Tier values reference it by
  id; the tenant's `edition` names it by code, and this slice adds the validator hook that
  checks `edition` against it (spec 03 C32, Q24; review 2026-11-01). The platform setting
  `tenancy.default-tier` (seeded `PROFESSIONAL`) is both the edition of a new tenant created
  without one (spec 03 Q24) and the fallback for a blank or unknown edition. (review 2026-11-01)
  The tiers are core's platform content `platform/tiers.json` (spec 03 C33): they change through
  `migrate` until the Phase 2 `tiers` catalog adds an admin API, never by an operator writing a
  row. The Phase 2 `tiers` catalog extends this table (quotas, admin API) instead of creating
  its own. Today's behavior (R5) is unchanged with the seeded data.
- **Q29. Build profile and user values in Phase 1?** (new 2026-11-01; Craig's 2026-11-01
  "accomplish the same tasks, simplify") Today's Kelta has three levels in use: platform
  (environment variables), tier (code) and tenant (`tenant.settings`, `tenant.limits`). No
  feature reads a profile- or user-level setting today: `users.settings` has no reader (§4),
  and per-user UI state stays in `user_ui_preference` (B.4). *Recommendation:* keep the five
  scope names and the fixed order in the resolver and the definition format (ROADMAP → Unified
  settings), but build storage, caches and APIs for platform, tier and tenant values only. Add
  profile and user values when the first setting needs them; that change is additive (two
  columns, one cache, the write paths) and touches no existing value. If accepted, Phase 1
  drops: `setting_value.profile_id` / `user_id` and Q26's foreign keys, the user cache and
  `settings.cache.max-users`, `PUT`/`DELETE /api/me/settings/{key}`, the `profiles` and `users`
  write paths of `/api/admin/settings`, `/internal/settings/users/{userId}`, and the profile
  part of `PrincipalScopes`. `query.page-size.default` then has scopes P T N. Every job today's
  Kelta does is still covered. (review 2026-11-01) Accepted: the body marks each part "(not in
  Phase 1, Q29)".

## 6. Test map

(revised 2026-11-01) No test here is `@contract` (Q15): settings, governor limits and the
tenants admin API are outside the external contract, so no test has to pass on today's Kelta.
Every black-box test is a Kelta Next test: "kn" runs on Kelta Next from Phase 1; "kn P2" runs on
Kelta Next from Phase 2, carried by the governor-limits spec (the first draft marked these
"today; kn from Phase 2"). The first draft's "today" and "both" labels are gone, and its one
today-only case (the map settings round trip through the tenant row, retired by C7) is dropped:
no new reference test is written (ROADMAP → Acceptance). Black-box tests live in
`acceptance-drafts/p1-04/` until kn-acceptance adopts them; none has run yet. (build 2026-11-01)
kn-acceptance adopted them in `acceptance/platform/` (`tests/settings-api.spec.ts`,
`tests/tenant-settings.spec.ts`, `tests/tier-precedence.spec.ts`, `settings-propagation.sh`,
`support/settings.ts`); every case skips with "runs when 04 / 06 / 08 / 09a / 10 land" until
`KN_SLICES` lists them. (follow-up
2026-11-01) They were rewritten against the reviewed spec in kn-dev#24, and the open points of
that rewrite were settled in kn-dev#25. Unit and integration tests live in the named crate. Rows
changed in this revision carry the date. (review 2026-11-01) Kelta Next tests live in
`acceptance/platform/`, not in the reference `platform/` folder, whose untagged tests are
reference tests. The `setting-values` rows of `metadata-contract/` (§1) run spec 03's generic
contract cases on this collection; that suite keeps its top-level name, because
`inventory/gen/check.py` and `inventory/features.yaml` name it. Cases that write a profile or
user value wait for those values (Q29).

(follow-up 2026-11-01) `settings-propagation.sh` (R8, R9, C10, C16) addresses each replica's own
public listener with the same `Authorization: Bearer` token a client sends through the edge, as
spec 03's `config-broadcast.sh` does (spec 03 §6). There is no replica-private header and no
unauthenticated back door. It takes a list of replica base URLs (`POD_URLS`) and one token
(`API_TOKEN`).

| Rule | Test | Where |
|---|---|---|
| R1 | `settings-api.spec.ts › a tenant value round-trips with its JSON type` (kn) | `acceptance/platform/` (not yet run) |
| R2 | `tenant-settings.spec.ts › member cannot write tenant settings` (kn); `tier-precedence.spec.ts › member gets 403 before body validation` (kn P2) | `acceptance/platform/` (not yet run) |
| R2 | `settings-api.spec.ts › member cannot write a tenant value`, `› permission is checked before the body` (kn) | `acceptance/platform/` (not yet run) |
| R3 | `tenant-settings.spec.ts › anonymous tenant view has only name and slug` (kn; not contract, review 2026-11-01, Q15); `settings-api.spec.ts › anonymous settings read is 401` (kn) | `acceptance/platform/` (not yet run) |
| R4 | `tenant-settings.spec.ts › another tenant's row is 404` (kn); `settings-api.spec.ts › a value in one tenant is invisible in another` (kn) | `acceptance/platform/` (not yet run) |
| R4 | (build 2026-11-01) `kn_core::settings::it::snapshot_never_crosses_tenants` (also under `predicate_only_tx`) | kn-core integration (Postgres) |
| R5 | `tier-precedence.spec.ts › governor limits report one of the four tiers` (kn P2) | `acceptance/platform/` (not yet run) |
| R5 | (revised 2026-11-01, Q28) `core_settings::tier::blank_or_unknown_edition_uses_default_tier`, `::missing_tenant_uses_default_tier`, `::default_tier_follows_setting`, (build 2026-11-01) `kn_core::settings::it::four_tiers_seeded_as_rows` | kn-core unit; kn-core integration |
| R6 | `tier-precedence.spec.ts › member gets 403 before body validation`, `› missing tier is 400 MISSING_TIER`, `› unknown tier is 400 INVALID_TIER`, `› tier write is trimmed, case-insensitive and answers with the new state` (kn P2) | `acceptance/platform/` (not yet run) |
| R6 | `settings-api.spec.ts › unknown tier code is 400` (kn; revised 2026-11-01: the code names no `tier` row) | `acceptance/platform/` (not yet run) |
| R7 | `tier-precedence.spec.ts › a tenant override wins over the tier default key by key` (kn P2); `settings-api.spec.ts › precedence chain user to default` (kn; `ALLOW_MUTATION=1`; Phase 1 runs its tenant-to-default steps, Q29) | `acceptance/platform/` (not yet run) |
| R7 | `kn_settings::resolve::lower_scope_wins`, `::missing_scope_id_is_skipped`, `::disallowed_scope_is_skipped` | kn-sdk-rust unit |
| R8 | `settings-propagation.sh › every replica sees the write within the budget` (kn) | `acceptance/platform/` (not yet run) |
| R8 | (build 2026-11-01) `kn_core::settings::it::two_instances_see_write_within_budget` (two core processes, tenant and platform writes and a delete, 1 s each) | kn-core integration (Postgres + NATS) |
| R9 | `tier-precedence.spec.ts › tier write is trimmed, case-insensitive and answers with the new state` (kn P2); `settings-api.spec.ts › PUT answers with the effective value` (kn); `settings-propagation.sh › writes are visible on the writing replica at once` (kn) | `acceptance/platform/` (not yet run) |
| R10 | `core_settings::seed::defaults_match_appendix_a` (table-driven from Appendix A) | kn-core unit |
| R10 | `settings-api.spec.ts › seeded defaults` (kn) | `acceptance/platform/` (not yet run) |
| R11 | `tier-precedence.spec.ts › aiEnabled follows the tier unless overridden` (kn P2). The kn-ai (Phase 5) and kn-telehealth (Phase 6) specs carry `ai.enabled` and `telehealth.video.enabled` (Appendix B.3); `AI_DISABLED` stays in the `api/` suite | `acceptance/platform/` (not yet run) |
| R12 | `settings-api.spec.ts › map settings are client settings` (kn, `KN_PHASE=2`) | `acceptance/platform/` (not yet run) |
| R13 | `settings-api.spec.ts › portal user cannot read admin settings` (kn; needs `PORTAL_TOKEN`) | `acceptance/platform/` (not yet run) |
| C1 | `core_settings::seed::every_appendix_a_setting_has_a_definition_when_its_phase_lands` (table-driven) and slice 01's `kn_config` bootstrap tests | kn-core unit; kn-sdk-rust unit |
| C2 | `settings-api.spec.ts › precedence chain user to default` (kn; Phase 1 runs its tenant-to-default steps, Q29) | `acceptance/platform/` (not yet run) |
| C2 | `kn_settings::resolve::object_value_replaces_whole` | kn-sdk-rust unit |
| C3 | `settings-api.spec.ts › unknown key is 404`, `› schema violation is 400 with pointer and constraint` (kn) | `acceptance/platform/` (not yet run) |
| C3 | (build 2026-11-01) `core_settings::schema::tests::keyword_to_constraint_map`, `::reports_every_failing_keyword`, `::formats`, `::schema_subset_is_enforced`; `core_settings::value::tests::*` (size first and alone, the `x-kn-check` checks) | kn-core unit |
| C4 | `settings-api.spec.ts › scope not allowed is 400 SCOPE_NOT_ALLOWED` (kn) | `acceptance/platform/` (not yet run) |
| C5 | `settings-api.spec.ts › member cannot write a tenant value`, `› tenant admin cannot write a protected value`, `› tenant admin cannot write the platform value`, `› member edits own user value` (kn; the last when user values land, Q29) | `acceptance/platform/` (not yet run) |
| C5 | `core_settings::authz::write_permission_matrix` (revised 2026-11-01: the platform-admin grant comes only from `PrincipalScopes`, never from a tenant profile's permissions) | kn-core unit |
| C6 | `settings-api.spec.ts › me lists client settings only`, `› me hides admin keys as 404`, `› admin read shows source and chain` (kn) | `acceptance/platform/` (not yet run) |
| C7 | `tenant-settings.spec.ts › tenants have no settings attribute` (kn) | `acceptance/platform/` (not yet run) |
| C7 | `migration/settings-json.spec.ts › every Appendix B key lands as a value or credential`, `› unknown keys are reported` | Phase 7, `kn-migrate-from-kelta` |
| C8 | `core_settings::definitions::refuses_secret`, `::refuses_restart_required` | kn-core unit |
| C8 | `settings-api.spec.ts › no definition is secret or restart-required` (kn); Phase 7 `migration/settings-json.spec.ts › secret paths become credentials` | `acceptance/platform/` (not yet run); Phase 7 |
| C9 | `kn_settings::cache::request_code_cannot_mutate` (trybuild compile-fail), (build 2026-11-01) `kn_core::settings::it::write_version_and_outbox_row_commit_together`, (review 2026-11-01) `kn_core::settings::it::platform_value_and_platform_event_commit_together` (one `PlatformTx`, a platform event, no version; Q24, Q25) | kn-sdk-rust compile-fail; kn-core integration |
| C10 | `settings-propagation.sh › every replica sees the write within the budget`, `› every replica sees the delete within the budget` (kn) | `acceptance/platform/` (not yet run) |
| C10 | `kn_settings::client::applies_config_changed`, (new 2026-11-01) `kn_settings::client::platform_event_reloads_registry`, (build 2026-11-01) `kn_core::settings::it::edition_change_drops_snapshot` | kn-sdk-rust integration; kn-core integration |
| C11 | `kn_settings::cache::reloaded_delivery_flushes_tenants_and_reloads_registry`, (build 2026-11-01) `kn_core::settings::it::ttl_backstop_reloads_after_lost_event` | kn-sdk-rust unit; kn-core integration |
| C12 | `kn_settings::cache::load_racing_invalidation_never_sticks` | kn-sdk-rust unit |
| C13 | `settings-api.spec.ts › delete inherits and is idempotent`, `› null is refused when the schema forbids it` (kn) | `acceptance/platform/` (not yet run) |
| C14 | `settings-api.spec.ts › concurrent writes to different rows both stick` (kn) | `acceptance/platform/` (not yet run) |
| C15 | `core_settings::definitions::duration_and_size_keys_end_in_a_unit` (lint over every loaded definition) | kn-core unit |
| C16 | `kn_settings::bench::resolve_warm` (CI gate, ≤ 2 µs p99; build 2026-11-01: a unit test timing 100 000 warm lookups, not a criterion bench), (build 2026-11-01) `kn_core::settings::it::cold_load_p99` | kn-sdk-rust unit; kn-core integration |
| C16 | `settings-propagation.sh › every replica sees the write within the budget` (kn, `BUDGET_MS=1000`); Phase 7 replay | `acceptance/platform/` (not yet run); Phase 7 |
| C17 | (build 2026-11-01) `kn_db::tests::timeouts_are_read_at_every_begin`, `kn_service::tests::drain_delay_follows_setting`, `kn_telemetry::tests::log_filter_reloads_on_change`, `::kn_log_overrides_the_setting` | kn-sdk-rust integration |
| C17 | (build 2026-11-01) `kn_core::settings::it::statement_timeout_follows_setting` (a tenant's own value, else the platform's), `::live_knobs_follow_platform_values` | kn-core integration |
| C18 | `settings-api.spec.ts › map settings are client settings` (kn, `KN_PHASE=2`); the Phase 2 shell e2e for the map component | `acceptance/platform/` (not yet run); Phase 2 |
| C19 | `settings-api.spec.ts › oversized value is 400 maxBytes` (kn) | `acceptance/platform/` (not yet run) |
| C20 | (revised 2026-11-01) `settings-api.spec.ts › no setting-definitions route`, `› admin read carries the definition`, `› generic CRUD refuses platform and tier scopes` (kn) | `acceptance/platform/` (not yet run) |
| C21 | (build 2026-11-01) `kn_core::settings::it::internal_layers_requires_internal_auth` (the `kn-settings` client over a running core resolves the same chain), `kn_settings::client::resolves_like_core` (same inputs, same output as core's resolver); (fix 2026-11-01, §9 item 14) `kn_core::settings::it::internal_layers_answer_a_write_core_has_not_applied` (a platform, a tier and a tenant write, then a layers read beside a core registry and snapshot that have not applied them: the new values, in the shape an up-to-date registry gives), `::consumer_ahead_of_core_keeps_the_write` (the measured order: the consumer applies the event before core's registry, then skips core's later copy of it, and keeps the write; platform and tenant values) | kn-core integration |
| C22 | (new 2026-11-01) spec 02's `check_catalog` on kn-core's schema (`kn_core::schema::tests::catalog_follows_conventions` covers the four tables); (build 2026-11-01) `kn_core::settings::it::tenant_tx_reads_no_platform_setting_rows`, `::registry_loads_through_platform_tx`, `::profile_value_of_other_tenants_profile_fails_23503` (when profile values land, Q29) | kn-core integration |
| C3 | (review 2026-11-01) metadata contract item 1 on `setting-values`: spec 03's generic validator cases (a violation is 400, `code` = the constraint, with `source.pointer`; spec 03 R10) | `acceptance/metadata-contract/`, Kelta Next suite (not yet written) |
| C20 | (review 2026-11-01) metadata contract item 2 on `setting-values`: spec 03's generic CRUD cases (list, read, create, update, delete as JSON:API) | `acceptance/metadata-contract/`, Kelta Next suite (not yet written) |
| C9 | (review 2026-11-01) metadata contract item 5 on `setting-values`: spec 03's history cases (`_history`, `_diff`, `_revert`; a write names its caller) | `acceptance/metadata-contract/`, Kelta Next suite (not yet written) |
| C10 | (review 2026-11-01) metadata contract item 6 on `setting-values`: spec 03's broadcast case (a write reaches every replica as one `ConfigChanged`) | `acceptance/metadata-contract/`, Kelta Next suite (not yet written) |
| R1, R2, R4, R6, R9, C3–C6, C8, C13, C19 | (build 2026-11-01) The settings routes in-process until slice 06 mounts them: `kn_core::settings::it::api_tenant_value_round_trips`, `::api_write_checks_run_in_order`, `::api_reads_follow_exposure`, `::api_delete_inherits_and_is_idempotent` (a test `PrincipalSource`, HTTP on a loopback port) | kn-core integration |
| C3, C4, C20 | (build 2026-11-01) `kn_core::settings::it::generic_setting_values_writes_are_checked` (the `setting-values` validator on the write pipeline: unknown key, platform and tier scopes `enum`, a disallowed scope `SCOPE_NOT_ALLOWED`, a schema violation) | kn-core integration |
| R5, spec 03 C32 | (build 2026-11-01) `kn_core::settings::it::tenant_and_user_defaults_follow_settings` (the `tenants` and `users` defaults hooks, the `tenancy.default-tier` check), `::edition_change_drops_snapshot` (the `tenants` edition validator) | kn-core integration |
| C1 | (build 2026-11-01) `kn_core::schema::tests::fresh_install_has_no_seed_rows` (a fresh `migrate` writes only the core package's state and platform content: the four tiers and every definition, each with provenance and one platform event) | kn-core integration |

Totals (revised 2026-11-01; review 2026-11-01): 13 rules, 22 changes, 53 test-map rows. They
name 42 black-box cases in `acceptance-drafts/p1-04/` (39 Playwright cases, 3 shell cases), all
Kelta Next tests in `acceptance/platform/` and none `@contract`: 33 run from Phase 1; the 7
governor-limits cases and the map-settings case run from Phase 2, and "member edits own user
value" runs when profile and user values land (Q29) (follow-up 2026-11-01). Four rows add the `setting-values` cases of the
`metadata-contract/` suite (items 1, 2, 5 and 6). The map also names 38 unit, integration,
compile-fail and bench tests in the new repos. Every R and C row appears at least once.

## 7. Contracts touched

kn-protocol:

- `openapi/core/settings.yaml` (new): `/api/me/settings`, `/api/me/settings/{key}`,
  `/api/admin/settings`, `/api/admin/settings/{key}`, and the write paths under
  `/api/admin/settings/{key}/…` (tenant, tier and platform in Phase 1; profiles and users when
  they land, Q29). (review 2026-11-01) No `/api/admin/settings/{key}/_history`: deferred (Q25).
- `openapi/core/system-collections.yaml` (slice 03's generated file): `setting-values`, with its
  `_history`, `_diff` and `_revert` paths. (revised 2026-11-01) No `setting-definitions` entry:
  definitions are a platform table with no route (Q27).
- `openapi/internal/settings.yaml` (new): `/internal/settings/layers`, and
  `/internal/settings/users/{userId}` when user values land (Q29).
- `schemas/settings/setting-definition.schema.json`, `setting-value.schema.json`,
  `effective-setting.schema.json`, and `definition-schema.meta.json` (the allowed JSON Schema
  subset). Module protocol v2 `settingDefinitions[]` (Phase 4) reuses `setting-definition`.
- (revised 2026-11-01; review 2026-11-01) Events: every change uses slice 03's
  `schemas/events/config-changed.v1.schema.json` (one type, Q24). Tenant values publish on
  `kn.config.setting-values.changed.<tenantId>`; platform data publishes platform events
  (spec 05 C27) on `kn.config.setting-definitions.changed`,
  `kn.config.setting-platform-values.changed` and `kn.config.tiers.changed`. The subject list
  in the event catalog gains all four.
- `errors.yaml` (error catalog): new code `SCOPE_NOT_ALLOWED`; new constraint codes
  `maxBytes`, `format`, `multipleOf`, `required`, `additionalProperties`, `minItems`, `maxItems`,
  `uniqueItems`; `meta.setting`.
- `packages/system-modules/kn-edge.settings.json`, `kn-identity.settings.json` (Q5).
- (revised 2026-11-01) The package manifest format gains `settingNamespaces` (definition
  contract, check 1); (review 2026-11-01) spec 03's package schema carries it, with the
  `platform/<resource>.json` files (spec 03 C33).
- (build 2026-11-01) As built, the schemas are `schemas/settings/*.v1.schema.json` (kn-protocol#4)
  and `definition-schema.v1` names the `x-kn-check` value checks (kn-protocol#5).

kn-core (revised 2026-11-01): migration `NNNN_settings.sql` (the four tables of Storage);
`metadata/system/collections/setting-values.json` (the package collection file);
(review 2026-11-01) `metadata/system/platform/setting-definitions.json` (the seeded
definitions, §1) and `metadata/system/platform/tiers.json` (the four tiers, Q28), platform
content that `migrate` writes to platform tables (spec 03 C33); `docs/schema.md` gains the
four tables and their mapping from today's tables (Storage).

kn-sdk-rust: the `kn-settings` crate's public API (`Settings::get::<T>(key, &context)`, the
resolver, the client for `/internal/settings/layers`); (review 2026-11-01) `ConfigRegistry`,
`ConfigDelivery` and `local_echo` come from spec 05's `kn_nats::config` (Q21).

## 8. Docs to update

- kn-core `CLAUDE.md`: how to add a setting (an entry in `platform/setting-definitions.json`; a
  consumer reads through `Settings`, never through `std::env`); the Rule 3 cache contract;
  (revised 2026-11-01) "platform data reaches a tenant request only through the registry".
- kn-core `.claude/docs/settings.md` (new): this slice's contracts, the namespace list, the JSON
  Schema subset, the latency budget.
- kn-sdk-rust `CLAUDE.md`: `kn-settings` usage for kn-edge, kn-identity and modules.
- kn-dev `CLAUDE.md` rule 6 and ROADMAP → Unified settings: the bootstrap wording (Q14), and
  (revised 2026-11-01) the `setting-values` sketch `{scope, scopeId, key, value}`, now that Q26
  and Q29 are accepted.
- `specs/p1/README.md`: slice 04 depends on 03 and 05 (Q16); repos add kn-sdk-rust and
  kn-protocol. Done at review (2026-11-01).
- (revised 2026-11-01) Slice 03's spec: done at review (2026-11-01). It has the `setting-values`
  row in its Appendix A collection list, platform content (C33), the platform event (Q24), the
  `edition` check and defaults wired by this slice (spec 03 C32), and `history.retention.*`.
- (new 2026-11-01) Spec 05: done at review (2026-11-01). Its C27 defines the platform event, its
  Q24 the home of `ConfigRegistry`, and its keys are seeded here.
- (review 2026-11-01) Spec 02 (a follow-up for the p1/02 build session; this review does not
  edit spec 02): kn-db takes the transaction timeouts from settings, through a source this slice
  supplies, not only from `DbOptions` at connect. `db.tenant-tx.statement-timeout-ms` resolves
  per tenant (C17), so `TenantTx` begin reads it for that tenant.
- (new 2026-11-01) Slice 06's spec: the platform-admin grant and the cross-tenant write of
  protected values (Q23); the profile and user delete that removes setting values first (Q26).
- `inventory/features.yaml`: `core.settings.tenant-settings` and
  `core.settings.platform-properties` list this spec's Kelta Next tests and drop the
  "untestable" note (Q15).
- This spec's status line.
- (build 2026-11-01) Done in the build PRs: kn-core `CLAUDE.md` (Settings), kn-core
  `.claude/docs/settings.md`, kn-core `docs/schema.md` (the four tables, the timeouts),
  kn-sdk-rust `CLAUDE.md` (`kn-settings`), the inventory rows and this status line. kn-dev
  `CLAUDE.md` rule 6 already carries Q14, and ROADMAP → Unified settings already has the
  `setting-values` sketch.

## 9. As built (build 2026-11-01)

Built in kn-protocol (#4: the settings contracts; #5: `x-kn-check` and the regenerated package
schema), kn-sdk-rust v0.6.0 (the `kn-settings` crate; `Live<T>`; live knobs in kn-db,
kn-service, kn-telemetry, kn-outbox and kn-nats), kn-core v0.6.0 (crate `core-settings`; the
`kn_core::settings` wiring; migration `0004_settings.sql`; `setting-values`, the tiers and the 38
seeded definitions as package content), kn-acceptance (`acceptance/platform/` settings specs, gated) and
kn-dev (`kn` pinned to both). Where the build differs from the text above:

1. **Rust names** (§7). `kn_settings::Settings` is the settings `ConfigRegistry`: `load()` at
   startup and `apply(&ConfigDelivery)` are its only mutating methods. A lookup is
   `settings.platform()` or `settings.tenant(id).await` (a cached snapshot after the first read),
   then `View::get::<T>(key)`, `effective`, `chain` or `tier`; that replaces
   `Settings::get::<T>(key, &context)`. Writes are `core_settings::SettingsService::put` and
   `delete` with a `Target` (`Tenant(scope)`, `Tier(code)`, `Platform`) and an `Actor`.
2. **Every knob is live** (C17). `kn_config::Live<T>` is a value read at every use. kn-db asks
   its `TxTimeouts` at every `BEGIN`, the pool acquire timeout included (capped at 120 s); core's
   is `core_settings::SettingsTimeouts`. A transaction never does I/O to find its timeout: it
   reads the tenant's cached snapshot, else the platform value, so a request path reads
   `settings.tenant(id)` before it begins. kn-service takes `Live<Timings>`, the relay
   `Live<RelaySettings>` (it resizes its drain tasks), the broadcast `Live<BroadcastSettings>`.
   kn-telemetry has global controls for the log filter and the sample ratio; `KN_LOG`, when set,
   still wins over `service.log-filter`.
3. **Backstop and cache.** The registry reload and the snapshot flush on
   `cache.backstop-ttl-seconds` are one periodic `reloaded` delivery
   (`ConfigSubscription::with_backstop`), so the backstop goes through the same handler as every
   event. The tenant cache is a small purpose-built map (capacity, time to live, single flight,
   the epoch guard), not `moka`: the warm-lookup bench missed its 2 µs p99 with `moka`.
4. **Value checks beyond JSON Schema are data** (Definition contract, kn-protocol#5): a
   definition's schema names one in `x-kn-check` (`tier-code`, `time-zone`, `log-filter`,
   `window-of`), instead of a validator hook per key. A module's definitions can use them too.
5. **Tenant scope port.** The tenant layer loads in the tenant's own `TenantTx`, which needs its
   data schema. `core_settings::TenantScopes` supplies it; slice 06's tenant registry implements
   it, and until then `TenantTable` reads the `tenant` row in a `PlatformTx`
   (`settings.tenant-scope`). The layer read carries the explicit tenant predicate as well as RLS.
6. **The public API is built, not mounted.** `core_settings::api::routes(ApiState)` serves
   `/api/me/settings` and `/api/admin/settings` with write checks 1–5 in order, and takes the
   caller from a `PrincipalSource` port (tenant scope, user id, permissions, the platform-admin
   flag, portal). Slice 06 implements the port and mounts the routes on core's router; until
   then kn-core's `settings::it::api_*` tests serve them on a loopback port with a test caller
   source, and the kn-acceptance cases wait for 06. `/internal/settings/layers` is mounted and
   checks bootstrap `KN_INTERNAL_TOKEN` (`Authorization: Bearer`, constant-time compare,
   `kn_service::is_internal_caller`); `HttpLayers::new` takes core's URL from its caller, so the
   `KN_CORE_URL` bootstrap value comes with the first client (slices 09a and 10).
7. **Generic CRUD checks.** The `setting-values` validator hook runs write checks 2, 3 and 6
   (key, scope, value); the collection's `scope` field refuses `platform` and `tier` with `enum`
   (C20). Check 4 on generic CRUD (`writePermission`, `protected`) needs the caller in the
   pipeline: slice 08 runs it there.
8. **Jobs read settings too.** `migrate` (its lock timeout, through
   `kn_db::migrate::main_with`) and `streams sync` read `core_settings::layers::job_registry`:
   the settings tables when they exist, plus every embedded definition the database lacks, so a
   first `migrate` works. `kn-core streams sync` therefore reads `DATABASE_*` as well as
   `NATS_*`. `provision-streams` clamps a duplicate window above the stream's max age to it.
9. **Definitions as platform content.** `owner` is a declared field of the
   `setting-definitions` platform resource that the loader fills from the package (a generic
   `owner_field` on `PlatformResource`); a file that sets it is refused (spec 03 check 9).
   Definition check 6 is spec 03's never-adopt rule; the cross-package namespace check of check 1
   runs once module packages exist (Phase 4).
10. **Seeded rows.** 38 definitions: §1's table plus `events.outbox.stats-interval-ms`, which
    slice 05 built as a compiled default and A.8 missed. `seed::defaults_match_appendix_a`
    pins every default. `DEFAULT_REGEX_BACKTRACK_LIMIT` stays as the limit of build-time package
    checks and equals the seeded default; a compiled `pattern` recompiles when the live limit
    changes.
11. **Phase 1 scope.** Tenant values only (Q29): no profile or user values, no
    `/internal/settings/users/{userId}`, no preview by `profileId` or `userId`. Q23 stays
    deferred: nobody holds the platform-admin grant until slice 06, so platform and tier writes
    have no HTTP caller yet. No `/_history` for platform values (Q25). The system-module
    settings packages `kn-edge.settings.json` and `kn-identity.settings.json` (Q5) come with
    slices 10 and 09a.
12. **Tests.** The integration tests are `kn_core::settings::it::*`, not `core_settings::it::*`:
    they need kn-core's migrations, wiring and process. §6 names the built tests. kn-core's
    `fresh_install_has_no_seed_rows` now expects the core package's platform content (tiers,
    definitions, their provenance and one platform event each). Black-box: every case waits for
    slices 06, 08, 09a and 10. The timing tests (`cold_load_p99`,
    `two_instances_see_write_within_budget`) run with no other test beside them, as slice 05's
    do. The cold load reads a tenant's values unsorted: sorting 1,000 keys by the database
    collation cost most of the 20 ms budget (debug build p99 13 ms before, 7 ms after).
13. **Dev stack.** kn-dev's `kn` binary pins kn-core and kn-sdk-rust `v0.6.0`; compose gives
    `kn` a dev `KN_INTERNAL_TOKEN` (a required bootstrap secret; `kn-migrate` does not read it).
    On a stack migrated up from `v0.5.0`, `kn migrate` applies `0004` and the core package's 38
    definitions and four tiers. `kn` is then ready, and `/internal/settings/layers` answers 401
    without the token and 200 with it.
14. **The layers endpoint reads the database** (fix 2026-11-01, kelta-io/kn-core#29
    `v0.19.0`; found on kn-dev's stack, spec 09b's follow-up). It answered the platform layers
    from core's registry and a tenant's from core's snapshot cache. A consumer's config handler
    (`kn_settings::Settings::apply`) reads the layers when the `ConfigChanged` reaches it, and
    core's own handler applies the same event to core's registry; nothing orders the two. On the
    all-in-one stack kn-identity often read first, kept the old value, then skipped core's later
    copy of the same event by its id: 8 of 9 `identity.clients` additions arrived one write late
    (spec 09a C15 failed). A split install races the same way between pods. Now
    `core_settings::internal` reads through `DbLayers` (`kn_core::settings::layers`): the
    platform layers in one `PlatformTx("settings.registry")`, a tenant's layer in its own
    `TenantTx` (its scope from the tenant registry, which falls back to the `tenant` row). The
    platform layers pass through `Registry::from_layers(…).to_layers(prefixes)` and the tenant
    layer through `TenantSnapshot::new(…).to_layer(prefixes)`, so the answer keeps its shape
    (undefined keys and unknown tiers dropped, values in key order) and kn-edge and kn-identity
    need no change. The read runs under core's request deadline `api.request-timeout-seconds`
    (`kn_core::settings::request_deadline`, a `Live` read at each request; `503` past it; the
    definition's description still names record requests only). The "settings not loaded"
    `503` is gone, since the registry is no longer read. Rule 3 holds: core's registry still
    changes only in its config handler; the endpoint only reads. Spec 06's internal tenant reads
    already work this way (C3, `tenant_read_is_current_before_the_registry_applies`). The other
    sound fix, a platform revision in the answer that a consumer waits for, needs a revision in
    the event and a retry loop in every consumer. The cost is one platform read per layers call:
    a consumer calls only at startup, on an event, on the backstop and on a tenant snapshot miss.

## Appendix A — every `property:*` item

The inventory holds 357 `property:*` items (`inventory/sources/properties.json`). Each has exactly
one class:

- **bootstrap**: stays an environment variable in a typed bootstrap struct (slice 01's, or the
  same struct shape in kn-edge, kn-identity or a module).
- **setting**: a setting definition owned by core, kn-edge or kn-identity, introduced in Phases 1–4.
- **setting (job row)**: a field of a core `scheduled-jobs` row (Phase 3): `enabled` or
  `schedule`. Counted with settings.
- **credential**: a vault entry owned by core, kn-edge or kn-identity.
- **module-owned**: a setting, job row or credential that a platform or tenant module, or a
  Phase 5 identity feature, declares in its own package. The key is proposed here; that module's
  spec decides.
- **dropped**: nothing replaces it; the note says why.

Counts: bootstrap 46 · setting 75 + setting (job row) 8 = 83 · credential 1 · module-owned 132 ·
dropped 95 · total 357.

Columns: **Item** is the property key, its environment variables and where the inventory found it.
**Scopes**: P platform, T tier, N tenant, R profile, U user. **Owner · lands**: the owner and the
slice (`P1·04` = Phase 1 slice 04) or phase that introduces it. A blank default is shown as
"blank"; real hostnames in today's defaults are written `<platform host>` or
`<in-cluster service>`.

### A.1 kelta-ai (24 items: bootstrap 8, setting 2, module-owned 8, dropped 6)

#### AI

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.ai.*`<br>`kelta-ai/src/main/java/io/kelta/ai/config/AiConfigProperties.java:5` | module-owned | binding class only; fields below | — | — | kn-ai · P5 | `AiConfigProperties` fields are all listed |
| `kelta.ai.anthropic.api-key`<br>env `ANTHROPIC_API_KEY`<br>`kelta-ai/src/main/resources/application.yml:42` | module-owned | credential `anthropic` (`providers` catalog, AI model) | — | blank | kn-ai · P5 | secret |
| `kelta.ai.anthropic.default-max-tokens`<br>env `AI_DEFAULT_MAX_TOKENS`<br>`kelta-ai/src/main/resources/application.yml:44` | module-owned | `ai.model.max-tokens` | P T N | 32768 | kn-ai · P5 |  |
| `kelta.ai.anthropic.default-model`<br>env `AI_DEFAULT_MODEL`<br>`kelta-ai/src/main/resources/application.yml:43` | module-owned | `ai.model.default` | P T N | `claude-sonnet-5` | kn-ai · P5 | today `/api/ai/config` falls back to a different model id (reference finding) |
| `kelta.ai.anthropic.default-temperature`<br>env `AI_DEFAULT_TEMPERATURE`<br>`kelta-ai/src/main/resources/application.yml:45` | module-owned | `ai.model.temperature` | P N | 0.7 | kn-ai · P5 |  |
| `kelta.ai.rate-limit.enabled`<br>env `AI_RATE_LIMIT_ENABLED`<br>`kelta-ai/src/main/resources/application.yml:49` | module-owned | `ai.rate-limit.enabled` | P T | true | kn-ai · P5 |  |
| `kelta.ai.rate-limit.requests-per-minute`<br>env `AI_RATE_LIMIT_REQUESTS_PER_MINUTE`<br>`kelta-ai/src/main/resources/application.yml:50` | module-owned | `ai.rate-limit.requests-per-minute` | P T N | 60 | kn-ai · P5 | today a value ≤ 0 means 60; the schema sets minimum 1 |
| `kelta.ai.sse-timeout-ms`<br>env `AI_SSE_TIMEOUT_MS`<br>`kelta-ai/src/main/resources/application.yml:47` | module-owned | `ai.chat.stream-timeout-ms` | P | 300000 | kn-ai · P5 |  |
| `kelta.ai.worker-service-url`<br>env `WORKER_SERVICE_URL`<br>`kelta-ai/src/main/resources/application.yml:46` | bootstrap | module SDK core address (`KN_CORE_URL`) | — | none | kn-sdk-rust · P4 | a module needs core's address before it can read a setting |

#### Telemetry

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `management.opentelemetry.resource-attributes.service.instance.id`<br>env `HOSTNAME`<br>`kelta-ai/src/main/resources/application.yml:76` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | local | slice 01 Q8 | standard OTel resource attributes, not a Kelta variable |
| `management.otlp.metrics.export.url`<br>env `MANAGEMENT_OTLP_METRICS_EXPORT_URL`<br>`kelta-ai/src/main/resources/application.yml:80` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.tracing.sampling.probability`<br>env `OTEL_TRACES_SAMPLER_ARG`<br>`kelta-ai/src/main/resources/application.yml:85` | setting | `telemetry.traces.sample-ratio` | P | 1.0 | core · P1·04 | the sampler reads the value per trace, so it changes live |

#### Service and database

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `server.port`<br>env `SERVER_PORT`<br>`kelta-ai/src/main/resources/application.yml:2` | bootstrap | `SERVER_PORT` | — | 8080 | slice 01 |  |
| `spring.datasource.hikari.connection-timeout`<br>env `DB_POOL_CONNECTION_TIMEOUT_MS`<br>`kelta-ai/src/main/resources/application.yml:22` | setting | `db.pool.acquire-timeout-ms` | P | 20000 | core · P1·04 | enforced as a timeout around pool acquire, so it can change live |
| `spring.datasource.hikari.idle-timeout`<br>env `DB_POOL_IDLE_TIMEOUT_MS`<br>`kelta-ai/src/main/resources/application.yml:23` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.leak-detection-threshold`<br>env `DB_POOL_LEAK_DETECTION_MS`<br>`kelta-ai/src/main/resources/application.yml:25` | dropped | — | — | — | — | Hikari-only diagnostic; every remote call has its own enforced timeout (Rule 8) |
| `spring.datasource.hikari.max-lifetime`<br>env `DB_POOL_MAX_LIFETIME_MS`<br>`kelta-ai/src/main/resources/application.yml:24` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.maximum-pool-size`<br>env `DB_POOL_MAX`<br>`kelta-ai/src/main/resources/application.yml:20` | bootstrap | `DATABASE_POOL_MAX` | — | 10 | slice 01 | pool size cannot change live (slice 01 Q3) |
| `spring.datasource.hikari.minimum-idle`<br>env `DB_POOL_MIN_IDLE`<br>`kelta-ai/src/main/resources/application.yml:21` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.password`<br>env `SPRING_DATASOURCE_PASSWORD`<br>`kelta-ai/src/main/resources/application.yml:14` | bootstrap | `DATABASE_PASSWORD` | — | none (today `kelta`) | slice 01 | slice 01 C2/C3: no default |
| `spring.datasource.url`<br>env `SPRING_DATASOURCE_URL`<br>`kelta-ai/src/main/resources/application.yml:12` | bootstrap | `DATABASE_URL` | — | none (today a localhost JDBC URL) | slice 01 | libpq URI instead of JDBC (slice 01 C3) |
| `spring.datasource.username`<br>env `SPRING_DATASOURCE_USERNAME`<br>`kelta-ai/src/main/resources/application.yml:13` | bootstrap | `DATABASE_URL` (user part) | — | none (today `kelta`) | slice 01 |  |

#### Redis

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `spring.data.redis.host`<br>env `SPRING_DATA_REDIS_HOST`<br>`kelta-ai/src/main/resources/application.yml:34` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.port`<br>env `SPRING_DATA_REDIS_PORT`<br>`kelta-ai/src/main/resources/application.yml:35` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |

### A.2 kelta-auth (58 items: bootstrap 14, setting 15, module-owned 13, dropped 16)

#### Identity

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.*`<br>`kelta-auth/src/main/java/io/kelta/auth/config/AuthProperties.java:11` | module-owned | binding class; its fields not listed below: `saml.sp-signing-certificate` / `saml.sp-signing-private-key` → credential `saml-sp`; `superset-client-id` / `-secret` / `-redirect-uri` → kn-analytics connected-app registration (P6); `internal-clients.<id>.secret` → dropped with internal auth | — | — | kn-identity · P5 | the SAML keys are the only fields with a target before P6 |
| `kelta.auth.bootstrap-admin-password`<br>env `KELTA_BOOTSTRAP_ADMIN_PASSWORD`<br>`kelta-auth/src/main/resources/application.yml:141` | bootstrap | kn-identity `KELTA_BOOTSTRAP_ADMIN_PASSWORD` | — | blank = a random password, printed once | kn-identity · P1·09a | secret, read once at first boot only |
| `kelta.auth.cookie-domain`<br>env `COOKIE_DOMAIN`<br>`kelta-auth/src/main/resources/application.yml:101` | dropped | — | — | — | — | a no-op today: the cookie domain is derived from each request's host (`kelta-auth/src/main/resources/application.yml:98-101`) |
| `kelta.auth.cors-allowed-origins`<br>env `CORS_ALLOWED_ORIGINS`<br>`kelta-auth/src/main/resources/application.yml:107` | setting | `identity.cors.allowed-origins` | P | `["http://localhost:5173"]` | kn-identity · P1·09a | a list instead of a comma-separated string |
| `kelta.auth.issuer-uri`<br>env `KELTA_AUTH_ISSUER_URI`<br>`kelta-auth/src/main/resources/application.yml:88` | bootstrap | kn-identity `KELTA_AUTH_ISSUER_URI` | — | none (today blank = derived from the request host) | kn-identity · P1·09a | spike e: one fixed issuer from the bootstrap config |
| `kelta.auth.jwk-set`<br>env `JWK_SET`<br>`kelta-auth/src/main/resources/application.yml:103` | bootstrap | kn-identity `JWK_SET` | — | none | kn-identity · P1·09a | signing keys; spike e reads today's value unchanged |
| `kelta.auth.ui-base-url`<br>env `UI_BASE_URL`<br>`kelta-auth/src/main/resources/application.yml:105` | setting | `platform.ui-base-url` | P | blank = no link (P1); `platform.public-base-url` from P2 (today `http://localhost:5173`) | core · P1·09a | (spec p1/09a X4e: the claim page's link) one key for the auth and worker values |
| `kelta.auth.worker-url`<br>env `WORKER_SERVICE_URL`<br>`kelta-auth/src/main/resources/application.yml:89` | bootstrap | kn-identity core address (`KN_CORE_URL`) | — | none (today `http://localhost:8081`) | kn-identity · P1·09a |  |

#### Identity jobs

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.authorization-retention.batch-size`<br>env `KELTA_AUTH_AUTHORIZATION_RETENTION_BATCH_SIZE`<br>`kelta-auth/src/main/resources/application.yml:132` | module-owned | `identity.authorization-retention.batch-size` | P | 500 | kn-identity · P5 |  |
| `kelta.auth.authorization-retention.enabled`<br>env `KELTA_AUTH_AUTHORIZATION_RETENTION_ENABLED`<br>`kelta-auth/src/main/resources/application.yml:129` | module-owned | job `identity-authorization-retention`: `enabled` | — | true | kn-identity · P5 |  |
| `kelta.auth.authorization-retention.grace`<br>env `KELTA_AUTH_AUTHORIZATION_RETENTION_GRACE`<br>`kelta-auth/src/main/resources/application.yml:131` | module-owned | `identity.authorization-retention.grace-seconds` | P | 86400 (1d) | kn-identity · P5 |  |
| `kelta.auth.authorization-retention.interval`<br>env `KELTA_AUTH_AUTHORIZATION_RETENTION_INTERVAL`<br>`kelta-auth/src/main/resources/application.yml:130` | module-owned | job `identity-authorization-retention`: `schedule` | — | every 1 h | kn-identity · P5 |  |
| `kelta.auth.authorization-retention.max-batches`<br>env `KELTA_AUTH_AUTHORIZATION_RETENTION_MAX_BATCHES`<br>`kelta-auth/src/main/resources/application.yml:133` | module-owned | `identity.authorization-retention.max-batches` | P | 100 | kn-identity · P5 |  |

#### Identity login

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.bot-challenge.enabled`<br>`kelta-auth/src/main/java/io/kelta/auth/service/botchallenge/AltchaBotChallengeVerifier.java:72` | module-owned | `identity.bot-challenge.enabled` | P N | false | kn-identity · P5 |  |
| `kelta.auth.bot-challenge.hmac-key`<br>`kelta-auth/src/main/java/io/kelta/auth/service/botchallenge/AltchaBotChallengeVerifier.java:73` | module-owned | credential `bot-challenge-hmac` | — | blank | kn-identity · P5 | secret |
| `kelta.auth.bot-challenge.max-number`<br>`kelta-auth/src/main/java/io/kelta/auth/service/botchallenge/AltchaBotChallengeVerifier.java:74` | module-owned | `identity.bot-challenge.max-number` | P | 100000 | kn-identity · P5 |  |
| `kelta.auth.bot-challenge.ttl-seconds`<br>`kelta-auth/src/main/java/io/kelta/auth/service/botchallenge/AltchaBotChallengeVerifier.java:75` | module-owned | `identity.bot-challenge.ttl-seconds` | P | 600 | kn-identity · P5 |  |
| `kelta.auth.direct-login.enabled`<br>env `DIRECT_LOGIN_ENABLED`<br>`kelta-auth/src/main/resources/application.yml:136` | setting | `identity.direct-login.enabled` (protected) | P | false | kn-identity · P1·09a | test-only endpoint; see C5 and Q20 |

#### Internal service auth

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.internal-auth.*`<br>`kelta-auth/src/main/java/io/kelta/auth/config/InternalAuthProperties.java:15` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables; kn has one mechanism (Q6) |
| `kelta.auth.internal-auth.client-id`<br>env `KELTA_AUTH_INTERNAL_AUTH_CLIENT_ID`<br>`kelta-auth/src/main/resources/application.yml:96` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables; kn has one mechanism (Q6) |
| `kelta.auth.internal-auth.client-secret`<br>env `KELTA_AUTH_INTERNAL_AUTH_CLIENT_SECRET`<br>`kelta-auth/src/main/resources/application.yml:97` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables; kn has one mechanism (Q6) |
| `kelta.auth.internal-auth.enabled`<br>env `KELTA_AUTH_INTERNAL_AUTH_ENABLED`<br>`kelta-auth/src/main/resources/application.yml:95` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables; kn has one mechanism (Q6) |
| `kelta.internal.token`<br>env `KELTA_INTERNAL_TOKEN`<br>`kelta-auth/src/main/resources/application.yml:157` | bootstrap | internal-call secret, proposed `KN_INTERNAL_TOKEN` | — | none | slice 01 struct · P1·09a | secret; Q6 |

#### Identity rate limits

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.rate-limit.federation-paths`<br>env `KELTA_AUTH_RATE_LIMIT_FEDERATION_PATHS`<br>`kelta-auth/src/main/resources/application.yml:148` | module-owned | `identity.rate-limit.federation-path-budgets` | P | 7 paths × 60 per minute (as today) | kn-identity · P5 | federation lands in P5 (`identity.oidc-federation`) |
| `kelta.auth.rate-limit.ip-paths`<br>`kelta-auth/src/main/java/io/kelta/auth/filter/PortalPublicRateLimitFilter.java:157` | module-owned | `identity.rate-limit.portal-path-budgets` | P | signup 5, login request 10, challenge 30, portal login 10 per minute | kn-identity · P5 | portal auth lands in P5 (`identity.headless-portal-auth`) |
| `kelta.auth.rate-limit.login-page-limit`<br>env `KELTA_AUTH_RATE_LIMIT_LOGIN_PAGE_LIMIT`<br>`kelta-auth/src/main/resources/application.yml:155` | setting | `identity.rate-limit.login-page-per-minute` | P | `null` | kn-identity · P2 | Unlimited by default; `null` is off, 1 is the minimum (spec p2/18) |
| `kelta.auth.rate-limit.password-reset-paths`<br>env `KELTA_AUTH_RATE_LIMIT_PASSWORD_RESET_PATHS`<br>`kelta-auth/src/main/resources/application.yml:152` | module-owned | `identity.rate-limit.password-reset-path-budgets` | P | 4 paths: 5, 10, 10, 20 per minute (as today) | kn-identity · P5 | forgot-password lands in P5 |
| `kelta.auth.rate-limit.trusted-proxy-count`<br>`kelta-auth/src/main/java/io/kelta/auth/filter/PortalPublicRateLimitFilter.java:164` | dropped | — | — | — | — | identity is reached only through the edge, which resolves the client address from `edge.trusted-proxies` |

#### Identity sessions

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.session.authenticated-timeout`<br>env `KELTA_AUTH_SESSION_AUTHENTICATED_TIMEOUT`<br>`kelta-auth/src/main/resources/application.yml:110` | setting | `identity.session.max-age-seconds` | P T N | 28800 (8h) | kn-identity · P1·09b | (spec 09b build 2026-11-01, its X1) Today's 8 h is the idle limit of a signed-in session; it becomes the absolute limit, and the idle limit is the row below (spec 09b C14, Q8). |
| `kelta.auth.session.cookie-name`<br>env `KELTA_AUTH_SESSION_COOKIE_NAME`<br>`kelta-auth/src/main/resources/application.yml:111` | setting | `identity.session.cookie-name` | P | `kelta_auth_session` | kn-identity · P1·09b |  |
| `kelta.auth.session.cookie-same-site`<br>env `KELTA_AUTH_SESSION_COOKIE_SAME_SITE`<br>`kelta-auth/src/main/resources/application.yml:116` | setting | `identity.session.cookie-same-site` | P | `None` (enum `Strict`, `Lax`, `None`) | kn-identity · P1·09b |  |
| `kelta.auth.session.cookie-secure`<br>env `KELTA_AUTH_SESSION_COOKIE_SECURE`<br>`kelta-auth/src/main/resources/application.yml:123` | setting | `identity.session.cookie-secure` | P | `auto` (enum `auto`, `always`, `never`) | kn-identity · P1·09b |  |
| `spring.session.timeout`<br>env `KELTA_AUTH_SESSION_TIMEOUT`<br>`kelta-auth/src/main/resources/application.yml:50` | setting | `identity.session.idle-timeout-seconds` | P T N | 1800 (30m) | kn-identity · P1·09b | (spec 09b build 2026-11-01, its X1) Today's 30 min is the idle limit before sign-in (spec 09a's `identity.authorize.pending-ttl-seconds`); here it is a new default for the signed-in idle limit (spec 09b C14). |

#### Security

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.encryption.key`<br>env `KELTA_ENCRYPTION_KEY`<br>`kelta-auth/src/main/resources/application.yml:70` | bootstrap | `KELTA_ENCRYPTION_KEY` | — | none | slice 01 |  |
| `kelta.outbound.allowed-private-cidrs`<br>env `KELTA_OUTBOUND_ALLOWED_PRIVATE_CIDRS`<br>`kelta-auth/src/main/resources/application.yml:76` | setting | `security.outbound.allowed-private-cidrs` (protected) | P | `[]` | core · P3 | shared with the worker key |
| `kelta.security.trusted-proxies`<br>env `KELTA_SECURITY_TRUSTED_PROXIES`<br>`kelta-auth/src/main/resources/application.yml:83` | setting | `edge.trusted-proxies` (protected) | P | `[]` | kn-edge · P1·10 | identity trusts the edge only |

#### Superset client

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.internal.superset-client-id`<br>env `SUPERSET_CLIENT_ID`<br>`kelta-auth/src/main/resources/application.yml:159` | dropped | — | — | — | — | dead: binds nothing, because `AuthProperties` reads `kelta.auth.superset-*` (`ConnectedAppRegistrar.java:177-184`); the registration moves with kn-analytics (P6) |
| `kelta.internal.superset-client-secret`<br>env `SUPERSET_CLIENT_SECRET`<br>`kelta-auth/src/main/resources/application.yml:160` | dropped | — | — | — | — | dead: binds nothing, because `AuthProperties` reads `kelta.auth.superset-*` (`ConnectedAppRegistrar.java:177-184`); the registration moves with kn-analytics (P6) |
| `kelta.internal.superset-redirect-uri`<br>env `SUPERSET_REDIRECT_URI`<br>`kelta-auth/src/main/resources/application.yml:161` | dropped | — | — | — | — | dead: binds nothing, because `AuthProperties` reads `kelta.auth.superset-*` (`ConnectedAppRegistrar.java:177-184`); the registration moves with kn-analytics (P6) |

#### Telemetry

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `logging.level.io.kelta.auth`<br>env `LOG_LEVEL`<br>`kelta-auth/src/main/resources/application.yml:209` | setting | `service.log-filter` | P | `info` | core · P1·04 | `KN_LOG` stays a startup override (slice 01 Q8) |
| `logging.level.org.springframework.security`<br>env `SECURITY_LOG_LEVEL`<br>`kelta-auth/src/main/resources/application.yml:210` | setting | `service.log-filter` (one directive in the same filter) | P | `info` | core · P1·04 | no Spring logger exists; per-crate directives go in the one filter |
| `management.opentelemetry.resource-attributes.service.instance.id`<br>env `HOSTNAME`<br>`kelta-auth/src/main/resources/application.yml:181` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | local | slice 01 Q8 | standard OTel resource attributes, not a Kelta variable |
| `management.opentelemetry.tracing.export.otlp.endpoint`<br>env `MANAGEMENT_OPENTELEMETRY_TRACING_EXPORT_OTLP_ENDPOINT`<br>`kelta-auth/src/main/resources/application.yml:194` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.otlp.metrics.export.url`<br>env `MANAGEMENT_OTLP_METRICS_EXPORT_URL`<br>`kelta-auth/src/main/resources/application.yml:205` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.tracing.sampling.probability`<br>env `OTEL_TRACES_SAMPLER_ARG`<br>`kelta-auth/src/main/resources/application.yml:199` | setting | `telemetry.traces.sample-ratio` | P | 1.0 | core · P1·04 | the sampler reads the value per trace, so it changes live |

#### Service and database

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `server.port`<br>env `SERVER_PORT`<br>`kelta-auth/src/main/resources/application.yml:2` | bootstrap | `SERVER_PORT` | — | 8080 | slice 01 |  |
| `spring.datasource.hikari.connection-timeout`<br>env `DB_POOL_CONNECTION_TIMEOUT_MS`<br>`kelta-auth/src/main/resources/application.yml:33` | setting | `db.pool.acquire-timeout-ms` | P | 20000 | core · P1·04 | enforced as a timeout around pool acquire, so it can change live |
| `spring.datasource.hikari.idle-timeout`<br>env `DB_POOL_IDLE_TIMEOUT_MS`<br>`kelta-auth/src/main/resources/application.yml:34` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.leak-detection-threshold`<br>env `DB_POOL_LEAK_DETECTION_MS`<br>`kelta-auth/src/main/resources/application.yml:36` | dropped | — | — | — | — | Hikari-only diagnostic; every remote call has its own enforced timeout (Rule 8) |
| `spring.datasource.hikari.max-lifetime`<br>env `DB_POOL_MAX_LIFETIME_MS`<br>`kelta-auth/src/main/resources/application.yml:35` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.maximum-pool-size`<br>env `DB_POOL_MAX`<br>`kelta-auth/src/main/resources/application.yml:31` | bootstrap | `DATABASE_POOL_MAX` | — | 10 | slice 01 | pool size cannot change live (slice 01 Q3) |
| `spring.datasource.hikari.minimum-idle`<br>env `DB_POOL_MIN_IDLE`<br>`kelta-auth/src/main/resources/application.yml:32` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.password`<br>env `DB_PASSWORD`<br>`kelta-auth/src/main/resources/application.yml:21` | bootstrap | `DATABASE_PASSWORD` | — | none (today `kelta`) | slice 01 | slice 01 C2/C3: no default |
| `spring.datasource.url`<br>env `DB_URL`<br>`kelta-auth/src/main/resources/application.yml:19` | bootstrap | `DATABASE_URL` | — | none (today a localhost JDBC URL) | slice 01 | libpq URI instead of JDBC (slice 01 C3) |
| `spring.datasource.username`<br>env `DB_USERNAME`<br>`kelta-auth/src/main/resources/application.yml:20` | bootstrap | `DATABASE_URL` (user part) | — | none (today `kelta`) | slice 01 |  |

#### Redis

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `spring.data.redis.host`<br>env `SPRING_DATA_REDIS_HOST`, `REDIS_HOST`<br>`kelta-auth/src/main/resources/application.yml:41` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.port`<br>env `SPRING_DATA_REDIS_PORT`, `REDIS_PORT`<br>`kelta-auth/src/main/resources/application.yml:42` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.session.data.redis.configure-action`<br>env `KELTA_AUTH_SESSION_REDIS_CONFIGURE_ACTION`<br>`kelta-auth/src/main/resources/application.yml:61` | dropped | — | — | — | — | Redis keyspace events; sessions live in NATS KV (spike h) |

### A.3 kelta-gateway (58 items: bootstrap 8, setting 25, credential 1, dropped 24)

#### Internal service auth

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.issuer-uri`<br>`kelta-gateway/src/main/java/io/kelta/gateway/config/InternalServiceAuthConfig.java:74` | dropped | — | — | — | — | read only by the internal-auth mechanism (`InternalServiceAuthConfig.java:74`) |
| `kelta.gateway.internal-auth.*`<br>`kelta-gateway/src/main/java/io/kelta/gateway/config/InternalAuthProperties.java:15` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables (Q6) |
| `kelta.gateway.internal-auth.client-id`<br>env `KELTA_GATEWAY_INTERNAL_AUTH_CLIENT_ID`<br>`kelta-gateway/src/main/resources/application.yml:110` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables (Q6) |
| `kelta.gateway.internal-auth.client-secret`<br>env `KELTA_GATEWAY_INTERNAL_AUTH_CLIENT_SECRET`<br>`kelta-gateway/src/main/resources/application.yml:111` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables (Q6) |
| `kelta.gateway.internal-auth.enabled`<br>env `KELTA_GATEWAY_INTERNAL_AUTH_ENABLED`<br>`kelta-gateway/src/main/resources/application.yml:109` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables (Q6) |

#### Routing

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.ai-service-url`<br>env `AI_SERVICE_URL`<br>`kelta-gateway/src/main/resources/application.yml:139` | dropped | — | — | — | — | edge routes come from the registry (Rule 7); a module registers its base URL when installed |
| `kelta.gateway.auth-service-url`<br>env `AUTH_SERVICE_URL`<br>`kelta-gateway/src/main/resources/application.yml:102` | dropped | — | — | — | — | edge routes come from the registry (Rule 7) |
| `kelta.gateway.worker-service-url`<br>env `WORKER_SERVICE_URL`<br>`kelta-gateway/src/main/resources/application.yml:94` | bootstrap | kn-edge core address (`KN_CORE_URL`) | — | none (today an in-cluster service) | kn-edge · P1·10 | the edge needs core's address to read the route registry |

#### Startup

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.bootstrap-retry.initial-delay-ms`<br>`kelta-gateway/src/main/resources/application.yml:126` | setting | `service.startup.backoff-initial-ms` | P | 1000 (today 2000) | core · P1·04 | slice 01 Q4; Q13 |
| `kelta.gateway.bootstrap-retry.max-delay-ms`<br>`kelta-gateway/src/main/resources/application.yml:127` | setting | `service.startup.backoff-max-ms` | P | 30000 | core · P1·04 | slice 01 Q4 |

#### Cerbos

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.cerbos.grpc-port`<br>env `CERBOS_GRPC_PORT`<br>`kelta-gateway/src/main/resources/application.yml:197` | dropped | — | — | — | — | Cerbos is replaced by in-process Cedar (spike b) |
| `kelta.gateway.cerbos.host`<br>env `CERBOS_HOST`<br>`kelta-gateway/src/main/resources/application.yml:196` | dropped | — | — | — | — | Cerbos is replaced by in-process Cedar (spike b) |

#### Geo

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.geo.db-path`<br>env `GEO_DB_PATH`<br>`kelta-gateway/src/main/resources/application.yml:186` | bootstrap | kn-edge `KN_EDGE_GEO_DB_PATH` | — | `/data/geoip/GeoLite2-City.mmdb` | kn-edge · P2 | a path on the pod's own volume |
| `kelta.gateway.geo.download-timeout-ms`<br>env `GEO_DOWNLOAD_TIMEOUT_MS`<br>`kelta-gateway/src/main/resources/application.yml:192` | setting | `edge.geo.download-timeout-ms` | P | 120000 | kn-edge · P2 |  |
| `kelta.gateway.geo.download-url`<br>`kelta-gateway/src/main/resources/application.yml:189` | setting | `edge.geo.download-url` | P | `<MaxMind download URL>` (as today) | kn-edge · P2 |  |
| `kelta.gateway.geo.enabled`<br>env `GEO_ENABLED`<br>`kelta-gateway/src/main/resources/application.yml:185` | setting | `edge.geo.enabled` | P | true | kn-edge · P2 |  |
| `kelta.gateway.geo.license-key`<br>env `MAXMIND_LICENSE_KEY`<br>`kelta-gateway/src/main/resources/application.yml:188` | credential | credential `maxmind` | — | blank | kn-edge · P2 | secret |
| `kelta.gateway.geo.refresh-ms`<br>env `GEO_REFRESH_MS`<br>`kelta-gateway/src/main/resources/application.yml:190` | setting | `edge.geo.refresh-interval-ms` | P | 86400000 | kn-edge · P2 |  |
| `kelta.gateway.geo.stale-after-days`<br>env `GEO_STALE_AFTER_DAYS`<br>`kelta-gateway/src/main/resources/application.yml:191` | setting | `edge.geo.stale-after-days` | P | 7 | kn-edge · P2 |  |

#### IP allowlist

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.ip-allowlist.enabled`<br>env `IP_ALLOWLIST_ENABLED`<br>`kelta-gateway/src/main/resources/application.yml:170` | dropped | — | — | — | — | a global off switch for a per-tenant security control; the tenant value of `edge.ip-allowlist.enabled` is the switch; no deployment manifest sets it |
| `kelta.gateway.ip-allowlist.trust-forwarded-for`<br>env `IP_ALLOWLIST_TRUST_XFF`<br>`kelta-gateway/src/main/resources/application.yml:179` | dropped | — | — | — | — | the edge resolves the client address once, from `edge.trusted-proxies`; no deployment manifest sets it |

#### PAT

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.pat-grace-max-entries`<br>env `KELTA_GATEWAY_PAT_GRACE_MAX_ENTRIES`<br>`kelta-gateway/src/main/resources/application.yml:119` | setting | `edge.pat.grace-cache-max-entries` | P | 10000 | kn-edge · P2 |  |
| `kelta.gateway.pat-grace-ttl-seconds`<br>env `KELTA_GATEWAY_PAT_GRACE_TTL_SECONDS`<br>`kelta-gateway/src/main/resources/application.yml:118` | setting | `edge.pat.grace-seconds` | P | 300 | kn-edge · P2 |  |
| `kelta.gateway.pat-last-used.max-tokens`<br>env `KELTA_GATEWAY_PAT_LAST_USED_MAX_TOKENS`<br>`kelta-gateway/src/main/resources/application.yml:136` | setting | `edge.pat.last-used-max-tokens` | P | 10000 | kn-edge · P2 |  |
| `kelta.gateway.pat-last-used.window-seconds`<br>env `KELTA_GATEWAY_PAT_LAST_USED_WINDOW_SECONDS`<br>`kelta-gateway/src/main/resources/application.yml:135` | setting | `edge.pat.last-used-window-seconds` | P | 300 | kn-edge · P2 |  |

#### Rate limits

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.rate-limit.exempt-cidrs`<br>env `RATE_LIMIT_EXEMPT_CIDRS`<br>`kelta-gateway/src/main/resources/application.yml:164` | setting | `edge.rate-limit.exempt-cidrs` (protected) | P | `[]` | kn-edge · P2 |  |
| `kelta.gateway.rate-limit.ip-paths`<br>env `RATE_LIMIT_IP_PATHS`<br>`kelta-gateway/src/main/resources/application.yml:154` | setting | `edge.rate-limit.ip-path-budgets` | P | `[]`: no entries (spec p2/18) | kn-edge · P2 |  |
| `kelta.gateway.rate-limit.user-share`<br>`kelta-gateway/src/main/java/io/kelta/gateway/ratelimit/RateLimitFilter.java:83` | setting | `edge.rate-limit.user-share` | P T | `null`: no member cap (spec p2/18) | kn-edge · P2 |  |

#### Root document

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.root.docs-url`<br>env `KELTA_GATEWAY_ROOT_DOCS_URL`<br>`kelta-gateway/src/main/resources/application.yml:91` | setting | `edge.root.docs-url` | P | `https://<platform host>/docs` | kn-edge · P1·10 |  |
| `kelta.gateway.root.service-name`<br>env `KELTA_GATEWAY_ROOT_SERVICE_NAME`<br>`kelta-gateway/src/main/resources/application.yml:90` | setting | `edge.root.service-name` | P | `kelta-api` | kn-edge · P1·10 |  |

#### Authentication

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.security.anonymous-only-public-paths`<br>`kelta-gateway/src/main/resources/application.yml:220` | dropped | — | — | — | — | route metadata: each registered route declares its authentication mode (Rule 7, slice 10) |
| `kelta.gateway.security.identity-cache-ttl-minutes`<br>`kelta-gateway/src/main/java/io/kelta/gateway/auth/UserIdentityResolutionFilter.java:55` | setting | `edge.identity-cache.ttl-seconds` | P | 300 | kn-edge · P1·10 | a backstop; identity changes invalidate over NATS |
| `kelta.gateway.security.jwt-clock-skew-seconds`<br>`kelta-gateway/src/main/resources/application.yml:201` | setting | `edge.jwt.clock-skew-seconds` | P | 30 | kn-edge · P1·10 |  |
| `kelta.gateway.security.permissions-cache-ttl-minutes`<br>env `PERMISSIONS_CACHE_TTL`<br>`kelta-gateway/src/main/resources/application.yml:203` | dropped | — | — | — | — | dead: no Java reference |
| `kelta.gateway.security.permissions-enabled`<br>env `PERMISSIONS_ENABLED`<br>`kelta-gateway/src/main/resources/application.yml:202` | dropped | — | — | — | — | switches authorization off; authorization is not optional; no deployment manifest sets it |
| `kelta.gateway.security.public-paths`<br>`kelta-gateway/src/main/resources/application.yml:214` | dropped | — | — | — | — | route metadata (Rule 7, slice 10) |
| `kelta.gateway.security.unauthenticated-paths`<br>`kelta-gateway/src/main/resources/application.yml:236` | dropped | — | — | — | — | route metadata (Rule 7, slice 10) |
| `kelta.security.trusted-proxies`<br>env `KELTA_SECURITY_TRUSTED_PROXIES`<br>`kelta-gateway/src/main/resources/application.yml:75` | setting | `edge.trusted-proxies` (protected) | P | `[]` | kn-edge · P1·10 |  |
| `spring.security.oauth2.resourceserver.jwt.issuer-uri`<br>env `OIDC_ISSUER_URI`, `JWT_ISSUER_URI`, `KELTA_AUTH_ISSUER_URI`<br>`kelta-gateway/src/main/resources/application.yml:40` | bootstrap | kn-edge `KELTA_AUTH_ISSUER_URI` | — | none (today `http://localhost:8080`) | kn-edge · P1·10 | same variable as kn-identity |

#### Tenant resolution

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.gateway.tenant-slug.cache-refresh-ms`<br>`kelta-gateway/src/main/resources/application.yml:82` | setting | `cache.backstop-ttl-seconds` | P | 600 (today 60000 ms) | core · P1·04 | the tenant registry is NATS-invalidated (Rule 3); the TTL is only a backstop |
| `kelta.gateway.tenant-slug.enabled`<br>env `TENANT_SLUG_ENABLED`<br>`kelta-gateway/src/main/resources/application.yml:79` | setting | `edge.tenant-slug.enabled` | P | true | kn-edge · P1·10 |  |
| `kelta.gateway.tenant-slug.platform-paths`<br>`kelta-gateway/src/main/resources/application.yml:81` | dropped | — | — | — | — | route metadata: platform routes are not tenant-scoped (Rule 7, slice 10) |
| `kelta.gateway.tenant-slug.require-prefix`<br>env `TENANT_SLUG_REQUIRE_PREFIX`<br>`kelta-gateway/src/main/resources/application.yml:80` | setting | `edge.tenant-slug.require-prefix` | P | false | kn-edge · P1·10 |  |

#### NATS

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.nats.connection-name`<br>`kelta-gateway/src/main/resources/application.yml:63` | dropped | — | — | — | — | each process names its NATS connection after its binary (slice 05) |
| `kelta.nats.url`<br>env `NATS_URL`<br>`kelta-gateway/src/main/resources/application.yml:62` | bootstrap | `NATS_URL` | — | none | slice 01 |  |

#### Telemetry

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `management.opentelemetry.resource-attributes.service.instance.id`<br>env `HOSTNAME`<br>`kelta-gateway/src/main/resources/application.yml:267` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | local | slice 01 Q8 | standard OTel resource attributes, not a Kelta variable |
| `management.opentelemetry.tracing.export.otlp.endpoint`<br>env `MANAGEMENT_OPENTELEMETRY_TRACING_EXPORT_OTLP_ENDPOINT`<br>`kelta-gateway/src/main/resources/application.yml:280` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.otlp.metrics.export.url`<br>env `MANAGEMENT_OTLP_METRICS_EXPORT_URL`<br>`kelta-gateway/src/main/resources/application.yml:291` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.tracing.sampling.probability`<br>env `OTEL_TRACES_SAMPLER_ARG`<br>`kelta-gateway/src/main/resources/application.yml:285` | setting | `telemetry.traces.sample-ratio` | P | 1.0 | core · P1·04 | the sampler reads the value per trace, so it changes live |

#### Upstream HTTP client

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `spring.cloud.gateway.httpclient.pool.acquire-timeout`<br>env `GATEWAY_HTTPCLIENT_ACQUIRE_TIMEOUT_MS`<br>`kelta-gateway/src/main/resources/application.yml:56` | setting | `edge.upstream.acquire-timeout-ms` | P | 5000 | kn-edge · P1·10 |  |
| `spring.cloud.gateway.httpclient.pool.max-connections`<br>env `GATEWAY_HTTPCLIENT_MAX_CONNECTIONS`<br>`kelta-gateway/src/main/resources/application.yml:54` | bootstrap | kn-edge `KN_EDGE_UPSTREAM_POOL_MAX` | — | 2000 | kn-edge · P1·10 | pool size fixed at start, like `DATABASE_POOL_MAX` |
| `spring.cloud.gateway.httpclient.pool.max-idle-time`<br>env `GATEWAY_HTTPCLIENT_MAX_IDLE_TIME`<br>`kelta-gateway/src/main/resources/application.yml:55` | setting | `edge.upstream.idle-timeout-ms` | P | 30000 | kn-edge · P1·10 |  |

#### Redis

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `spring.data.redis.host`<br>env `REDIS_HOST`<br>`kelta-gateway/src/main/resources/application.yml:24` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.lettuce.pool.max-active`<br>env `REDIS_POOL_MAX_ACTIVE`<br>`kelta-gateway/src/main/resources/application.yml:32` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.lettuce.pool.max-idle`<br>env `REDIS_POOL_MAX_IDLE`<br>`kelta-gateway/src/main/resources/application.yml:31` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.lettuce.pool.max-wait`<br>env `REDIS_POOL_MAX_WAIT_MS`<br>`kelta-gateway/src/main/resources/application.yml:33` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.lettuce.pool.min-idle`<br>env `REDIS_POOL_MIN_IDLE`<br>`kelta-gateway/src/main/resources/application.yml:30` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.port`<br>env `REDIS_PORT`<br>`kelta-gateway/src/main/resources/application.yml:25` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |

### A.4 kelta-mcp (8 items: bootstrap 4, setting 1, module-owned 3)

#### MCP

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.mcp.*`<br>`kelta-mcp/src/main/java/io/kelta/mcp/config/McpProperties.java:5` | module-owned | binding class; its fields not listed below: `rate-limit.bucket-capacity` → `mcp.rate-limit.bucket-capacity` (P T, 60); `rate-limit.refill-per-second` → `mcp.rate-limit.refill-per-second` (P T, 30.0) | — | — | kn-mcp · P5 |  |
| `kelta.mcp.gateway-url`<br>env `GATEWAY_URL`<br>`kelta-mcp/src/main/resources/application.yml:21` | bootstrap | kn-mcp edge address (`KN_EDGE_URL`) | — | none (today an in-cluster service) | kn-mcp · P5 |  |
| `kelta.mcp.session-ttl-minutes`<br>env `MCP_SESSION_TTL_MINUTES`<br>`kelta-mcp/src/main/resources/application.yml:22` | module-owned | `mcp.session.ttl-minutes` | P | 30 | kn-mcp · P5 |  |
| `kelta.mcp.tool-timeout-ms`<br>env `MCP_TOOL_TIMEOUT_MS`<br>`kelta-mcp/src/main/resources/application.yml:23` | module-owned | `mcp.tool.timeout-ms` | P | 60000 | kn-mcp · P5 |  |

#### Telemetry

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `management.opentelemetry.resource-attributes.service.instance.id`<br>env `HOSTNAME`<br>`kelta-mcp/src/main/resources/application.yml:49` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | local | slice 01 Q8 | standard OTel resource attributes, not a Kelta variable |
| `management.otlp.metrics.export.url`<br>env `MANAGEMENT_OTLP_METRICS_EXPORT_URL`<br>`kelta-mcp/src/main/resources/application.yml:53` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.tracing.sampling.probability`<br>env `OTEL_TRACES_SAMPLER_ARG`<br>`kelta-mcp/src/main/resources/application.yml:58` | setting | `telemetry.traces.sample-ratio` | P | 1.0 | core · P1·04 | the sampler reads the value per trace, so it changes live |

#### Service and database

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `server.port`<br>env `SERVER_PORT`<br>`kelta-mcp/src/main/resources/application.yml:2` | bootstrap | `SERVER_PORT` | — | 8080 | slice 01 |  |

### A.5 runtime libraries (4 items: setting 3, dropped 1)

#### runtime-core

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.encryption.master-key`<br>`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/service/FieldEncryptionService.java:26` | dropped | — | — | — | — | dead: production wiring passes `null` for `FieldEncryptionService` (`KeltaRuntimeAutoConfiguration.java:156-158`); unset, the class makes a random key per process |
| `kelta.query.default-page-size`<br>`kelta-platform/runtime/runtime-core/src/main/resources/application.properties:17` | setting | `query.page-size.default` | P T N (R U later, Q29) | 20 | core · P1·04 (read by slice 08) | the property is dead today: the value is the constant `Pagination.DEFAULT_PAGE_SIZE` |
| `kelta.query.max-page-size`<br>`kelta-platform/runtime/runtime-core/src/main/resources/application.properties:18` | setting | `query.page-size.max-internal` | P | 1000 | core · P1·04 (read by slice 08) | dead property; constant `Pagination.MAX_PAGE_SIZE`. The HTTP clamp `MAX_HTTP_PAGE_SIZE` (200) becomes `query.page-size.max-http` (P T, 200) |

#### runtime-messaging-nats

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.nats.*`<br>`kelta-platform/runtime/runtime-messaging-nats/src/main/java/io/kelta/runtime/messaging/nats/NatsProperties.java:10` | setting | its fields not listed elsewhere: `max-inflight-publishes` dropped (review 2026-11-01: the relay has no in-flight cap, spec 05 C11); `max-event-payload-bytes` → `events.max-payload-bytes` (P, 0 = the server's `max_payload` minus 65 536 bytes, spec 05 Q23) | P | see Becomes | core · P1·05 | `url` and `connection-name` are classified under each service |

### A.6 kelta-worker (205 items: bootstrap 12, setting 29, setting (job row) 8, module-owned 108, dropped 48)

#### Alerting

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.alerts.webhook-url`<br>env `KELTA_ALERTS_WEBHOOK_URL`<br>`kelta-worker/src/main/resources/application.yml:149` | module-owned | credential `webhook-url` (platform fallback) | — | blank | kn-alerting · P6 | a webhook URL often embeds a bearer secret; the tenant value is `settings.alerts.webhookUrl` (Appendix B) |
| `kelta.availability.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/availability/AvailabilityMatchService.java:71` | module-owned | `alerting.availability.enabled` | P N | true | kn-alerting · P6 |  |
| `kelta.availability.suppression-minutes`<br>`kelta-worker/src/main/java/io/kelta/worker/service/availability/AvailabilityMatchService.java:72` | module-owned | `alerting.availability.suppression-minutes` | P N | 30 | kn-alerting · P6 |  |
| `kelta.seo.generation.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/seo/SeoPageGenerationService.java:53` | module-owned | job `alerting-seo-pages`: `enabled` | — | true | kn-alerting · P6 |  |
| `kelta.seo.generation.min-watchers`<br>`kelta-worker/src/main/java/io/kelta/worker/service/seo/SeoPageGenerationService.java:54` | module-owned | `alerting.seo.min-watchers` | P N | 5 | kn-alerting · P6 |  |
| `kelta.seo.generation.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/seo/SeoPageGenerationService.java:64` | module-owned | job `alerting-seo-pages`: `schedule` | — | every 24 h | kn-alerting · P6 |  |
| `kelta.watch.promotable-sources`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/WatchController.java:135` | module-owned | `alerting.watch.promotable-sources` | P | `[]` | kn-alerting · P6 |  |

#### Analytics

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.analytics.retention.batch-size`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:49` | module-owned | `analytics.capture-retention.batch-size` | P | 1000 | kn-analytics · P6 |  |
| `kelta.analytics.retention.dry-run`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:47` | module-owned | `analytics.capture-retention.dry-run` | P N | true | kn-analytics · P6 |  |
| `kelta.analytics.retention.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:46` | module-owned | job `analytics-capture-retention`: `enabled` | — | true | kn-analytics · P6 |  |
| `kelta.analytics.retention.max-age-days`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:48` | module-owned | `analytics.capture-retention.max-age-days` | P T N | 90 | kn-analytics · P6 |  |
| `kelta.analytics.retention.max-batches`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:50` | module-owned | `analytics.capture-retention.max-batches` | P | 20 | kn-analytics · P6 |  |
| `kelta.analytics.retention.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/analytics/AnalyticsRetentionSweep.java:62` | module-owned | job `analytics-capture-retention`: `schedule` | — | every 1 h | kn-analytics · P6 |  |
| `kelta.superset.admin-password`<br>env `SUPERSET_ADMIN_PASSWORD`<br>`kelta-worker/src/main/resources/application.yml:193` | module-owned | credential `superset-admin` | — | blank | kn-analytics · P6 | secret |
| `kelta.superset.admin-username`<br>env `SUPERSET_ADMIN_USERNAME`<br>`kelta-worker/src/main/resources/application.yml:192` | module-owned | `analytics.superset.admin-username` | P | `admin` | kn-analytics · P6 |  |
| `kelta.superset.public-url`<br>env `SUPERSET_PUBLIC_URL`, `SUPERSET_URL`<br>`kelta-worker/src/main/resources/application.yml:191` | module-owned | `analytics.superset.public-url` | P | blank | kn-analytics · P6 |  |
| `kelta.superset.url`<br>env `SUPERSET_URL`<br>`kelta-worker/src/main/resources/application.yml:190` | module-owned | `analytics.superset.url` | P | blank | kn-analytics · P6 |  |
| `kelta.worker.superset.database-host`<br>env `SUPERSET_DATABASE_HOST`<br>`kelta-worker/src/main/resources/application.yml:182` | module-owned | `analytics.superset.database-host` | P | blank | kn-analytics · P6 |  |
| `kelta.worker.superset.database-name`<br>env `SUPERSET_DATABASE_NAME`<br>`kelta-worker/src/main/resources/application.yml:184` | module-owned | `analytics.superset.database-name` | P | blank | kn-analytics · P6 |  |
| `kelta.worker.superset.database-port`<br>env `SUPERSET_DATABASE_PORT`<br>`kelta-worker/src/main/resources/application.yml:183` | module-owned | `analytics.superset.database-port` | P | blank | kn-analytics · P6 |  |

#### API

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.api.docs.server-url`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/OpenApiController.java:41` | setting | `api.docs.server-url` | P | blank = the request's origin | core · P2 |  |
| `kelta.api.max-batch-operations`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/AtomicOperationsController.java:80` | setting | `query.atomic.max-operations` | P T | 100 | core · P2 |  |

#### Identity calls

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.auth.internal-url`<br>env `KELTA_AUTH_INTERNAL_URL`<br>`kelta-worker/src/main/resources/application.yml:128` | dropped | — | — | — | — | core no longer calls identity: session revocation goes through a NATS KV watch (spike h) and module access tokens come from the module host's own signer (ROADMAP `core-modules`) |
| `kelta.auth.issuer-uri`<br>env `KELTA_AUTH_ISSUER_URI`<br>`kelta-worker/src/main/resources/application.yml:123` | dropped | — | — | — | — | duplicate of kn-identity's bootstrap issuer; core reads it from identity's registry entry (Q6). Today's default is `https://auth.<platform host>` |
| `kelta.connected-app.token-gen-rate-limit`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/ConnectedAppTokenController.java:44` | dropped | — | — | — | — | its feature is dropped (inventory `core.identity-data.connected-app-token-mint`: drop) |

#### Data operations

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.bulk.processor.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/config/BulkJobProcessorConfig.java:33` | module-owned | job `dataops-bulk-jobs`: `schedule` (a fallback; the queue wakes on `LISTEN/NOTIFY`) | — | every 10 s | kn-dataops · P6 |  |

#### Campaigns

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.campaigns.*`<br>`kelta-worker/src/main/java/io/kelta/worker/config/CampaignProperties.java:19` | module-owned | binding class only; fields below | — | — | kn-campaigns · P6 | today startup fails without a tracking secret |
| `kelta.campaigns.batch-size`<br>env `CAMPAIGN_BATCH_SIZE`<br>`kelta-worker/src/main/resources/application.yml:266` | module-owned | `campaigns.send.batch-size` | P | 5 | kn-campaigns · P6 |  |
| `kelta.campaigns.daily-send-limit`<br>env `CAMPAIGN_DAILY_SEND_LIMIT`<br>`kelta-worker/src/main/resources/application.yml:270` | module-owned | `campaigns.send.daily-limit` | P T | 50000 | kn-campaigns · P6 | the per-tenant budget is the `campaignEmailsPerDay` quota (Appendix B) |
| `kelta.campaigns.poll-interval-ms`<br>env `CAMPAIGN_POLL_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:265` | module-owned | job `campaigns-runner`: `schedule` | — | every 15 s | kn-campaigns · P6 |  |
| `kelta.campaigns.runner-enabled`<br>env `CAMPAIGN_RUNNER_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:264` | module-owned | job `campaigns-runner`: `enabled` | — | true | kn-campaigns · P6 | a `@ConditionalOnProperty` today |
| `kelta.campaigns.send-rate-per-second`<br>env `CAMPAIGN_SEND_RATE_PER_SECOND`<br>`kelta-worker/src/main/resources/application.yml:268` | module-owned | `campaigns.send.rate-per-second` | P T | 20 | kn-campaigns · P6 |  |
| `kelta.campaigns.tracking-base-url`<br>env `CAMPAIGN_TRACKING_BASE_URL`, `EXTERNAL_BASE_URL`<br>`kelta-worker/src/main/resources/application.yml:272` | module-owned | `campaigns.tracking.base-url` | P | blank = `platform.public-base-url` | kn-campaigns · P6 |  |
| `kelta.campaigns.tracking-secret`<br>env `CAMPAIGN_TRACKING_SECRET`<br>`kelta-worker/src/main/resources/application.yml:274` | module-owned | credential `campaign-tracking` | — | blank | kn-campaigns · P6 | secret |

#### Credentials

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.credentials.cache.max-size`<br>`kelta-worker/src/main/java/io/kelta/worker/service/credential/CredentialResolverImpl.java:56` | setting | `credentials.cache.max-entries` | P | 1000 | core · P3 | the handler rebuilds the cache when the value changes |
| `kelta.credentials.cache.ttl-seconds`<br>`kelta-worker/src/main/java/io/kelta/worker/service/credential/CredentialResolverImpl.java:55` | setting | `credentials.cache.ttl-seconds` | P | 300 | core · P3 |  |
| `kelta.credentials.oauth-redirect-uri`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/CredentialController.java:74` | setting | `credentials.oauth.redirect-uri` | P | blank = derived from `platform.public-base-url` | core · P3 |  |

#### Notifications

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.email.enabled`<br>env `EMAIL_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:262` | module-owned | `notify.email.enabled` | P | true | kn-notify · P2 | a `@ConditionalOnProperty` today |
| `kelta.email.from-address`<br>env `EMAIL_FROM_ADDRESS`<br>`kelta-worker/src/main/resources/application.yml:260` | module-owned | `notify.email.from-address` | P N | `noreply@<platform host>` | kn-notify · P2 | tenant value from `tenant.email_from_address` (Appendix B) |
| `kelta.email.from-name`<br>env `EMAIL_FROM_NAME`<br>`kelta-worker/src/main/resources/application.yml:261` | module-owned | `notify.email.from-name` | P N | `Kelta Platform` | kn-notify · P2 | tenant value from `tenant.email_from_name` |
| `kelta.push.apns.auth-key-path`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:97` | module-owned | credential `apns` (auth key) | — | blank | kn-notify · P5 | secret |
| `kelta.push.apns.bundle-id`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:96` | module-owned | credential `apns` (field) | — | blank | kn-notify · P5 |  |
| `kelta.push.apns.key-id`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:95` | module-owned | credential `apns` (field) | — | blank | kn-notify · P5 |  |
| `kelta.push.apns.sandbox`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:98` | module-owned | `notify.push.apns.sandbox` | P N | false | kn-notify · P5 |  |
| `kelta.push.apns.team-id`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:94` | module-owned | credential `apns` (field) | — | blank | kn-notify · P5 |  |
| `kelta.push.fcm.credentials-path`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/FcmPushProvider.java:81` | module-owned | credential `fcm` (service-account key) | — | blank | kn-notify · P5 | secret |
| `kelta.push.fcm.project-id`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/FcmPushProvider.java:80` | module-owned | credential `fcm` (field) | — | blank | kn-notify · P5 |  |
| `kelta.push.provider`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/ApnsPushProvider.java:60` | module-owned | `notify.push.provider` (`providers` catalog) | P N | `apns` | kn-notify · P5 | a `@ConditionalOnProperty` today |
| `kelta.push.vapid.private-key`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/WebPushProvider.java:85` | module-owned | credential `vapid` | — | blank | kn-notify · P5 | secret |
| `kelta.push.vapid.public-key`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/WebPushProvider.java:84` | module-owned | credential `vapid` (public half, served to browsers) | — | blank | kn-notify · P5 |  |
| `kelta.push.vapid.subject`<br>`kelta-worker/src/main/java/io/kelta/worker/service/push/WebPushProvider.java:86` | module-owned | `notify.push.vapid-subject` | P | blank | kn-notify · P5 |  |
| `kelta.sms.provider`<br>env `KELTA_SMS_PROVIDER`<br>`kelta-worker/src/main/resources/application.yml:154` | module-owned | `notify.sms.provider` (`providers` catalog) | P N | `log` | kn-notify · P5 | a `@ConditionalOnProperty` today |
| `kelta.sms.twilio.account-sid`<br>env `TWILIO_ACCOUNT_SID`<br>`kelta-worker/src/main/resources/application.yml:156` | module-owned | credential `twilio` (field) | — | blank | kn-notify · P5 |  |
| `kelta.sms.twilio.auth-token`<br>env `TWILIO_AUTH_TOKEN`<br>`kelta-worker/src/main/resources/application.yml:160` | module-owned | credential `twilio` | — | blank | kn-notify · P5 | secret |
| `kelta.sms.twilio.from-number`<br>env `TWILIO_FROM_NUMBER`<br>`kelta-worker/src/main/resources/application.yml:161` | module-owned | `notify.sms.from-number` | P N | blank | kn-notify · P5 |  |
| `kelta.sms.twilio.key-sid`<br>env `TWILIO_KEY_SID`<br>`kelta-worker/src/main/resources/application.yml:159` | module-owned | credential `twilio` (field) | — | blank | kn-notify · P5 |  |
| `spring.mail.host`<br>env `SMTP_HOST`<br>`kelta-worker/src/main/resources/application.yml:50` | module-owned | `notify.smtp.host` (the platform SMTP provider) | P | `localhost` | kn-notify · P2 | a tenant's own SMTP server is a credential |
| `spring.mail.password`<br>env `SMTP_PASSWORD`<br>`kelta-worker/src/main/resources/application.yml:53` | module-owned | credential `smtp` (platform) | — | blank | kn-notify · P2 | secret |
| `spring.mail.port`<br>env `SMTP_PORT`<br>`kelta-worker/src/main/resources/application.yml:51` | module-owned | `notify.smtp.port` | P | 1025 | kn-notify · P2 |  |
| `spring.mail.properties.mail.smtp.auth`<br>env `SMTP_AUTH`<br>`kelta-worker/src/main/resources/application.yml:55` | module-owned | `notify.smtp.auth` | P | false | kn-notify · P2 |  |
| `spring.mail.properties.mail.smtp.starttls.enable`<br>env `SMTP_STARTTLS`<br>`kelta-worker/src/main/resources/application.yml:56` | module-owned | `notify.smtp.starttls` | P | false | kn-notify · P2 |  |
| `spring.mail.username`<br>env `SMTP_USERNAME`<br>`kelta-worker/src/main/resources/application.yml:52` | module-owned | credential `smtp` (platform; user name goes with the password) | — | blank | kn-notify · P2 |  |

#### Security

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.encryption.key`<br>env `KELTA_ENCRYPTION_KEY`<br>`kelta-worker/src/main/resources/application.yml:110` | bootstrap | `KELTA_ENCRYPTION_KEY` | — | none | slice 01 |  |
| `kelta.encryption.required`<br>`kelta-worker/src/main/resources/application.yml:113` | dropped | — | — | — | — | always required: startup refuses a blank key (slice 01 R15) |
| `kelta.gateway.security.permissions-enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/CsvImportController.java:63` | dropped | — | — | — | — | switches field security and CSV import checks off; authorization is not optional |
| `kelta.internal.token`<br>env `KELTA_INTERNAL_TOKEN`<br>`kelta-worker/src/main/resources/application.yml:276` | bootstrap | internal-call secret, proposed `KN_INTERNAL_TOKEN` | — | none | slice 01 struct · P1·09a | secret; Q6 |
| `kelta.outbound.allowed-private-cidrs`<br>env `KELTA_OUTBOUND_ALLOWED_PRIVATE_CIDRS`<br>`kelta-worker/src/main/resources/application.yml:121` | setting | `security.outbound.allowed-private-cidrs` (protected) | P | `[]` | core · P3 |  |
| `kelta.security.user-revocation-ttl`<br>env `KELTA_SECURITY_USER_REVOCATION_TTL`<br>`kelta-worker/src/main/resources/application.yml:134` | dropped | — | — | — | — | (spec 09b build 2026-11-01, its X2) Each `KN_REVOCATIONS` marker carries its own TTL, the token's expiry plus 120 s (spec 09b Q16), so no retention setting is needed. |

#### Platform URLs

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.external-base-url`<br>env `EXTERNAL_BASE_URL`<br>`kelta-worker/src/main/resources/application.yml:135` | setting | `platform.public-base-url` | P | blank | core · P2·13 | claim links use this when platform.ui-base-url is blank; the dev setup writes its stack origin |
| `kelta.platform.version`<br>env `KELTA_VERSION`<br>`kelta-worker/src/main/resources/application.yml:106` | dropped | — | — | — | — | compiled into the binary; `/actuator/info` reports it (slice 01) |
| `kelta.ui-base-url`<br>env `KELTA_UI_BASE_URL`, `EXTERNAL_BASE_URL`<br>`kelta-worker/src/main/resources/application.yml:139` | setting | `platform.ui-base-url` | P | blank = no link (P1); `platform.public-base-url` from P2 | core · P1·09a | spec p1/09a X4e |

#### Flows

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.flow.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/config/FlowConfig.java:63` | dropped | — | — | — | — | conditional wiring (Rule 6); a flow is paused by deactivating it, which is data |
| `kelta.flow.executor.pool-size`<br>`kelta-worker/src/main/java/io/kelta/worker/config/FlowConfig.java:106` | setting | `flows.executor.max-concurrent` | P | 10 | core · P3 |  |
| `kelta.flow.resume.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/config/FlowResumePollerConfig.java:32` | setting (job row) | job `flow-wait-resume`: `enabled` | — | true | core · P3 | a `@ConditionalOnProperty` today |
| `kelta.flow.resume.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/config/FlowResumePollerConfig.java:49` | setting (job row) | job `flow-wait-resume`: `schedule` | — | every 10 s | core · P3 |  |
| `kelta.flow.retention.batch-size`<br>env `FLOW_RETENTION_BATCH_SIZE`<br>`kelta-worker/src/main/resources/application.yml:209` | setting | `retention.batch-size` (shared, spec p3/04 C16) | P | 1000 | core · P3 |  |
| `kelta.flow.retention.dry-run`<br>env `FLOW_RETENTION_DRY_RUN`<br>`kelta-worker/src/main/resources/application.yml:207` | setting | `flows.log-retention.dry-run` | P N | true | core · P3 |  |
| `kelta.flow.retention.enabled`<br>env `FLOW_RETENTION_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:206` | setting (job row) | job `flow-runs-retention`: `active` (spec p3/04) | — | true | core · P3 |  |
| `kelta.flow.retention.max-age-days`<br>env `FLOW_RETENTION_MAX_AGE_DAYS`<br>`kelta-worker/src/main/resources/application.yml:208` | setting | `flows.log-retention.max-age-days` | P T N | 60 | core · P3 |  |
| `kelta.flow.retention.max-batches`<br>env `FLOW_RETENTION_MAX_BATCHES`<br>`kelta-worker/src/main/resources/application.yml:213` | setting | `retention.max-batches` (shared, spec p3/04 C16) | P | 20 | core · P3 |  |
| `kelta.flow.retention.poll-interval-ms`<br>env `FLOW_RETENTION_POLL_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:214` | setting (job row) | job `flow-runs-retention`: `cron` (spec p3/04: daily) | — | every 1 h | core · P3 |  |
| `kelta.flow.stale-running-hours`<br>env `FLOW_STALE_RUNNING_HOURS`<br>`kelta-worker/src/main/resources/application.yml:225` | setting | `flows.stale-running-hours` | P | 24 | core · P3 |  |
| `kelta.flow.step-log.max-snapshot-bytes`<br>env `FLOW_STEP_LOG_MAX_SNAPSHOT_BYTES`<br>`kelta-worker/src/main/resources/application.yml:233` | setting | `flows.step-log.max-snapshot-bytes` | P T | 65536 | core · P3 |  |
| `kelta.script.timeout-seconds`<br>`kelta-worker/src/main/java/io/kelta/worker/config/FlowConfig.java:177` | setting | `scripts.timeout-ms` | P T | 30000 | core · P3 |  |

#### Observability

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.loki.url`<br>env `LOKI_URL`<br>`kelta-worker/src/main/resources/application.yml:296` | module-owned | `observability.logs.query-url` | P | `<in-cluster service>` | kn-observability · P5 |  |
| `kelta.mimir.url`<br>env `MIMIR_URL`<br>`kelta-worker/src/main/resources/application.yml:298` | module-owned | `observability.metrics.query-url` | P | `<in-cluster service>` | kn-observability · P5 |  |
| `kelta.observability.request-logging.enabled`<br>env `REQUEST_LOGGING_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:301` | module-owned | `observability.request-log.enabled` | P N | true | kn-observability · P5 |  |
| `kelta.observability.request-logging.exclude-paths`<br>`kelta-worker/src/main/resources/application.yml:305` | dropped | — | — | — | — | dead: the filter hardcodes its exclusions (`SpanBodyEnrichmentFilter.java:37-39`) |
| `kelta.observability.request-logging.max-body-size`<br>`kelta-worker/src/main/resources/application.yml:302` | module-owned | `observability.request-log.max-body-bytes` | P | 16384 | kn-observability · P5 |  |
| `kelta.observability.request-logging.sensitive-body-fields`<br>`kelta-worker/src/main/resources/application.yml:304` | dropped | — | — | — | — | dead: the redactor hardcodes its list |
| `kelta.observability.request-logging.sensitive-headers`<br>`kelta-worker/src/main/resources/application.yml:303` | dropped | — | — | — | — | dead: the redactor hardcodes its list |
| `kelta.observability.tenant-otlp.*`<br>`kelta-worker/src/main/java/io/kelta/worker/observability/TenantOtlpProperties.java:26` | module-owned | per-tenant OTLP export target: tenant settings `observability.otlp-export.*` + a credential | N | none | kn-observability · P5 | the config fallback keyed by tenant id is dropped (Rule 0); the DB-backed registry is the source today |
| `kelta.tempo.url`<br>env `TEMPO_URL`<br>`kelta-worker/src/main/resources/application.yml:294` | module-owned | `observability.traces.query-url` | P | `<in-cluster service>` | kn-observability · P5 |  |

#### Support

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.mailbox.app-base-url`<br>env `KELTA_MAILBOX_APP_BASE_URL`, `EXTERNAL_BASE_URL`<br>`kelta-worker/src/main/resources/application.yml:351` | module-owned | `support.mailbox.app-base-url` | P | blank = `platform.public-base-url` | kn-support · P6 |  |
| `kelta.mailbox.secret-rotation-overlap-minutes`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSecretService.java:68` | module-owned | `support.mailbox.secret-rotation-overlap-minutes` | P | 1440 | kn-support · P6 |  |
| `kelta.mailbox.ses-inbound.access-key`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SesInboundMailStore.java:50` | module-owned | credential `aws` (SES inbound) | — | blank | kn-support · P6 | secret |
| `kelta.mailbox.ses-inbound.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SesInboundMailStore.java:48` | module-owned | `support.mailbox.ses-inbound.enabled` | P | false | kn-support · P6 |  |
| `kelta.mailbox.ses-inbound.region`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SesInboundMailStore.java:49` | module-owned | `support.mailbox.ses-inbound.region` | P | `us-east-1` | kn-support · P6 |  |
| `kelta.mailbox.ses-inbound.secret-key`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SesInboundMailStore.java:51` | module-owned | credential `aws` (SES inbound) | — | blank | kn-support · P6 | secret |
| `kelta.mailbox.sla.batch-size`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:57` | module-owned | `support.sla.batch-size` | P | 200 | kn-support · P6 |  |
| `kelta.mailbox.sla.breach-2-offset-minutes`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:59` | module-owned | `support.sla.breach-2-offset-minutes` | P N | 60 | kn-support · P6 |  |
| `kelta.mailbox.sla.breach-3-offset-minutes`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:60` | module-owned | `support.sla.breach-3-offset-minutes` | P N | 240 | kn-support · P6 |  |
| `kelta.mailbox.sla.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:56` | module-owned | job `support-sla`: `enabled` | — | true | kn-support · P6 |  |
| `kelta.mailbox.sla.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:72` | module-owned | job `support-sla`: `schedule` | — | every 60 s | kn-support · P6 |  |
| `kelta.mailbox.sla.warn-offset-minutes`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/MailboxSlaSweep.java:58` | module-owned | `support.sla.warn-offset-minutes` | P N | -30 | kn-support · P6 |  |
| `kelta.mailbox.verp-secret`<br>env `KELTA_MAILBOX_VERP_SECRET`<br>`kelta-worker/src/main/resources/application.yml:347` | module-owned | credential `mailbox-verp` | — | blank | kn-support · P6 | secret |
| `kelta.support.autoreply.batch-size`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SupportAutoReplySweep.java:56` | module-owned | `support.autoreply.batch-size` | P | 50 | kn-support · P6 |  |
| `kelta.support.autoreply.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SupportAutoReplySweep.java:54` | module-owned | job `support-autoreply`: `enabled` | — | true | kn-support · P6 |  |
| `kelta.support.autoreply.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SupportAutoReplySweep.java:76` | module-owned | job `support-autoreply`: `schedule` | — | every 60 s | kn-support · P6 |  |
| `kelta.support.autoreply.shadow-mode`<br>`kelta-worker/src/main/java/io/kelta/worker/service/mailbox/SupportAutoReplySweep.java:55` | module-owned | `support.autoreply.shadow-mode` | P N | true | kn-support · P6 |  |

#### Modules

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.modules.allowed-hosts`<br>env `KELTA_MODULE_ALLOWED_HOSTS`<br>`kelta-worker/src/main/resources/application.yml:92` | setting | `modules.allowed-hosts` (protected) | P | `[]` | not built: `net.egress.allowed-hosts` is the one list (spec p4/04 C26) |  |
| `kelta.modules.external.event-backoff`<br>env `KELTA_MODULES_EXTERNAL_EVENT_BACKOFF`<br>`kelta-worker/src/main/resources/application.yml:102` | setting | `modules.events.backoff-seconds` | P | `[5, 30, 120, 600, 3600]` | core · P4·05 | a list of integers instead of `5s,30s,2m,10m,1h` (spec p4/05 C25) |
| `kelta.modules.external.reconcile-enabled`<br>env `KELTA_MODULES_EXTERNAL_RECONCILE_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:97` | setting (job row) | job `module-reconcile`: `enabled` | — | true | core · P4 |  |
| `kelta.modules.external.reconcile-interval-ms`<br>env `KELTA_MODULES_EXTERNAL_RECONCILE_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:98` | setting (job row) | job `module-reconcile`: `schedule` | — | every 60 s | core · P4 |  |
| `kelta.modules.issuer`<br>env `KELTA_MODULE_ISSUER`, `EXTERNAL_BASE_URL`<br>`kelta-worker/src/main/resources/application.yml:87` | dropped | — | — | — | — | derived, as today: `platform.public-base-url` + `/api/modules` |
| `kelta.modules.load-retry.enabled`<br>env `KELTA_MODULES_LOAD_RETRY_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:74` | dropped | — | — | — | — | retries loading module JARs; the JAR SPI is gone (inventory `core.modules.jar-runtime`: change) |
| `kelta.modules.load-retry.escalate-after-attempts`<br>env `KELTA_MODULES_LOAD_RETRY_ESCALATE_AFTER_ATTEMPTS`<br>`kelta-worker/src/main/resources/application.yml:78` | dropped | — | — | — | — | retries loading module JARs; the JAR SPI is gone (inventory `core.modules.jar-runtime`: change) |
| `kelta.modules.load-retry.initial-backoff-ms`<br>env `KELTA_MODULES_LOAD_RETRY_INITIAL_BACKOFF_MS`<br>`kelta-worker/src/main/resources/application.yml:76` | dropped | — | — | — | — | retries loading module JARs; the JAR SPI is gone (inventory `core.modules.jar-runtime`: change) |
| `kelta.modules.load-retry.max-backoff-ms`<br>env `KELTA_MODULES_LOAD_RETRY_MAX_BACKOFF_MS`<br>`kelta-worker/src/main/resources/application.yml:77` | dropped | — | — | — | — | retries loading module JARs; the JAR SPI is gone (inventory `core.modules.jar-runtime`: change) |
| `kelta.modules.load-retry.poll-interval-ms`<br>env `KELTA_MODULES_LOAD_RETRY_POLL_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:75` | dropped | — | — | — | — | retries loading module JARs; the JAR SPI is gone (inventory `core.modules.jar-runtime`: change) |
| `kelta.modules.platform-signing-key`<br>env `KELTA_MODULE_SIGNING_KEY`<br>`kelta-worker/src/main/resources/application.yml:84` | bootstrap | `KELTA_MODULE_SIGNING_KEY` | — | blank = external modules cannot be installed | slice 01 |  |
| `kelta.modules.runtime.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/config/ModuleConfig.java:81` | dropped | — | — | — | — | conditional wiring for the JAR runtime |
| `kelta.modules.signing.algorithm`<br>`kelta-worker/src/main/java/io/kelta/worker/module/ModuleSignatureVerifier.java:72` | dropped | — | — | — | — | JAR signature verification; the JAR SPI is gone |
| `kelta.modules.signing.public-key`<br>`kelta-worker/src/main/java/io/kelta/worker/module/ModuleSignatureVerifier.java:71` | dropped | — | — | — | — | JAR signature verification; the JAR SPI is gone |
| `kelta.modules.signing.required`<br>`kelta-worker/src/main/java/io/kelta/worker/module/ModuleSignatureVerifier.java:73` | dropped | — | — | — | — | JAR signature verification; the JAR SPI is gone |
| `kelta.modules.stub-mode`<br>env `KELTA_MODULES_STUB_MODE`<br>`kelta-worker/src/main/resources/application.yml:66` | dropped | — | — | — | — | inventory `core.modules.stub-mode`: drop |

#### NATS

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.nats.connection-name`<br>`kelta-worker/src/main/resources/application.yml:342` | dropped | — | — | — | — | each process names its NATS connection after its binary (slice 05) |
| `kelta.nats.url`<br>env `NATS_URL`<br>`kelta-worker/src/main/resources/application.yml:341` | bootstrap | `NATS_URL` | — | none | slice 01 |  |

#### Audit

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.record-version.retention.batch-size`<br>env `RECORD_VERSION_RETENTION_BATCH_SIZE`<br>`kelta-worker/src/main/resources/application.yml:254` | setting | `retention.batch-size` (shared, spec p3/04 C16) | P | 1000 | core · P3 | slice 03 Q7; Q22 |
| `kelta.record-version.retention.dry-run`<br>env `RECORD_VERSION_RETENTION_DRY_RUN`<br>`kelta-worker/src/main/resources/application.yml:244` | setting | `history.retention.dry-run` | P N | true | core · P3 (spec p3/04) | slice 03 Q7; Q22 |
| `kelta.record-version.retention.enabled`<br>env `RECORD_VERSION_RETENTION_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:243` | setting (job row) | job `history-retention`: `enabled` | — | true | core · P2 | slice 03 Q7; Q22 |
| `kelta.record-version.retention.max-age-days`<br>env `RECORD_VERSION_RETENTION_MAX_AGE_DAYS`<br>`kelta-worker/src/main/resources/application.yml:249` | setting | `history.retention.max-age-days` | P T N | 365 | core · P3 (spec p3/04) | slice 03 Q7; Q22 |
| `kelta.record-version.retention.max-batches`<br>env `RECORD_VERSION_RETENTION_MAX_BATCHES`<br>`kelta-worker/src/main/resources/application.yml:257` | setting | `retention.max-batches` (shared, spec p3/04 C16) | P | 20 | core · P3 | slice 03 Q7; Q22 |
| `kelta.record-version.retention.max-versions-per-record`<br>env `RECORD_VERSION_RETENTION_MAX_VERSIONS_PER_RECORD`<br>`kelta-worker/src/main/resources/application.yml:253` | setting | `history.retention.max-versions-per-record` | P T N | 0 (no cap) | core · P3 (spec p3/04) | slice 03 Q7; Q22 |
| `kelta.record-version.retention.poll-interval-ms`<br>env `RECORD_VERSION_RETENTION_POLL_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:258` | setting (job row) | job `history-retention`: `schedule` | — | every 1 h | core · P2 | slice 03 Q7; Q22 |

#### Jobs

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.scheduler.enabled`<br>env `SCHEDULER_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:291` | setting | `jobs.scheduler.enabled` | P | true | core · P3 | pauses every scheduled job; a `@ConditionalOnProperty` today |
| `kelta.scheduler.poll-interval-ms`<br>env `SCHEDULER_POLL_INTERVAL_MS`<br>`kelta-worker/src/main/resources/application.yml:292` | setting | `jobs.scheduler.poll-interval-ms` | P | 60000 | core · P3 |  |

#### SCIM

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.scim.public-url`<br>env `KELTA_PUBLIC_URL`<br>`kelta-worker/src/main/resources/application.yml:144` | module-owned | `scim.public-base-url` | P N | blank = `platform.public-base-url` | kn-scim · P6 |  |

#### Files

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.storage.media.access-key`<br>env `KELTA_MEDIA_ACCESS_KEY`<br>`kelta-worker/src/main/resources/application.yml:335` | module-owned | credential `s3` (media) | — | blank | kn-files · P5 | secret |
| `kelta.storage.media.bucket`<br>env `KELTA_MEDIA_BUCKET`<br>`kelta-worker/src/main/resources/application.yml:334` | module-owned | `files.media.bucket` | P | `kelta-media` | kn-files · P5 |  |
| `kelta.storage.media.enabled`<br>env `KELTA_MEDIA_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:330` | module-owned | `files.media.enabled` | P N | false | kn-files · P5 |  |
| `kelta.storage.media.endpoint`<br>env `KELTA_MEDIA_ENDPOINT`<br>`kelta-worker/src/main/resources/application.yml:331` | module-owned | `files.media.endpoint` | P | blank | kn-files · P5 |  |
| `kelta.storage.media.max-file-size`<br>env `KELTA_MEDIA_MAX_FILE_SIZE`<br>`kelta-worker/src/main/resources/application.yml:338` | module-owned | `files.media.max-file-bytes` | P T N | 15728640 | kn-files · P5 |  |
| `kelta.storage.media.presigned-url-expiry-minutes`<br>env `KELTA_MEDIA_URL_EXPIRY_MINUTES`<br>`kelta-worker/src/main/resources/application.yml:339` | module-owned | `files.media.presigned-url-ttl-seconds` | P | 900 (15 min) | kn-files · P5 |  |
| `kelta.storage.media.public-endpoint`<br>env `KELTA_MEDIA_PUBLIC_ENDPOINT`<br>`kelta-worker/src/main/resources/application.yml:332` | module-owned | `files.media.public-endpoint` | P | blank | kn-files · P5 |  |
| `kelta.storage.media.region`<br>env `KELTA_MEDIA_REGION`<br>`kelta-worker/src/main/resources/application.yml:333` | module-owned | `files.media.region` | P | `garage` | kn-files · P5 |  |
| `kelta.storage.media.secret-key`<br>env `KELTA_MEDIA_SECRET_KEY`<br>`kelta-worker/src/main/resources/application.yml:336` | module-owned | credential `s3` (media) | — | blank | kn-files · P5 | secret |
| `kelta.storage.s3.*`<br>`kelta-worker/src/main/java/io/kelta/worker/config/S3ConfigProperties.java:15` | module-owned | binding class; its field not listed below: `max-file-size` (52428800) → `files.attachments.max-file-bytes` (P T N) | — | — | kn-files · P5 |  |
| `kelta.storage.s3.access-key`<br>env `KELTA_S3_ACCESS_KEY`<br>`kelta-worker/src/main/resources/application.yml:320` | module-owned | credential `s3` (attachments) | — | blank | kn-files · P5 | secret |
| `kelta.storage.s3.bucket`<br>env `KELTA_S3_BUCKET`<br>`kelta-worker/src/main/resources/application.yml:319` | module-owned | `files.attachments.bucket` | P | `kelta-attachments` | kn-files · P5 |  |
| `kelta.storage.s3.enabled`<br>env `KELTA_S3_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:315` | module-owned | `files.attachments.enabled` | P | false | kn-files · P5 |  |
| `kelta.storage.s3.endpoint`<br>env `KELTA_S3_ENDPOINT`<br>`kelta-worker/src/main/resources/application.yml:316` | module-owned | `files.attachments.endpoint` | P | `http://localhost:3900` | kn-files · P5 |  |
| `kelta.storage.s3.presigned-url-expiry-minutes`<br>env `KELTA_S3_URL_EXPIRY_MINUTES`<br>`kelta-worker/src/main/resources/application.yml:322` | module-owned | `files.attachments.presigned-url-ttl-seconds` | P | 900 (15 min) | kn-files · P5 |  |
| `kelta.storage.s3.public-endpoint`<br>env `KELTA_S3_PUBLIC_ENDPOINT`<br>`kelta-worker/src/main/resources/application.yml:317` | module-owned | `files.attachments.public-endpoint` | P | blank (today a real host, `<platform host>`) | kn-files · P5 | Rule 0: no real host as a default |
| `kelta.storage.s3.region`<br>env `KELTA_S3_REGION`<br>`kelta-worker/src/main/resources/application.yml:318` | module-owned | `files.attachments.region` | P | `garage` | kn-files · P5 |  |
| `kelta.storage.s3.secret-key`<br>env `KELTA_S3_SECRET_KEY`<br>`kelta-worker/src/main/resources/application.yml:321` | module-owned | credential `s3` (attachments) | — | blank | kn-files · P5 | secret |

#### Storage

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.storage.mode`<br>`kelta-worker/src/main/resources/application.yml:307` | dropped | — | — | — | — | dead: no Java reference |
| `kelta.storage.schema-bootstrap.enabled`<br>env `KELTA_SCHEMA_BOOTSTRAP_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:313` | dropped | — | — | — | — | DDL for every active collection is a fixed post-migrate step (slice 02 migrate contract, step 5); pods never run it |

#### Webhooks

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.svix.auth-token`<br>env `SVIX_AUTH_TOKEN`<br>`kelta-worker/src/main/resources/application.yml:188` | dropped | — | — | — | — | Svix is replaced by native outbound webhooks in kn-webhooks (ROADMAP Modules) |
| `kelta.svix.public-url`<br>env `SVIX_PUBLIC_URL`, `SVIX_SERVER_URL`<br>`kelta-worker/src/main/resources/application.yml:187` | dropped | — | — | — | — | Svix is replaced by native outbound webhooks in kn-webhooks (ROADMAP Modules) |
| `kelta.svix.server-url`<br>env `SVIX_SERVER_URL`<br>`kelta-worker/src/main/resources/application.yml:186` | dropped | — | — | — | — | Svix is replaced by native outbound webhooks in kn-webhooks (ROADMAP Modules) |

#### Telehealth

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.telehealth.auto-archive.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/telehealth/AutoArchiveSweep.java:52` | module-owned | job `telehealth-auto-archive`: `enabled` | — | true | kn-telehealth · P6 |  |
| `kelta.telehealth.auto-archive.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/telehealth/AutoArchiveSweep.java:59` | module-owned | job `telehealth-auto-archive`: `schedule` | — | every 60 s | kn-telehealth · P6 |  |
| `kelta.telehealth.livekit.api-key`<br>env `KELTA_LIVEKIT_API_KEY`<br>`kelta-worker/src/main/resources/application.yml:288` | module-owned | credential `livekit` (field) | — | blank | kn-telehealth · P6 |  |
| `kelta.telehealth.livekit.api-secret`<br>env `KELTA_LIVEKIT_API_SECRET`<br>`kelta-worker/src/main/resources/application.yml:289` | module-owned | credential `livekit` | — | blank | kn-telehealth · P6 | secret |
| `kelta.telehealth.livekit.url`<br>env `KELTA_LIVEKIT_URL`<br>`kelta-worker/src/main/resources/application.yml:287` | module-owned | `telehealth.livekit.url` | P | blank | kn-telehealth · P6 |  |
| `kelta.telehealth.reminders.enabled`<br>env `TELEHEALTH_REMINDERS_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:281` | module-owned | job `telehealth-reminders`: `enabled` | — | true | kn-telehealth · P6 |  |
| `kelta.telehealth.reminders.offset-minutes`<br>env `TELEHEALTH_REMINDER_OFFSET_MINUTES`<br>`kelta-worker/src/main/resources/application.yml:282` | module-owned | `telehealth.reminders.offset-minutes` | P N | 60 | kn-telehealth · P6 |  |
| `kelta.telehealth.reminders.poll-interval-ms`<br>env `TELEHEALTH_REMINDER_POLL_MS`<br>`kelta-worker/src/main/resources/application.yml:283` | module-owned | job `telehealth-reminders`: `schedule` | — | every 60 s | kn-telehealth · P6 |  |
| `kelta.telehealth.retention.enabled`<br>`kelta-worker/src/main/java/io/kelta/worker/service/telehealth/RetentionPurgeSweep.java:61` | module-owned | job `telehealth-retention`: `enabled` | — | true | kn-telehealth · P6 |  |
| `kelta.telehealth.retention.poll-interval-ms`<br>`kelta-worker/src/main/java/io/kelta/worker/service/telehealth/RetentionPurgeSweep.java:70` | module-owned | job `telehealth-retention`: `schedule` | — | every 1 h | kn-telehealth · P6 |  |
| `kelta.telehealth.retention.purge-dry-run`<br>`kelta-worker/src/main/java/io/kelta/worker/service/telehealth/RetentionPurgeSweep.java:62` | module-owned | `telehealth.retention.purge-dry-run` | P N | true | kn-telehealth · P6 |  |
| `kelta.telehealth.visit-secret`<br>env `KELTA_TELEHEALTH_VISIT_SECRET`<br>`kelta-worker/src/main/resources/application.yml:279` | module-owned | credential `telehealth-visit` | — | blank | kn-telehealth · P6 | secret |

#### Worker process

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.worker.*`<br>`kelta-worker/src/main/java/io/kelta/worker/config/WorkerProperties.java:21` | dropped | — | — | — | — | binding class only; its three fields are classified individually |
| `kelta.worker.id`<br>env `WORKER_ID`<br>`kelta-worker/src/main/resources/application.yml:163` | dropped | — | — | — | — | each process derives its instance id at start (pod name, else random), as OpenTelemetry does |
| `kelta.worker.tenant-concurrency-limit`<br>`kelta-worker/src/main/java/io/kelta/worker/service/TenantConcurrencyLimiter.java:36` | setting | `tenancy.request-concurrency` | P T N | 10 | core · P2 |  |

#### Cerbos

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.worker.cerbos-cb-cooldown-seconds`<br>env `CERBOS_CB_COOLDOWN_SECONDS`<br>`kelta-worker/src/main/resources/application.yml:170` | dropped | — | — | — | — | Cerbos circuit breaker; Cedar runs in-process (spike b) |
| `kelta.worker.cerbos-cb-threshold`<br>env `CERBOS_CB_THRESHOLD`<br>`kelta-worker/src/main/resources/application.yml:169` | dropped | — | — | — | — | Cerbos circuit breaker; Cedar runs in-process (spike b) |
| `kelta.worker.cerbos.admin-password`<br>`kelta-worker/src/main/java/io/kelta/worker/service/CerbosPolicySyncService.java:74` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b). Also a built-in default secret (reference finding) |
| `kelta.worker.cerbos.admin-username`<br>`kelta-worker/src/main/java/io/kelta/worker/service/CerbosPolicySyncService.java:73` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |
| `kelta.worker.cerbos.grpc-port`<br>env `CERBOS_GRPC_PORT`<br>`kelta-worker/src/main/resources/application.yml:173` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |
| `kelta.worker.cerbos.host`<br>env `CERBOS_HOST`<br>`kelta-worker/src/main/resources/application.yml:172` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |
| `kelta.worker.cerbos.http-port`<br>`kelta-worker/src/main/java/io/kelta/worker/service/CerbosPolicySyncService.java:72` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |
| `kelta.worker.cerbos.seed.force`<br>env `CERBOS_SEED_FORCE`<br>`kelta-worker/src/main/resources/application.yml:177` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |
| `kelta.worker.cerbos.sync-debounce-millis`<br>`kelta-worker/src/main/java/io/kelta/worker/service/CerbosPolicySyncCoalescer.java:46` | dropped | — | — | — | — | Cerbos policy store; Cedar policies compile in-process (spike b) |

#### Internal service auth

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.worker.internal-auth.*`<br>`kelta-worker/src/main/java/io/kelta/worker/config/InternalAuthProperties.java:12` | dropped | — | — | — | — | rollout flag for a second internal-auth mechanism that no deployment manifest enables (Q6) |
| `kelta.worker.internal-auth.enabled`<br>env `KELTA_WORKER_INTERNAL_AUTH_ENABLED`<br>`kelta-worker/src/main/resources/application.yml:168` | dropped | — | — | — | — | rollout flag; no deployment manifest enables it (Q6) |

#### Telemetry

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `management.opentelemetry.resource-attributes.service.instance.id`<br>env `HOSTNAME`<br>`kelta-worker/src/main/resources/application.yml:379` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | local | slice 01 Q8 | standard OTel resource attributes, not a Kelta variable |
| `management.opentelemetry.tracing.export.otlp.endpoint`<br>env `MANAGEMENT_OPENTELEMETRY_TRACING_EXPORT_OTLP_ENDPOINT`<br>`kelta-worker/src/main/resources/application.yml:392` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.otlp.metrics.export.url`<br>env `MANAGEMENT_OTLP_METRICS_EXPORT_URL`<br>`kelta-worker/src/main/resources/application.yml:403` | bootstrap | `OTEL_EXPORTER_OTLP_ENDPOINT` | — | unset = no export | slice 01 | one endpoint for traces, metrics and logs |
| `management.tracing.sampling.probability`<br>env `OTEL_TRACES_SAMPLER_ARG`<br>`kelta-worker/src/main/resources/application.yml:397` | setting | `telemetry.traces.sample-ratio` | P | 1.0 | core · P1·04 | the sampler reads the value per trace, so it changes live |

#### Service and database

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `server.port`<br>env `SERVER_PORT`<br>`kelta-worker/src/main/resources/application.yml:2` | bootstrap | `SERVER_PORT` | — | 8080 | slice 01 |  |
| `spring.datasource.hikari.connection-timeout`<br>env `DB_POOL_CONNECTION_TIMEOUT_MS`<br>`kelta-worker/src/main/resources/application.yml:21` | setting | `db.pool.acquire-timeout-ms` | P | 20000 | core · P1·04 | enforced as a timeout around pool acquire, so it can change live |
| `spring.datasource.hikari.idle-timeout`<br>env `DB_POOL_IDLE_TIMEOUT_MS`<br>`kelta-worker/src/main/resources/application.yml:22` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.leak-detection-threshold`<br>env `DB_POOL_LEAK_DETECTION_MS`<br>`kelta-worker/src/main/resources/application.yml:24` | dropped | — | — | — | — | Hikari-only diagnostic; every remote call has its own enforced timeout (Rule 8) |
| `spring.datasource.hikari.max-lifetime`<br>env `DB_POOL_MAX_LIFETIME_MS`<br>`kelta-worker/src/main/resources/application.yml:23` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.hikari.maximum-pool-size`<br>env `DB_POOL_MAX`<br>`kelta-worker/src/main/resources/application.yml:19` | bootstrap | `DATABASE_POOL_MAX` | — | 10 | slice 01 | pool size cannot change live (slice 01 Q3) |
| `spring.datasource.hikari.minimum-idle`<br>env `DB_POOL_MIN_IDLE`<br>`kelta-worker/src/main/resources/application.yml:20` | dropped | — | — | — | — | sqlx pool option fixed when the pool is built; no deployment manifest sets it |
| `spring.datasource.password`<br>env `SPRING_DATASOURCE_PASSWORD`<br>`kelta-worker/src/main/resources/application.yml:14` | bootstrap | `DATABASE_PASSWORD` | — | none (today `kelta`) | slice 01 | slice 01 C2/C3: no default |
| `spring.datasource.url`<br>env `SPRING_DATASOURCE_URL`<br>`kelta-worker/src/main/resources/application.yml:12` | bootstrap | `DATABASE_URL` | — | none (today a localhost JDBC URL) | slice 01 | libpq URI instead of JDBC (slice 01 C3) |
| `spring.datasource.username`<br>env `SPRING_DATASOURCE_USERNAME`<br>`kelta-worker/src/main/resources/application.yml:13` | bootstrap | `DATABASE_URL` (user part) | — | none (today `kelta`) | slice 01 |  |

#### Redis

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `spring.data.redis.host`<br>env `SPRING_DATA_REDIS_HOST`<br>`kelta-worker/src/main/resources/application.yml:43` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |
| `spring.data.redis.port`<br>env `SPRING_DATA_REDIS_PORT`<br>`kelta-worker/src/main/resources/application.yml:44` | dropped | — | — | — | — | Redis is gone: sessions and revocation in NATS KV, rate limits GCRA + KV sync (spike h) |

#### Migrate profile

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `kelta.bulk.processor.enabled` (`migrate` profile)<br>`kelta-worker/src/main/resources/application-migrate.yml:22` | dropped | — | — | — | — | the migrate binary never starts a job loop (slice 02 migrate contract) |
| `kelta.scheduler.enabled` (`migrate` profile)<br>`kelta-worker/src/main/resources/application-migrate.yml:24` | dropped | — | — | — | — | the migrate binary never starts a job loop (slice 02 migrate contract) |


### A.7 Knobs the inventory missed

The properties extractor finds `${…}` placeholders in `application.yml` files and
`@ConfigurationProperties` / `@Value` keys with a `kelta.` or Spring prefix. It misses
`@Value("${ENV_VAR:…}")` reads of a bare environment variable, Spring keys with a literal value
and no variable, and `System.getenv` reads. These are the ones found while writing this spec; they
are classified the same way but are not part of the 357 count (Q15).

| Item | Class | Becomes | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|---|---|
| `CORS_ALLOWED_ORIGIN_PATTERN`<br>`kelta-gateway/src/main/java/io/kelta/gateway/config/SecurityConfig.java:47` | setting | `edge.cors.allowed-origin-patterns` | P N | `[]` | kn-edge · P1·10 | a JSON array of patterns; today one pattern string |
| `OTEL_COLLECTOR_URL`<br>`kelta-gateway/src/main/java/io/kelta/gateway/config/RouteInitializer.java:55` | module-owned | `observability.collector.url` | P | `<in-cluster service>` | kn-observability · P5 | the browser telemetry proxy route |
| `spring.codec.max-in-memory-size` (gateway)<br>`kelta-gateway/src/main/resources/application.yml:19` | dropped | — | — | — | — | Spring WebFlux buffer limit; `edge.request.max-body-bytes` covers what a client sees |
| `RequestSize` filter `maxSize` (gateway)<br>`kelta-gateway/src/main/resources/application.yml:46-48` | setting | `edge.request.max-body-bytes` | P T N | 10485760 | kn-edge · P1·10 | answer and error code stay as today (slice 10) |
| `spring.cloud.gateway.httpclient.connect-timeout`<br>`kelta-gateway/src/main/resources/application.yml:50` | setting | `edge.upstream.connect-timeout-ms` | P | 5000 | kn-edge · P1·10 | |
| `spring.cloud.gateway.httpclient.response-timeout`<br>`kelta-gateway/src/main/resources/application.yml:51` | setting | `edge.upstream.response-timeout-ms` | P | 120000 | kn-edge · P1·10 | |
| `spring.cloud.gateway.httpclient.max-header-size`<br>`kelta-gateway/src/main/resources/application.yml:52` | setting | `edge.request.max-header-bytes` | P | 16384 | kn-edge · P1·10 | |
| `spring.lifecycle.timeout-per-shutdown-phase` (worker, ai, mcp)<br>`kelta-worker/src/main/resources/application.yml:58`; `kelta-ai/src/main/resources/application.yml:37`; `kelta-mcp/src/main/resources/application.yml:12` | setting | `service.shutdown.deadline-ms` | P | 30000 | core · P1·04 | one key for every kn process (slice 01 Q4) |
| `spring.flyway.*` (worker, both profiles)<br>`kelta-worker/src/main/resources/application.yml:26-39`; `kelta-worker/src/main/resources/application-migrate.yml:5` | dropped | — | — | — | — | `kn-core migrate` has its own runner and checks (slice 02 migrate contract) |
| `HOSTNAME`<br>`kelta-worker/src/main/java/io/kelta/worker/controller/ModuleController.java:649` | bootstrap | OpenTelemetry resource detection (`HOSTNAME`) | — | `unknown` | slice 01 | the pod name in a module health answer |

### A.8 Spec 05's event settings (review 2026-11-01)

Spec 05's Settings, as setting keys. They are new keys, not `property:*` items, so they are not
part of the 357 count; `events.max-payload-bytes` is the A.5 `kelta.nats.*` row. The Phase 1
keys are seeded by this slice (Seeded definitions). The `events.consumer.*` keys land with the
first work consumer, the Phase 2 search slice (spec 05 Q11).

| Key | Scopes | Default | Owner · lands | Note |
|---|---|---|---|---|
| `events.outbox.relay.tasks`, `.batch-size`, `.poll-ms`, `.ack-timeout-ms`, `.idle-in-transaction-timeout-ms` | P | 4, 500, 100, 5000, 15000 | core · P1·04 (read by slice 05) | renamed from spec 05's first-draft `outbox.relay.*` |
| `events.broadcast.idle-heartbeat-ms` | P | 5000 | core · P1·04 (read by slice 05) | |
| `events.subscribe.retry-ms` | P | 5000 | core · P1·04 (read by slice 05) | today 5 s |
| `events.stale-filter.max-records` | P | 100000 | core · P1·04 (read by slice 05) | |
| `events.outbox.stats-interval-ms` | P | 15000 | core · P1·04 (read by slice 05) | (build 2026-11-01) slice 05's relay gauges; a compiled default until this slice |
| `events.stream.<slug>.max-age-ms`, `.duplicate-window-ms` | P | the stream's declared values (spec 05 Streams) | core · P1·04 for `kelta-records`, `kn-config`, `kn-inval`; each later stream with its slice | `<slug>` is the stream name in lower case with `-` for `_`; a module's streams use keys in the module's own namespace |
| `events.consumer.ack-wait-ms`, `.handler-timeout-ms`, `.max-deliver`, `.nak-delay-ms` | P | 30000, 25000, 5, 2000 | core · P2 (first work consumer) | `handler-timeout-ms` must stay below `ack-wait-ms` |
| `events.publish.max-in-flight` | — | — | — | dropped: the relay has no in-flight cap (spec 05 C11) |

## Appendix B — today's tenant settings, toggles and other stores

### B.1 `tenant` columns (`MIG/V1__baseline.sql:2532-2556`; `RC/model/system/CoreSystemCollections.java:24-56`)

| Column | Becomes | Scopes | Owner · lands | Note |
|---|---|---|---|---|
| `edition` | stays a column: a tier code naming a `tier` row (R5, Q7, Q28; revised 2026-11-01) | — | core · P1·03 (spec 03 Q17) | read through `TenantTierSource`; a new tenant's default is `tenancy.default-tier`; (review 2026-11-01) no enum, `CHECK` or default in slice 03, this slice adds the check and the default (spec 03 C32) |
| `settings` | removed (C7); each key in B.2 | — | — | migrated at cutover (B.5) |
| `limits` | `quota.<key>` values at scope `tenant` and the toggles in B.3 | T N | core · P2 (Q8) | one value per override key |
| `email_smtp_credential_id` | `notify.email.smtp-credential` (the credential id) | N | kn-notify · P5 | the credential itself stays in the vault |
| `email_from_address`, `email_from_name` | `notify.email.from-address`, `notify.email.from-name` | P N | kn-notify · P5 | |
| `auto_invite_on_create` | `users.invite-on-create` | P T N | core · P2 | default `true` as today |
| `ip_allowlist_enabled`, `ip_allowlist_cidrs` | `edge.ip-allowlist.enabled`, `edge.ip-allowlist.cidrs` | N | kn-edge · P2 | `cidrs` is a JSON array of `cidr` strings. (review 2026-11-01) Settings, as recommended here: spec 03 drops `ipAllowlistEnabled` and `ipAllowlistCidrs` from the `tenants` kernel fields (spec 03 C31) |
| `cell_id` | not carried (revised 2026-11-01): nothing reads it, so it gets no column (spec 02 C9); spec 03's `tenants` kernel fields leave it out | — | — | the converter drops it |
| `slug`, `name`, `status`, `parent_tenant_id` | not settings; tenant attributes (slice 06) | — | — | |

### B.2 Keys of today's `tenant.settings` JSON

Every key that today's code reads or writes. Anything else found at cutover is reported (Q4).

| Path | Today's reader / writer | Becomes | Scopes | Owner · lands |
|---|---|---|---|---|
| `map.token` | written by `/map-settings` (`UI/hooks/useTenantSettings.ts:61-73`); read by nothing (C18) | `ui.map.access-token` (`client`, Q9) | P N | core · P2 |
| `map.style` | same | `ui.map.style` (`client`, default `mapbox/dark-v11`, R12) | P N | core · P2 |
| `portalAuth.redirectUris` | `W/controller/PortalAuthSettingsController.java:48-49`, `:104-107` (gate `MANAGE_USERS`; at most 10) | `identity.portal.redirect-uris` (array, `maxItems` 10, items `format: uri`; `writePermission: MANAGE_USERS`, as today) | N | kn-identity · P5 |
| `portalAuth.inviteRedirectUri` | same controller | `identity.portal.invite-redirect-uri` (must be one of the redirect URIs: a validator hook, not a schema rule) | N | kn-identity · P5 |
| `portalAuth.selfSignupEnabled` | `PortalAuthSettingsController.java:126-129` (null → false); `A/service/PortalLoginService.java:152` | `identity.portal.self-signup-enabled` (default `false`) | N | kn-identity · P5 |
| `email.smtp.host`, `.port`, `.username`, `.startTls` | `W/service/email/TenantEmailSettings.java:85-103` (port 587, startTls true); fallback after the vault credential (`W/repository/EmailRepository.java:209-245`) | credential `smtp` (type from the `credential-types` catalog) | — | kn-notify · P5 |
| `email.smtp.password` | same | the secret field of credential `smtp`; never served (C8) | — | kn-notify · P5 |
| `email.fromAddress`, `email.fromName` | same | `notify.email.from-address`, `notify.email.from-name`, only where the B.1 columns are empty | P N | kn-notify · P5 |
| `push.fcm.*`, `push.apns.*` (incl. `privateKey`, `authKey`) | `W/service/push/TenantPushSettings.java` | credentials `fcm`, `apns` | — | kn-notify · P5 |
| `alerts.webhookUrl` | `W/service/availability/WebhookAlertSender.java:106-121` (else the platform fallback) | the tenant's credential `webhook-url`; the platform fallback is the platform's credential of the same type (A.6 `kelta.alerts.webhook-url`) | — | kn-alerting · P6 |

### B.3 Feature toggles and quotas (`W/service/TenantTierQuotas.java:35-158`)

Today each key is a tier default (`defaultsFor`) that a tenant's `limits` entry overrides
(`mergeOverrides`). Each becomes one setting with scopes `tier` and `tenant`: the tier values are
seeded from the `tiers` catalog (Phase 2), and a tenant override becomes the tenant value.

| Key today | Becomes | FREE | PROFESSIONAL | ENTERPRISE | UNLIMITED | Owner · lands |
|---|---|---|---|---|---|---|
| `aiEnabled` | `ai.enabled` | false | true | true | true | kn-ai · P5 |
| `telehealthEnabled` | `telehealth.video.enabled` | false | true | true | true | kn-telehealth · P6 |
| `apiCallsPerDay` | `quota.api-calls-per-day` | — | — | — | — | core · P2 (Q8). No tier values: unlimited by default (spec p2/18) |
| `storageGb` | `quota.storage-gb` | 1 | 10 | 100 | 2147483647 | core · P2 |
| `maxUsers` | `quota.max-users` | 5 | 100 | 1000 | 2147483647 | core · P2 |
| `maxCollections` | `quota.max-collections` | 10 | 200 | 2000 | 2147483647 | core · P2 |
| `maxFieldsPerCollection` | `quota.max-fields-per-collection` | 50 | 500 | 1000 | 2147483647 | core · P2 |
| `maxWorkflows` | `quota.max-workflows` | 5 | 50 | 500 | 2147483647 | core · P2 |
| `maxReports` | `quota.max-reports` | 10 | 200 | 2000 | 2147483647 | core · P2 |
| `aiTokensPerMonth` | `quota.ai-tokens-per-month` | 100000 | 1000000 | 10000000 | 9223372036854775807 | kn-ai · P5 |
| `campaignEmailsPerDay` | `quota.campaign-emails-per-day` | 500 | 50000 | 500000 | 2147483647 | kn-campaigns · P6 |
| `maxPortalUsers` | `quota.max-portal-users` | 25 | 1000 | 10000 | 2147483647 | core · P2 |
| `videoMinutesPerMonth` | `quota.video-minutes-per-month` | 0 | 3000 | 30000 | 2147483647 | kn-telehealth · P6 |
| `archiveAfterDays` | `telehealth.archive-after-days` | 30 | 30 | 30 | 30 | kn-telehealth · P6 |
| `retentionYears` | `telehealth.retention-years` | 7 | 7 | 7 | 7 | kn-telehealth · P6 |
| `purgeLiveAfterDays` | `telehealth.purge-live-after-days` | 90 | 90 | 90 | 90 | kn-telehealth · P6 |

The `quota.` namespace belongs to the quotas catalog (Q8): a module that counts a quota declares
its key there. Today a `null` override is ignored (C13); the migrator skips it.

### B.4 Other settings stores (owned by other inventory rows, Q17)

| Store | Today | Proposed home | Lands |
|---|---|---|---|
| `ai_config` (kelta-ai `V1__create_ai_tables.sql:68`) | per-tenant key/value rows, merged with tenant `0` as the global row (`AI/controller/AiConfigController.java:27-38`) | `ai.model.*` settings (Appendix A.1) at scopes P T N; tenant `0` rows become platform values | kn-ai · P5 |
| `observability_settings` (`MIG/V1__baseline.sql:1579`) | per-tenant key/value | `observability.*` settings | kn-observability · P5 |
| `password_policy` (`MIG/V1__baseline.sql:1827`) | one row per tenant | `identity.password.*` settings at scopes P T N | kn-identity · P5 |
| `tenant_module.settings` (`MIG/V1__baseline.sql:2625`, `MIG/V221__external_module_install.sql:20`) | per-install JSON | the module's own setting definitions (protocol v2), values at scope N | Phase 4 |
| `user_ui_preference` (`MIG/V163__create_user_ui_preference.sql:5`) | per-user UI state | stays its own collection: UI state, not configuration | — |

### B.5 Cutover migration (Phase 7, `kn-migrate-from-kelta`)

(revised 2026-11-01) The settings part of the converter runs once per tenant, inside that
tenant's export → convert → import into Kelta Next's own database (spec 02 C8). It writes only
`setting_value` rows and credentials (Storage → Mapping from today's tables):

1. Read the tenant row (`settings`, `limits`, B.1 columns) from the tenant's export.
2. For each B.2 path present: write the setting value at scope `tenant` through core's write
   checks, or create the credential through the vault. A value that fails its definition's
   schema is reported and not written.
3. For each `limits` key: write the `quota.` or toggle value at scope `tenant`. Skip `null`.
4. List every `settings` key outside B.2 and every `limits` key outside B.3 in the dry-run
   report (Q4).
5. (revised 2026-11-01) Not part of the per-tenant run: platform values are set once for the
   Kelta Next deployment, before the first tenant moves, by an operator step with the same
   dry-run report. It reads today's deployment configuration and writes a platform value for
   each Appendix A setting whose variable is set to something other than its default.
6. The run is idempotent: a value that already holds the same JSON is skipped; a different one
   is reported as a conflict and not overwritten.

The dry run writes nothing and produces the report; the real run writes and produces the same
report. Tests: `migration/settings-json.spec.ts` (§6, C7, C8).
