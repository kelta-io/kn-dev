# Core database contract

The rules every kn database object follows, owned by kn-core. Module repos follow them too:
their migrations run as `kn_platform`, inherit the default privileges below and pass
`kn_db::testing::check_catalog`. Source: [spec p1/02](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/02-kn-db.md)
(schema conventions, database and role contract, policy contract, migrate contract).

Kelta Next has its own database. It never reads, writes or adopts today's Kelta database
(spec 02, C8); tenants arrive one at a time through `kn-migrate-from-kelta`.

## Roles and database

Provisioned outside migrations, by the compose init script or CNPG, never by a migration
(C18). PostgreSQL 15 or later.

| Object | Shape | Why |
|---|---|---|
| `kn_platform` | `NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB` | Owns the database, `public` and every kn object. `PlatformTx` and `migrate` switch to it. |
| app role (any name; the one `DATABASE_URL` names) | `LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB`, member of `kn_platform` | Every service session. RLS applies to it; `NOINHERIT` keeps `kn_platform`'s ownership out of reach until a `PlatformTx` runs `SET LOCAL ROLE`. |
| database | new, `OWNER kn_platform` | `public` then belongs to `kn_platform` (`pg_database_owner`). |
| `kn_org_root` | `NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB`, the app role its member; never a member of the app role or `kn_platform` | A root binding (kn-dev spec p9/03 R3) takes it with `SET LOCAL ROLE` in its `BEGIN`: the reach policies are `TO` the app role, so the root falls under `tenant_isolation` and its own write checks only. Its privileges mirror the app role's, both ways (R6). |

```sql
CREATE ROLE kn_platform NOLOGIN NOSUPERUSER BYPASSRLS NOCREATEROLE NOCREATEDB;
CREATE ROLE kn_app LOGIN NOINHERIT NOSUPERUSER NOBYPASSRLS NOCREATEROLE NOCREATEDB
       PASSWORD '<secret>';
GRANT kn_platform TO kn_app;
CREATE ROLE kn_org_root NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB;
GRANT kn_org_root TO kn_app;
CREATE DATABASE kelta_next OWNER kn_platform;
```

`kn-core migrate` checks this shape before it touches the schema and refuses, one line per
problem, an app role that is a superuser, has `BYPASSRLS`, inherits `kn_platform` or is not its
member, and a database or `public` not owned by `kn_platform`. It refuses as well a missing
`kn_org_root`, one that can log in, is a superuser, bypasses RLS, is a member of another role or
holds grants unequal to the app role's, and any policy on a data table `TO` another role (kn-dev
spec p9/03 R5, R6, R12a); `serve`'s schema check reads the same contract.

### CNPG

In Kubernetes the database is a new CNPG database in the `kelta-next/` app, never today's
`kelta` database. The roles are managed roles on the cluster, and the database is a `Database`
resource:

```yaml
# Cluster (excerpt)
spec:
  managed:
    roles:
      - name: kn_platform
        ensure: present
        login: false
        superuser: false
        bypassrls: true
        createdb: false
        createrole: false
      - name: kn_app
        ensure: present
        login: true
        inherit: false
        superuser: false
        bypassrls: false
        createdb: false
        createrole: false
        inRoles: [kn_platform]
        passwordSecret:
          name: kelta-next-db-app   # kubernetes.io/basic-auth: username kn_app, password
---
apiVersion: postgresql.cnpg.io/v1
kind: Database
metadata:
  name: kelta-next
spec:
  cluster:
    name: postgres
  name: kelta_next
  owner: kn_platform
```

`kn-core migrate` runs as an Argo CD PreSync hook Job (`backoffLimit: 0`) with only the
`DATABASE_*` and `NATS_*` values (the NATS ones for `provision-streams`, spec p1/05); serving
pods start after it succeeds. Through PgBouncer, use transaction
mode with `max_prepared_statements` set (kn-db's tests run that way).

## Schema conventions

1. **Ids.** Every primary key and reference is `uuid`; new ids are UUIDv7 from the application
   (`Uuid::now_v7()`, `TenantId::generate()`). Id columns have no default.
2. **Tenant tables** have `tenant_id uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT`. A
   tenant table that other tables reference also has `UNIQUE (tenant_id, id)`.
3. **Children carry the tenant**: their own `tenant_id`, and
   `FOREIGN KEY (tenant_id, parent_id) REFERENCES parent (tenant_id, id)`.
4. **One policy form.** Every table has RLS enabled and forced. A tenant table has exactly one
   policy, `tenant_isolation` (below); a platform table has none, so only `kn_platform` reads it.
   `tenant` itself is self-scoped (`id` instead of `tenant_id`).
5. **No shared rows.** Content every tenant gets is installed into each tenant; platform-wide
   data is a platform table.
6. **Types.** `text` (with a `CHECK` where a length matters), `timestamptz`, `jsonb`, `numeric`
   for money, no `ENUM` types. Every table has `created_at timestamptz NOT NULL DEFAULT now()`; a
   table whose rows change has `updated_at timestamptz NOT NULL`, set by the application.
7. **Names.** snake_case, singular, no `kelta_` / `kn_` prefix except on once-per-database
   objects (`kn_platform`, `kn_pinned_tenant()`, `_kn_migrations_<repo>`).
8. **Extensions** are created by the first migration that needs one.

`kn_db::testing::check_catalog` checks 1–4, 6 and 7 on a migrated test database
(`catalog_follows_conventions`). A deliberate exception is data in the repo that owns the
table: an `Exception` naming the table, the convention it waives and why, passed to
`check_catalog`; one that waives nothing fails the check. The history tables' exceptions come
from `kn_db::testing::history_exceptions`.

## Policy contract

```sql
ALTER TABLE <t> ENABLE ROW LEVEL SECURITY;
ALTER TABLE ONLY <t> FORCE ROW LEVEL SECURITY;
CREATE POLICY tenant_isolation ON <t> FOR ALL
  USING      (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                           NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)))
  WITH CHECK (tenant_id = (SELECT COALESCE(kn_pinned_tenant(),
                                           NULLIF(current_setting('app.current_tenant_id', true), '')::uuid)));
```

`tenant` uses the same form on `id`. The whole `COALESCE` is one scalar subquery, so Postgres plans
it once per statement (an init plan) and compares the column with a constant, also beside a second
policy (kn-dev spec p9/01 C6; the older `COALESCE((SELECT kn_pinned_tenant()), current_setting(…))`
turned into a per-row call there). The text is `kn_db::policy::policy_expression`, the one place it
is written; `check_catalog` compares every table against it. Migration `0129` rewrote core's
tables, kn-identity's `0018`, kn-notify's `0010` and kn-files' `0002` theirs, and the post-migrate
step `rewrite-tenant-isolation` every tenant data schema's, one tenant per `PlatformTx`;
`kn/tests/tenant_isolation.rs` checks every `tenant_isolation` policy of a migrated stack. Platform tables: `ENABLE` + `FORCE`, no policy. There is no
`admin_bypass` policy. An empty or unset binding matches no row; a non-UUID binding makes the
statement fail.

Grants: `0001` runs `ALTER DEFAULT PRIVILEGES FOR ROLE kn_platform GRANT SELECT, INSERT, UPDATE,
DELETE ON TABLES` (and `USAGE, SELECT ON SEQUENCES`) to the migrate session's login role, so
every table created later is usable by the app role without a per-table grant. A platform table
the app role must never touch revokes it (`tenant_db_role`). The app role
cannot alter a table, drop a policy or turn RLS off (`app_role_has_dml_only`).

## Tables

| Table | Kind | Since | Notes |
|---|---|---|---|
| `tenant` | self-scoped | `0001`, `0003` | `id`, `slug` (1–63 chars, unique), `data_schema` (the tenant's schema for user collections, unique), `created_at`, `updated_at`. `0003` adds the kept kernel fields of `tenants`: `name`, `edition` (no value list: slice p1/04 checks it against the tiers), `status` (`PROVISIONING`, `ACTIVE`, `SUSPENDED`, `DECOMMISSIONED`; `CHECK`), `parent_tenant_id` (→ `tenant`, `SET NULL`), `created_by`, `updated_by`. `0005` (spec p1/06): `CHECK` `tenant_slug_format` (the kernel slug rule, `^[a-z][a-z0-9-]{1,61}[a-z0-9]$`), `status_changed_at` (moved by the `tenant_status_changed_at` trigger on every status change, spec p1/09b X17), and the `tenant_data_schema` `BEFORE INSERT` trigger that fills a missing `data_schema` with `t_` and the slug, hyphens as underscores, through `kn_tenant_schema_name(slug)` (C7). `0210` changed it from `t_` and the id's 32 hex digits, renamed every existing schema, and shortens a name over 63 characters to 54 plus `_` and 8 hex digits of the slug's md5. |
| `tenant_db_role` | platform | `0001` | Per-tenant database logins (pinned roles): `id`, `role_name` (unique) → `pinned_tenant_id` (`ON DELETE RESTRICT`), `created_at`. No privilege for the app role; readable only by `kn_platform` and `kn_pinned_tenant()`. |
| `outbox` | tenant | `0002` | Tenant events waiting for the relay (spec p1/05): `partition`, `seq` (identity), `id` (the message id, `Nats-Msg-Id`), `tenant_id` (`ON DELETE RESTRICT`), `kind` (the subject), `headers`, `payload`, `created_at`, `org_node_id` (the event's node, kn-dev spec p9/06 R37, migration `0139`: no reference, an event may outlive its node; the relay publishes it as `X-Org-Node-Id`). Key `(partition, seq)`, no other index; per-table autovacuum. Rows are inserted and deleted, never updated. |
| `outbox_dead` | tenant | `0002` | Tenant events the relay could not publish (larger than the server takes): the `outbox` columns plus `dead_at`, `reason`; key `seq`. `kn-core outbox dead` (or `kn outbox dead`) lists, replays and discards them. |
| `platform_outbox` | platform | `0002` | Platform events (no tenant, C27): the `outbox` columns without `tenant_id`. Only a `PlatformTx` reads or writes it. |
| `platform_outbox_dead` | platform | `0002` | The `outbox_dead` columns without `tenant_id`. |
| `outbox_partition` | platform | `0002` | One row per partition (`0` to `P - 1`, 16 rows), shared by both queues; the relay claims one with `FOR UPDATE SKIP LOCKED`. Its row count is the partition count every process reads at startup (Q3). |
| `profile` | tenant | `0003`, `0010` | `profiles` (kernel collection; spec p1/03). Today's `profile`. `0010` (spec p2/04): unique `(tenant_id, name)` (R1), `is_system` `NOT NULL DEFAULT false` (C15). |
| `platform_user` | tenant | `0003`, `0005`, `0101`, `0105`, `0443` | `users` (kind `data`). Today's `platform_user`, without `settings` (spec p1/04 C7); `profile_id` and `manager_id` → `(tenant_id, …)`, `SET NULL`; from `0010` `profile_id` is `RESTRICT` (spec p2/04 R7: a profile its users hold is not deleted). `0005` (spec p1/06): unique `(tenant_id, email)` with `CHECK (email = lower(email))` (R12, R13), unique index on `(tenant_id, lower(username))` where set (C14), index `(tenant_id, status)`, and `status_changed_at` with the `platform_user_status_changed_at` trigger (X17). `0101` (kn-dev spec p5/03 C9): `email_verified_at` (`users.emailVerifiedAt`, system-maintained) and the trigger `platform_user_email_verification_cleared` (`BEFORE UPDATE OF email`, function `kn_email_verification_cleared()`), which sets it to `NULL` when `email` changes. `0105` (kn-dev spec p5/11): `signup_pending_until` (`users.signupPendingUntil`, system-maintained: a self-signup's link end; `quota.max-portal-users` counts only a null or future value), the trigger `platform_user_signup_pending_cleared` (`BEFORE UPDATE OF status`, function `kn_signup_pending_cleared()`), which sets it to `NULL` when `status` becomes `ACTIVE`, and the partial index `ix_platform_user_signup_pending` `(tenant_id, signup_pending_until)` where set; `platform_user_service_email` now lets an `ANONYMIZED` non-`SERVICE` user have no email (the cleanup clears it). `0443` names the email's unique constraint `platform_user_tenant_id_email_key`. |
| `profile_system_permission` | tenant, child of `profile` | `0005`, `0010` | `profile-system-permissions`: `profile_id`, `permission_name`, audit columns; unique `(tenant_id, profile_id, permission_name)`; `(tenant_id, profile_id)` → `profile` `CASCADE`. A row is a held permission: `0010` (spec p2/04 C2) deleted the `granted = false` rows and dropped `granted`. |
| `permission` | tenant | `0010` | `permissions`, the catalog (spec p2/04 C1): `name` (unique per tenant), `display_name`, `description`, `category`, `sort_order`, `platform_only` (`NOT NULL DEFAULT false`), `data_actions` (`jsonb` array, `NOT NULL DEFAULT '[]'`), `setup_grade` (`0046`, `NOT NULL DEFAULT false`; spec p2/41: stated by every catalog row). Core package content (`records/permissions.json`). |
| `profile_object_permission` | tenant, child of `profile` and `collection` | `0010` | `profile-object-permissions` (spec p2/04 R4): `profile_id`, `collection_id`, `can_create`, `can_read`, `can_edit`, `can_delete` (`NOT NULL DEFAULT false`); `owner_custodian` (`0432`, nullable boolean, true exempts authorized CRUD from `ALL` owner scope for this grant); unique `(tenant_id, profile_id, collection_id)`; both keys `CASCADE` (the delete steps remove the grants first, through the pipeline). |
| `profile_field_permission` | tenant, child of `profile` and `field` | `0010` | `profile-field-permissions` (spec p2/04 R5): `profile_id`, `field_id`, `visibility` (`VISIBLE`, `READ_ONLY`, `HIDDEN`; `CHECK`); unique `(tenant_id, profile_id, field_id)`; both keys `CASCADE`. |
| `collection` | tenant | `0003`, `0006`, `0009`, `0122` | `collections`: each tenant's own definition rows (spec p1/03 C26), unique `(tenant_id, name)`. Today's `collection`; system rows are written by the package install, never copied. `0006` (spec p1/07): `definition_xact` (`xid8`), the last transaction that counted in `current_version`, so a definition change adds 1 once per transaction; not a field of `collections`. `0009` (spec p2/05): `unique_constraints` (`jsonb NOT NULL DEFAULT '[]'`), the attribute `uniqueConstraints`; each item is a `uc_<t>_<h>` index of the user table. `0122` (kn-dev spec p8/14 R10): `icon` (`text`, nullable), the attribute `icon`, a name of the icon set. `0416` (kn-dev spec p10/15 R28): `deprecated` (`boolean`, nullable), the attribute `deprecated`; the field table has the same column. |
| `field` | tenant, child of `collection` | `0003`, `0006`, `0013`, `0114`, `0126` | `fields`, unique `(tenant_id, collection_id, name)`; `(tenant_id, collection_id)` → `collection` `CASCADE`. Today's `field`, plus `immutable` and `column_name` (spec p1/07 Q6). `0006`: unique `(tenant_id, collection_id, column_name)` (C7). `0013` (spec p2/03): `inverse_name` (nullable text, the to-many relationship a reference field gives its target; unique per target is checked by the field validator, not a constraint, since it spans collections). `0114` (kn-dev spec p2/42): `hierarchical` (boolean, default false; a self lookup that is a tree). `0126` (kn-dev spec p8/14 R17): `display` (`jsonb`, null: `field-display.v1`). |
| `field_type` | tenant | `0003`, `0009`, `0113` | `field-types`, the catalog (`docs/field-types.md`), unique `(tenant_id, key)`. Today an enum. `0009` adds `companions`, `"unique"` and `schema` (spec p2/05); `0113` adds `codec` (`rich-text` or null, kn-dev spec ops/ui-portability §9 D1); a tenant's own rows start `CUSTOM_`. |
| `record_version` | tenant | `0003` | Metadata history: `collection_id`, `record_id` (no foreign key: history outlives the record), `version_number` (unique per record), `change_type`, `changed_fields`, `snapshot`, `change_source`, `changed_by`, `created_at`. Today's `record_version`. Append-only (`0035`: the trigger `record_version_append_only` refuses an `UPDATE`); `record_version_by_time` (`tenant_id`, `created_at DESC`, `id DESC`) serves the setup audit's keyset (spec p2/19). |
| `data_record_version` | tenant | `0033` | User collections' history (spec p2/30): `collection_id`, `record_id` (no foreign key), `version_number`, `change_type`, `changed_fields` and `snapshot` keyed by field id (the system relationship `orgNode`, which has no field row, by its name: kn-dev spec p9/12 D19), `change_source`, `changed_by`, `created_at`. Random ids. Its statements name no other table, so it can move with the tenant's data (p8/01). |
| `document_asset` | tenant | `0110` | `document-assets` config items (kn-dev spec p6/12 C9): `key` (unique per tenant), `label`, `media_type` (`image/png` or `image/jpeg`), `content` (standard base64). |
| `document_template` | tenant | `0110` | `document-templates` config items (kn-dev spec p6/12 C5): `key` (unique per tenant), `collection` (indexed), `active`, `permission`, the JSONB layout (`page`, `style`, `header`, `footer`, `first_page`, `body`), `file_name`, `locale`, `time_zone`, `theme`. |
| `document` | tenant | `0111`, `0442` | Generated documents (kn-dev spec p6/12 C22): one issued PDF of one record: `name`, `template`, `template_version`, `collection`, `record`, `locale`, `time_zone`, `page_count`, `byte_size`, `sha256`, `viewer_pages`, `warnings` (codes and counts only), `generated_by`, `actor_via`, `generated_via` (`api` or `flow`, `flow_run` set exactly for `flow`), `idempotency_key` (never served; partial unique per generator), `stored_bytes` (what `document_usage` counts). Indexes `document_record_list` (newest first per record), `document_created` (retention). Never updated. `0442` (kn-dev spec p6/17) adds `kind` (`generated` or `form`), `keep_until`, and the `generated_via` value `form`; a form's `sha256` is null (the digest is in its sealed evidence). |
| `document_content` | tenant, child of `document` | `0111`, `0442` | A document's PDF (`pdf`), one per document, `CASCADE`. A form's is `sealed` in place of `pdf`: exactly one is set. |
| `form_template` | tenant | `0442` | `form-templates` config items (kn-dev spec p6/17 R1): `key` (unique per tenant), `collection`, `active`, `source` (the official PDF, base64), `signer`, `permission`, `read_permission`, the availability window, `keep_days`, the JSONB `fields`, `rules`, `signature` and `writes`, `run_as`. |
| `form_template_drawing` | tenant, child of `form_template` | `0456` | What the save of a designed form keeps (kn-dev spec p6/18 R17): `source` (the laid-out PDF), `places` (each box by its node's pointer), `pages` (each page's size), `request_sha256` (what the renderer was asked). `CASCADE` with its template. |
| `form_template_revision` | tenant | `0442` | One template version a form was started with (R7): `definition`, `source`, the drawn `blank` PDF, `pages`; unique per template id and version. The trigger `kn_form_revision_unused` deletes it with its last form. |
| `form_document` | tenant, `org_node_id` | `0442` | One form of one record and one signer (R8): `status`, `revision` (the `ETag`), `answers` (sealed), `signed_at`, `document_id` (`CASCADE`: a signed form goes with its document). Partial unique `form_document_open` (R10). |
| `form_review` | tenant, child of `form_document` | `0442` | The live review (R16): `content` and `pdf` sealed, the challenge as a hash, `expires_at`. |
| `form_evidence` | tenant, child of `form_document` | `0442` | What is kept of a signature (R24): the review's id, the challenge's hash, `content_digest`, `method`, `evidence` (sealed). |
| `operation_plan` | tenant | `0119` | Operation plans (kn-dev spec p8/06 R9–R12): one plan-tier operation an agent drafted for its person. `operation`, `method`, `path_template`, `parameters` (object), `body` (the request's, null for none), `basis_kind`/`basis_digest` (both or neither), `note`, `request_digest` (R9's), `state` (`pending`, `reserved`, `applied`, `failed`, `unknown`, `withdrawn`, `expired`; forward only), `requested_by`, `via`, `created_at`, `expires_at`, `reserved_at`, `decided_at`, `outcome_status`, `outcome_error_codes`. Not a system collection: only `kn_core::operation_plans::store` names it. Indexes `operation_plan_requester`, `operation_plan_open` (the sweep). |
| `document_page` | tenant, child of `document` | `0111` | A document's viewer images: `number`, `width`, `height`, `png`; unique per document and number, `CASCADE`. |
| `document_field` | tenant, child of `document` | `0111` | The fields a document used (C15, C24): `collection`, `field`, `field_id` (null for a system field). |
| `document_record` | tenant, child of `document` | `0111` | The records a document used (C24): `collection`, `record`; `document_record_by_record` finds a record's documents (C28). |
| `document_view` | tenant, child of `document` | `0111` | The `document.viewed` window per reader (C27): `reader`, `viewed_at`. |
| `document_attempt` | tenant | `0111` | Generation rates (Generate step 8): `user_id`, `via`, `created_at`; rows older than an hour are pruned by the next attempt. |
| `document_usage` | tenant | `0111` | The tenant's stored document bytes (C23): `bytes`, one row per tenant. |
| `activity_source` | tenant | `0033` | `activity-sources`, what a record's timeline reads. Package-written. |
| `package_resource` | tenant | `0003` | Provenance of package records: `package_key` (`core` or a module id), `resource_type` (collection name), `natural_key`, `resource_id`, `ownership` (`CREATED`/`ADOPTED`), `content_hash`, `package_version`. Today's `module_provisioned_resource`. |
| `package_install` | tenant | `0003` | Per tenant and package: `package_key`, `version`, `package_hash`, `installed_at`; unique `(tenant_id, package_key)`. `migrate` skips a tenant whose hash is current. |
| `package_state` | platform | `0003` | Per package: the hash the last fully successful `migrate` installed everywhere. `serve`'s `package check` waits for it. |
| `package_platform_resource` | platform | `0003` | Provenance of platform content: `package_key`, `resource_type` (platform resource), `natural_key`, `resource_id`, `content_hash`, `package_version`, `state` (`CURRENT`/`ORPHANED`; `0014` adds `SEEDED`: seed content, written once and never again, spec p2/06). |
| `tier` | platform | `0004` | The tier list (spec p1/04 Q28): `code` (unique, `^[A-Z][A-Z0-9_]{0,63}$`), `label`. Platform content of core's package (`platform/tiers.json`): `FREE`, `PROFESSIONAL`, `ENTERPRISE`, `UNLIMITED`. A tenant's `edition` names one; `tenancy.default-tier` names the fallback. From `0014` (spec p2/06) the file is seed content (`SEEDED`): platform admins create, rename and delete tiers through `/{slug}/api/admin/tiers`, and `migrate` never writes them again. |
| `setting_definition` | platform | `0004` | Setting definitions (spec p1/04 → Definition contract): `key` (unique, ≤ 128), `label`, `description`, `category`, `schema` and `default_value` (`jsonb`, `NULL` for a definition without a default since `0009`, spec p2/05), `allowed_scopes` (non-empty `jsonb` array), `exposure` (`client`/`admin`/`platform`), `write_permission`, `user_editable`, `protected`, `secret` and `restart_required` (`CHECK (NOT …)`: secrets are credentials, every setting is live), `owner` (`core` or `module:<id>`). `0014` (spec p2/06): `quota` (`jsonb` object or `NULL`), the counter of a quota setting. Platform content of each package (`platform/setting-definitions.json`); no API writes it. |
| `setting_platform_value` | platform | `0004` | Platform and tier values: `scope` (`platform`/`tier`), `tier_id` (→ `tier`; set exactly when `scope = 'tier'`), `key`, `value` (`jsonb`), audit columns; unique `(scope, tier_id, key)` with `NULLS NOT DISTINCT`. Written only by the settings write path in one `PlatformTx` with its platform `ConfigChanged` (Q24, Q25). No `key` foreign key: a value whose definition is gone is ignored by the resolver. |
| `setting_value` | tenant | `0004`, `0034`, `0134` | Tenant, org-node, profile and user values (`setting-values`, kind `config`): `scope` (`tenant`, `org-node`, `profile`, `user`), `org_node_id`, `profile_id` and `user_id` (each set exactly for its scope; composite foreign keys, `profile_id` and `user_id` cascading, `org_node_id` restricting: a node with values is not deleted, kn-dev spec p9/08 R4; `org_node_id` is never the root, `CHECK`), `key`, `value` (`jsonb`), audit columns; unique `(tenant_id, scope, profile_id, org_node_id, user_id, key)` with nulls not distinct. An org-node value is the node's data (`nodeField`): written through the pipeline, never in a config tree, export or plan (kn-dev spec p9/08 C14). Tenant and profile values are written only through the write pipeline (a version and a `ConfigChanged` per write). A user value is a personal row (spec p2/22 P1–P8, p2/23): written only through `/api/me/setting-values`, with no version and no event; the layers and every admin read leave it out. |
| `platform_admin` | platform | `0005` | The platform-admin grant (spec p1/06 C10; platform resource `platform-admins`): `grantee_tenant_id`, `grantee_user_id` → `platform_user (tenant_id, id)` `RESTRICT`, `created_at`, `created_by`, `updated_at`, `revoked_at`, `revoked_by` (`CHECK`: no `revoked_by` without `revoked_at`). A revoke keeps the row (C26); the partial unique index `platform_admin_in_effect` keeps one grant in effect per user. Its columns are not named `tenant_id` (a platform table has none). |
| `edge_route` | platform | `0007`, `0096` | The edge's route table (spec p1/10 → Route registry contract; platform resource `edge-routes`): `route_id` (unique, `^[a-z0-9][a-z0-9.-]{0,127}$`), `owner` (the declaring package: `core`, `kn-edge`, `kn-identity`; or, migration `0096`, kn-dev spec p5/17 C20, `module:<module id>` for a platform module's derived routes; indexed), `route` (`jsonb`: the whole kn-protocol `edge-route.v1` entry, its `id` and `owner` included; `CHECK`s that they equal the columns), `created_at`, `updated_at`. Written only by `migrate`: the `edge-routes` step and a module seeder's `register` (kn-dev spec p5/17 C20); read by `GET /internal/edge-routes`. |
| `edge_route_version` | platform | `0007` | At most one row (unique index on `(true)`): `version` (`> 0`), the route table's version, bumped in the transaction of every change to `edge_route`. No row: version 0, never written. |
| `edge_route_policy` | platform | `0007` | At most one row (unique index on `(true)`): `version` (`> 0`) and `policies` (the platform Cedar text of the route check, 1 to 1 MiB; spec p1/10 → Route check; platform resource `edge-route-policies`). Written only by `migrate`'s `edge-route-policies` step; read by `GET /internal/edge-route-policies`. |
| `message_template` | tenant | `0018`, `0456` | Notification module config: key/locale (case-insensitive locale uniqueness, authored spelling preserved), name/description, subject/html/text template sources or, in place of html and text, `body` (jsonb, `message-body.v1`; `CHECK`s: exactly one of `body` and `html`, no `text` beside a `body`; kn-dev spec p8/45 R27), variables object schema and audit columns. Normal Core metadata history/provenance. Core's collection (kn-dev spec p4/07 C28, `moduleWrite: user`); its packaged templates are kn-notify's registered package's. RLS forced. |
| `metric` | tenant | `0118` | `metrics` (kn-dev spec p8/09 R1; kind `config`): `name` (unique per tenant, `^[a-z][a-z0-9_-]*$`), `display_name`, `description`, `synonyms` jsonb, `collection` (a user collection's name, indexed with `name`), `measure`, `filter`, `dimensions`, `format` (jsonb, `metric-definition.v1`), `time_field`, `good_direction` (`up`, `down`, `none`), `default_range`, `active`, audit columns. No CHECK on the JSON members: the hook `metric-rules` checks them. RLS forced. |
| `auth_method` | tenant | `0091` | `auth-methods` (kn-dev spec p5/02): how a tenant's users sign in. `name` (natural key, `^[a-z][a-z0-9-]*$`, ≤ 63), `kind`, `label` (1–100), `position` (0–999, default 100), `enabled` (default true), `user_types` jsonb (default `["INTERNAL"]`), `provider` (≤ 100), `mfa` jsonb (default `{"required":"never"}`) and audit columns. Unique `(tenant_id, name)`, index `(tenant_id, kind)`. RLS forced. The deferred constraint trigger `auth_method_lockout` (`auth_method_lockout_check()`, `23514`) refuses a commit that leaves an existing tenant with no enabled row whose `user_types` holds `INTERNAL` (migration `0097` adds `profiles` jsonb and widens the rule to `kn_auth_methods_usable(tenant)`: a ready provider with an active credential that has a secret, a `profiles` list naming a profile with `MANAGE_USERS` that an `ACTIVE` `INTERNAL` user holds; constraint triggers on `oidc_provider`, `credential`, `credential_secret`, `profile`, `profile_system_permission`, `permission` and `platform_user` judge only a tenant that has an `auth_method` row, and return at once when no row names a provider (the provider and credential tables) or `profiles` (the profile, grant, permission and user tables), so such a write reads no other table): the backstop of the Rust guard every writing path runs (`core_metadata::auth_methods::lockout`). |
| `oidc_provider` | tenant | `0097` | `oidc-providers` (kn-dev spec p5/06): a tenant's external OpenID Providers. `name` (natural key, `^[a-z][a-z0-9-]*$`, ≤ 63), `display_name` (1–100), `issuer` (1–500), `client_id` (1–255), `credential` (≤ 100, the `oidc-client` credential's name), `scopes` jsonb (default `["email","openid","profile"]`), `link_rule`, `email_trust`, the discovered columns (`discovery_status` default `pending`, `discovery_error` ≤ 63, `discovered_at`, `authorization_endpoint`, `token_endpoint`, `jwks_uri` ≤ 500 each, `token_endpoint_auth_method`, `id_token_signing_algs` jsonb, `iss_parameter_supported` default false) and audit columns. Unique `(tenant_id, id)`, `(tenant_id, name)` and `(tenant_id, issuer)`. RLS forced. It never holds a secret. |
| `oidc_provider_state` | tenant, child of `oidc_provider` | `0097` | Per provider: `discovery_requested_at`, the `oidc-provider-discoveries` cooldown. FK `(tenant_id, provider_id)` → `oidc_provider`, `ON DELETE CASCADE`. No system collection. RLS forced. |
| `federated_user_receipt` | tenant | `0098` | Kn-dev spec p5/07: binds a federated identity (`issuer` 1–500, `subject_sha256` the 32-byte SHA-256 of `sub`) to the user a JIT create made (`user_id`, `provider`, `created_at`), written in the create's transaction so a lost link write answers the same user. Primary key `(tenant_id, issuer, subject_sha256)`; FK `(tenant_id, user_id)` → `platform_user`, `ON DELETE CASCADE`; index `(tenant_id, user_id)`. No system collection, never served; a user's anonymization deletes its rows. RLS forced. Migration `0098` also adds `oidc_provider.provisioning` jsonb. |
| `connected_app` | tenant | `0095`, `0102`, `0105` | `connected-apps` (kn-dev spec p5/08): a tenant's OAuth 2.0 clients. `name` (natural key, `^[a-z0-9][a-z0-9._-]{0,99}$`), `display_name` (≤ 200), `description` (≤ 1000), `client_type` (`confidential` or `public`), `grant_types`, `redirect_uris`, `scopes` and `permissions` jsonb (checked by the hook `connected-app-rules`, never a CHECK), `access_token_ttl_seconds` (300–3600, default 900), `active` (default true), `client_id` (`kca_` and 26 Crockford base32, unique across the platform), `principal_id` (the app's `SERVICE` user, text) with its generated uuid `principal_ref` (unique; FK `(tenant_id, principal_ref)` → `platform_user`, `ON DELETE RESTRICT`) and audit columns; `require_consent` (default true, `0102`, kn-dev spec p5/09 C1: the code flow asks each user to approve the app's scopes; turning it off needs a signed-in session). Unique `(tenant_id, name)`. RLS forced. It never holds a secret: kn-identity keeps each secret's verifier. `0105` (kn-dev spec p5/11): `sign_in_links` and `self_signup` (boolean, default false), `signup_profile` (1–100, a profile name; null is `Portal User`) and `initiate_login_uri` (1–2000). |
| `ui_route` | tenant | `0008` | `ui-routes` (specs p1/11, p2/33; kind `config`, `area` widened in `0027`): `name` (unique per tenant), `path`, `area` (`setup`/`app`; `CHECK`), `chrome` (`setup`/`app`/`none`; `CHECK`), `target` (`jsonb` object: kn-protocol `ui-route-target.v1`), `title`, `description`, `icon`, `permissions` (`jsonb` array), `setup_category` (a `ui-setup-categories` name; no foreign key, the package check holds it), `enabled`, `sort_order`, audit columns. Core package content (`records/ui-routes.json`); the shell reads it through the record API. |
| `ui_view` | tenant | `0023` | `ui-views` (spec p2/29; kind `config`): `name` (unique per tenant), `display_name`, `description`, `active`, `published`, `required_permission`, `area` (no `CHECK`: any value but exactly `app` reads as setup, spec p2/41), `definition` (`jsonb`), audit columns. |
| `ui_menu` | tenant | `0024` | `ui-menus` (spec p2/22; kind `config`): `name` (`UNIQUE NULLS NOT DISTINCT (tenant_id, owner_id, name)`), `display_name`, `description`, `icon`, `region` (`app`/`setup`/`user`, null on a personal row), `sort_order`, `items` (`jsonb` tree, `ui-menu-items.v1`), `owner_id` (null on a shared row; a personal row belongs to that `platform_user`, `ON DELETE CASCADE`), audit columns. Partial unique indexes: `ui_menu_one_personal` (one personal row per owner) and `ui_menu_one_region` (one `setup` and one `user` row per tenant). |
| `list_view` | tenant | `0044`, `0126` | `list-views` (spec p2/28; kind `config`): `collection_id` (FK to `collection`, `ON DELETE CASCADE`), `name`, `display_name`, `is_default`, `columns`, `filters`, `sort` (`jsonb`), `page_size`, `group_by`, `mode` (default `table`), `mode_config` (`jsonb`), `owner_id` (FK to `platform_user`, `ON DELETE CASCADE`; null on a shared view), audit columns. `UNIQUE NULLS NOT DISTINCT (tenant_id, collection_id, owner_id, name)`; `list_view_one_default` (one `is_default` per collection and owner). `0126` (kn-dev spec p8/14 R24): `column_display` (`jsonb`, null: `column-display.v1`). The hook `list-view-rules` checks the JSON values. |
| `ui_theme` | tenant | `0038` | `ui-themes` (spec p2/23; kind `config`): `name` (unique per tenant), `display_name`, `description`, `tokens` (`jsonb`, complete light and dark maps, `ui-theme-tokens.v1`), `logo` (`jsonb`, `ui-theme-logo.v1`, nullable), `density` (default `compact`), `default_mode` (default `system`), audit columns. No CHECK on the tokens: the hook `ui-theme-rules` checks shape and contrast. |
| `ui_hierarchy` | tenant | `0115` | `ui-hierarchies` (kn-dev spec p2/42; kind `config`): `name` (unique per tenant), `display_name`, `description`, `levels` (`jsonb`, `ui-hierarchy-levels.v1`), audit columns. No CHECK on the levels: the hook `ui-hierarchy-rules` checks them. |
| `ui_message` | tenant | `0045`, `0134`, `0444` | `ui-messages` (spec p2/41; kind `config`): `key`, `locale`, `message_set` (null: the base catalog; else a set name, `CHECK`, kn-dev spec p9/08 R11; unique ignoring locale case per key and set: index `ui_message_tenant_id_key_locale_message_set_key` on `(tenant_id, key, lower(locale), message_set)` with nulls not distinct), `area` (`setup`/`app`; `CHECK`), `text` (`jsonb` string or plural map; `CHECK` on the JSON type only), audit columns; key `(tenant_id, id)`. Holds only the messages the tenant edited or added (kn-dev spec ops/tenant-provisioning Part A). The hook `ui-message-rules` checks the text, the reserved keys and the packaged placeholders. |
| `ui_message_packaged` | platform | `0444` | The packages' `ui-messages`, once for every tenant, written by `migrate`: `package_key`, `package_version`, `natural_key` (unique per package), `content_hash`, the message's columns. One policy: every tenant reads it, none writes it. Views, all `security_invoker` and read-only: `ui_message_untouched` (each tenant's packaged messages with no provenance row and no row of its own), `ui_message_live` (what a read of `ui-messages` selects from), `package_resource_live` (provenance, with the untouched messages'). |
| `ui_slot_assignment` | tenant | `0025` | `ui-slot-assignments` (spec p2/34; kind `config`): `name` (unique per tenant), `slot`, `area`, `collection` and `profile` (natural keys), `target` (JSON), `title`, `sort_order`, `active`. A partial unique index keeps one active row per single slot, collection and profile. |
| `ui_record_action` | tenant | `0426` | `ui-record-actions` (spec p8/23; kind `config`): `name` (unique per tenant), `collection` and `profile` (natural keys), `label`, `icon`, `kind`, `config` (JSON), `visible_when`, `confirm` (JSON), `placement`, `sort_order`, `active`. `collection` gains `related_lists` and `key_fields` (JSON arrays, default `[]`) in the same migration. |
| `flow` | tenant | `0049` | `flows` (spec p3/02; kind `config`): `name` (unique per tenant), `display_name`, `description`, `active` (default `false`), `trigger`, `input_schema`, `output_schema`, `definition`, `layout` (`jsonb`), `run_as` (a user's email, checked by `flow-rules`; no FK), `step_logging` (default `full`), `timeout_seconds`, `retention_days` (1 to 3650), audit columns. No CHECK on the JSON beyond its type: the hook `flow-rules` checks the trigger, the schemas and the definition. |
| `flow_tool` | tenant | `0049` | `flow-tools` (spec p3/02; kind `config`): `key` (unique per tenant), `display_name`, `description`, `category`, `kind`, `input_schema`, `output_schema`, `errors`, `trigger_types`, `retry` (`jsonb`), `timeout_seconds`, `max_timeout_seconds`, `idempotent`, `config_editor`, `flow` (natural keys), `since`, audit columns. Package rows and a tenant's subflow tools; the hook `flow-tool-rules` keeps tenants to kind `flow`. |
| `trigger_type` | tenant | `0049` | `trigger-types` (spec p3/02; kind `config`, read-only): `key` (unique per tenant), `display_name`, `description`, `config_schema`, `requires_run_as`, `run_state`, `since`, audit columns; installed per tenant by the loader. |
| `validation_rule` | tenant | `0027` | `validation-rules` (spec p2/26; kind `config`): `name` (unique per collection), `collection_id` (immutable; deleted with the collection), the rule's formula, message, field, event and severity. A write bumps the collection's definition version |
| `auto_number_counter` | tenant | `0039` | One row per `AUTO_NUMBER` field (spec p2/27): the field's id and the last number given, written with `UPDATE … RETURNING` at stage 9 under the record's transaction, so a rollback returns the number. Data-side: a config export never carries it. Migration `0300` (kn-dev spec p10/04 R24-R28) adds `scope_key`: a scoped series counts once per `(field, scope_key)` (`''` for an unscoped one), a gapless series keeps the number of a retained record, and the trigger functions of a ledger table (`kn.ledger.append_only`, `kn.ledger.unbalanced`) are attached to a ledger's table by `DdlOp::CreateLedgerGuards`; `collection.ledger` holds the attribute. |
| `config_apply` | tenant | `0041` | The apply log (spec p2/31 R39): one row per admitted apply, committed with it, or in a new transaction for a refusal: environment, mode, the tree, plan and base digests, `outcome`, `error_code`, `counts`, `destructive_count`, `self_lockout`, actor, approver, request id, times; `0048` adds `bundle_name`, `bundle_version` and the outcome `partial` (spec p2/36); `0103` adds `actor_via_id`, the install a delegated apply acted through (kn-dev spec p5/15 C9). Read at `GET /api/admin/config/applies`; `record_version.apply_id` names it (C8) |
| `config_plan_approval` | tenant | `0041` | A person's approval of one plan digest (spec p2/31 R50): not a collection, so no generic route reads or writes it; written only by `POST /api/admin/config/approvals` and the apply that consumes it. One live row per `(tenant_id, plan_digest)`; a rollback restores it, and a consumed row never serves again |
| `credential_type` | tenant | `0051` | `credential-types` (spec p3/05 C1; kind `config`, read-only): the credential type catalog, package content only (core's `records/credential-types.json`, a module's own). `key` (unique per tenant), `display_name`, `description`, `owner`, `scopes`, `properties_schema`, `secret_schema` (`jsonb`; the secret's shape, never a secret), `testable`, `since`, audit columns. The loader refuses an update that changes an installed type's binding properties (`x-kn-secret-binding`). |
| `credential` | tenant | `0051` | `credentials` (spec p3/05 C2; kind `config`): `name` (unique per tenant, `^[a-z0-9][a-z0-9._-]{0,99}$`, immutable), `display_name`, `credential_type` (the type's key, immutable; a text reference, not a foreign key), `description`, `active`, `properties` (`jsonb` object, checked by the type's `propertiesSchema`), audit columns. Never a secret. |
| `credential_secret` | tenant | `0051` | The one sealed secret of a credential (spec p3/05 C4, C5): `credential_id` (key with `tenant_id`; deleted with the credential), `envelope` (the `KV` 01 envelope), `kid` (8 bytes, indexed: the rewrap walk), `created_at`, `updated_at`, `updated_by`. No collection maps to it: no generic read path selects it. |
| `credential_state` | tenant | `0051` | A credential's last test and last use (spec p3/05 C2's computed attributes, kept outside the item): `last_tested_at`, `last_test_status`, `last_test_code`, `last_test_started_at`, `last_used_at`. No collection maps to it. |
| `credential_test` | tenant | `0051` | `credential-tests` (spec p3/05 C15; kind `log`, read-only): one row per test, deleted with its credential: `status` (`PASSED`/`FAILED`), `code`, `http_status`, `duration_ms`, `tested_at`, `tested_by_id`, audit columns; index `(tenant_id, credential_id, tested_at DESC, id DESC)`. |
| `credential_test_budget` | tenant | `0051` | The tenant's test window (spec p3/05 C15, `vault.test.max-per-minute`): `window_started_at`, `count`. No collection maps to it. |
| `platform_credential` | platform | `0051` | The platform's credentials (spec p3/05 C11; `/api/admin/platform-credentials`, not a collection): the `credential` columns without `tenant_id`; `name` unique. Only a `PlatformTx` reads it. |
| `platform_credential_secret` | platform | `0051` | The `credential_secret` columns without `tenant_id`, for platform credentials; sealed with the platform scope byte (C5). |
| `platform_credential_state` | platform | `0051` | The `credential_state` columns without `tenant_id`. |
| `platform_credential_test` | platform | `0051` | The `credential_test` columns without `tenant_id` and `updated_*`; index `(credential_id, tested_at DESC, id DESC)`. |
| `platform_credential_test_budget` | platform | `0051` | The platform's test window: one row (`singleton`, unique and always true), `window_started_at`, `count`. |
| `platform_credential_read_window` | platform | `0051` | One coalescing window of capability reads (spec p3/05 C19, spec p2/11) per `(credential_id, capability, consumer)` (unique): `credential_name`, `opened_at`, `ends_at` (indexed: the closer's walk), `first_event_id`, `repeats` (reads after the first). No foreign key: a window outlives its credential's delete, so its closed `platform-credential.read` entry is still written. Only `kn_core::vault::store` names it. |
| `rate_capacity` | platform | `0125` | The rate ledger's caps in use (kn-dev spec p2/18 → Ledger capacity): `kind` (`heads`, `receipt-slots`), `stripe` (0–15; `rate_capacity_stripe` of a head's key hash or a realm's context and tenant), `used`; unique `(kind, stripe)`. A stripe holds a sixteenth of `rate.ledger.max-heads` or `rate.ledger.max-receipt-slots`. An admission's `TenantTx` reaches it only through `rate_capacity_take`, which takes stripe by stripe in order or takes nothing; the recovery pass gives back what it collects (`rate_capacity_release`). |
| `rate_credential_generation` | platform | `0125` | The internal credentials contexts were created through (kn-dev spec p2/18 → Ledger capacity): `generation` (a SHA-256 of a fixed label and the credential, never the credential), `state` (`CURRENT`, at most one, or `RETIRED`, for good). `rate_context.credential_generation` names one; the recovery pass reclaims the fenced, collected contexts of a retired one. |
| `ui_input_head` | platform | `0023` | The one global head G of a view's admission inputs (the `ui.views.*` definitions and platform values): `incarnation`, `revision`, `schema_epoch`, `last_xid`. Advanced by trigger, once per transaction. |
| `ui_input_tenant_head` | tenant | `0023` | A tenant's heads: `catalog_generation` (C, the `component` rows) and `limit_generation` (L, its `ui.views.*` requests). Advanced by trigger, once per transaction; a row is created with the tenant. |
| `ui_setup_category` | tenant | `0008` | `ui-setup-categories` (spec p1/11; kind `config`, read-only): `name` (unique per tenant), `display_name`, `description`, `icon`, `"group"` (the hub's filter tab), `sort_order`, audit columns. Core package content (`records/ui-setup-categories.json`). |
| `personal_access_token` | tenant | `0012` | Personal access tokens (spec p2/01; the `personal-access-tokens` API, not a collection): `user_id` → `platform_user (tenant_id, id)` `RESTRICT`, `name` (1–200 chars, no control character), `token_prefix` (`klt_` and four characters, shown in lists), `token_hash` (SHA-256 of the token, 32 bytes, unique across tenants; the token itself is never stored), `expires_at` (required), `last_used_at` (the edge's batched reports, never moved back), `created_at`, `created_by`, `revoked_at`, `revoked_by`. A revoke keeps the row. Partial unique index `personal_access_token_live_name`: a name once per user among live tokens. |
| `quota_usage` | tenant | `0014` | A `period` quota's usage (spec p2/06 → Usage; not a collection): `key` (≤ 128), `period_start` (the UTC start of the period), `used` (`>= 0`), `created_at`, `updated_at`; unique `(tenant_id, key, period_start)`. Written only by `QuotaMeter` (`core_settings::quota`), one conditional upsert per report, so a consume never passes the limit. |
| `_kn_migrations_core` | history | sqlx | sqlx's history shape; `migrate` enables and forces RLS on it and revokes every app-role privilege on it on each run. |

The outbox tables are kn-sdk-rust's `kn-outbox/sql/outbox.sql`, written out once as `0002` (its
comments are the column contract). They are the schema's only tables not keyed by a `uuid`:
`kn_outbox::testing::catalog_exceptions()` names each one (spec p1/05 Q29), and
`outbox_tables_match_kn_outbox` checks the migrated tables against what the linked `kn-outbox`
expects. A pinned login gets no privilege on them: a row names its own subject. The app role has
DML through the default privileges; `tenant_isolation` keeps a `TenantTx` to its own tenant's
`outbox` rows, and RLS without a policy keeps it out of the platform queue.

`kn_pinned_tenant()` returns the tenant of a pinned login (`session_user` in `tenant_db_role`), or
`NULL`. It is `SECURITY DEFINER`, `STABLE`, `search_path = pg_catalog, public`, executable by
`PUBLIC`. A pinned login sees only its tenant whatever it sets the binding to.

Every tenant table of `0003` also has `UNIQUE (tenant_id, id)` (the target of composite
foreign keys, spec p1/07 Q8). A system collection's table has the audit columns `created_at`,
`created_by`, `updated_at`, `updated_by`; `created_by` and `updated_by` carry no foreign key (a
platform write stamps `NULL`; users are anonymized, never deleted). A kernel field's column is the
snake_case of its name with its storage type's column type; `migrate` checks both (package check
8). The full mapping from today's tables, and what the converter does with each, is spec p1/03 →
Tables. Nothing is seeded by a migration: the `load-core-metadata-package` step installs the core
package and applies its platform content (the tiers and the setting definitions, spec p1/04);
`seed-module-registry` (spec p4/01 C21), `edge-routes` and `edge-route-policies` write the seeded
modules' versions and definitions, the route table and the route policies (spec p1/10).

**User tables** (spec p1/07 → Storage contract). Each tenant's user collections live in its
data schema (`tenant.data_schema`, `t_<slug>`), one table per collection,
named by the collection name. The DDL engine (`core_storage`, through kn-db's DDL session in the
write's own `TenantTx`) creates the schema on first use and every table, column, key and index;
all are owned by `kn_platform`, and no migration creates them. A user table has the system
columns `id`, `tenant_id`, `created_at`, `created_by`, `updated_at`, `updated_by`, the keys
`pk_<t>` (`id`), `tk_<t>` (`UNIQUE (tenant_id, id)`) and `ck_<t>_tenant` (`CHECK (tenant_id =
'<tenant id>'::uuid)`, the data schema's own tenant), RLS enabled and forced with
`tenant_isolation`, and one nullable column per field without a default (C5). A reference
field adds `fk_<t>_<column>` (`(tenant_id, column)` → the target's `(tenant_id, id)`; `LOOKUP`
`ON DELETE SET NULL (column)`, `MASTER_DETAIL` `CASCADE`) and `ix_<t>_<column>`; a unique field
adds `uq_<t>_<column>`. Every user table has the system index `co_<t>` on `(tenant_id,
created_at, id)` (kn-dev spec ops/db-query-load B1: the default list order and cursor pages),
created with the table and added by reconcile where it is missing. A target is another user table or a system collection's `public` table
(Q8). Names over 63 bytes end in a hash (kn-db `names::bounded`). `0006` grants the app role
`USAGE` on every schema `kn_platform` creates (`ALTER DEFAULT PRIVILEGES … ON SCHEMAS`); table DML
comes from `0001`'s default privileges. `migrate`'s `reconcile-collection-tables` step brings
the tables back to their definitions.

A user table has **no foreign key to `public.tenant`** (spec p2/12). Every tenant write holds
`ROW SHARE` on `tenant` (its outbox and history rows check their own tenant key), and dropping a
table with such a key needs `ACCESS EXCLUSIVE` there, so a collection delete waited for every
tenant's open writes and answered `503 SCHEMA_BUSY`. `ck_<t>_tenant` keeps a database-level
guarantee without locking another table: no role, `kn_platform` included, stores another tenant's
id in a data schema (a `23514` on it is a defect, `500`). A tenant with data still cannot be
deleted by accident: its `public` rows keep their `RESTRICT` keys. `0011` drops the old
`fk_<t>_tenant` from every data schema (found by definition in `pg_constraint`: one column
`tenant_id`, referenced table `public.tenant`; never by name), and reconcile then adds each
`ck_<t>_tenant` as a `CREATE` item. A reference to a system collection keeps its composite key to
that `public` table, so its table's drop still waits for that table's writers, bounded by
`metadata.ddl.lock-timeout-ms` (spec p2/12 D2). `user_table_passes_check_catalog` runs `check_catalog` on
`public` and a data schema together; a hyphen in a collection name is that table's convention-7
exception.

A `TenantTx` reads no settings platform table (RLS on, no policy): a tenant request reads the
settings registry, which core loads in one `PlatformTx("settings.registry")` and replaces only in
its `ConfigChanged` handler (spec p1/04 C22).

The exact table list is pinned by `core_tables_are_exactly`; a new table updates the snapshot in
the PR that adds it.

### Search (migration 0043, spec p2/32)

| Table | Holds |
|---|---|
| `kn_data.search_document` | one row per indexable, non-blank field value: `record_id`, `field_id`, `config` (text: the text configuration it was built with), `tsv`, `updated_at` (the record's) |
| `search_reindex` | reindex jobs: state, lease, keyset cursor, `generation` / `pass_generation`, attempts; one active job per collection and one for all (`NULLS NOT DISTINCT`) |
| `search_retry` | records whose indexing failed: ids, `error_class`, attempts and backoff, never a value |
| `search_coverage` | one row per user collection: the last walk's published counts, beside the running walk's lease, cursor and `walk_*` counts |

All four have the forced `tenant_isolation` policy. `search_document` has
`ix_search_document_field (tenant_id, field_id)` for searches and, from `0127`,
`ix_search_document_config (tenant_id, collection_id, field_id, config)` for the coverage walk's
configuration check (kn-dev spec ops/db-query-load A1). It has no GIN index: with
`ts_match_vq` not `LEAKPROOF` no plan could use it under RLS, so a search reads the candidate
rows of the admitted fields. Definition writes take the collection row `FOR NO KEY UPDATE`
(kn-db `lock_row_within`, `metadata.ddl.lock-timeout-ms`) before DDL and purge; the indexer
holds it `FOR SHARE`, so a purge and an indexer never interleave.

### Jobs (migration 0050, kn-dev spec p3/01)

| Table | Holds |
|---|---|
| `job_queue`, `job_queue_dead` | kn-sdk-rust `kn-jobs`'s queue (copied verbatim from its `sql/jobs.sql`; `kn_jobs::testing::check_queue_tables` pins them): due time, attempts, retry policy, the claim's lease, the last error |
| `job_type` | the `job-types` catalog: key, scopes, `runs_as`, parameter and output schemas, timeout, retry |
| `scheduled_job` | the `scheduled-jobs` config rows, plus the scheduler's own columns `next_run_at`, `last_run_at`, `last_status` (index `scheduled_job_due` on `(tenant_id, next_run_at) WHERE active`); `calendar` and `on_non_working_day` (kn-dev spec p10/20, check `scheduled_job_calendar_required`, index `ix_scheduled_job_calendar`) |
| `calendar`, `calendar_rule`, `calendar_day`, `period_schedule`, `cutoff_rule` | the five calendar collections (kn-dev spec p10/20, migration `0280_calendars.sql`): tenant tables, `root-write` tree scope (a node reads, the root writes). `calendar_rule`, `period_schedule` and `cutoff_rule` carry spec p2/48's range keys (`rk_` exclusion constraints on `effective_from`/`effective_to`), `calendar_day` is unique on `(calendar_id, date)` |
| `job_run` | the `job-runs` log: one row per slot run, skipped or run now; deleted with its scheduled job (`ON DELETE CASCADE`); `job_run_finished` serves retention |

All have the forced `tenant_isolation` policy. A worker's claim is one `PlatformTx` labelled
`job-claim` across tenants (as the outbox relay), under an advisory lock of class `0x6b6a6f62`;
everything a job does runs in its tenant's `TenantTx`.

### Approvals (migration 0061, kn-dev spec p3/11)

| Table | Holds |
|---|---|
| `approval_process` | the `approval-processes` config rows: the collection (by name), `order`, the entry `condition`, `record_editability`, `submitter_field`, `allow_recall`, `allow_self_approval`, and the JSON `steps` and `field_updates` |
| `approval_request` | one submission of one record, keyed by `collection_name` (a collection's name is immutable) and `record_id`: status, comments, the current step, who submitted and completed it, `record_editability`, and `pinned`, the process as submitted (never served) |
| `approval_assignment` | one approver of one started step: `request_id` (`ON DELETE CASCADE`), `approver_id`, status, `step`, `step_index`, the request's `collection_name`, `record_id` and `submitted_by` copied in, the comment and `decided_at` |

All three have the forced `tenant_isolation` policy. The partial unique index
`approval_request_pending (tenant_id, collection_name, record_id) WHERE status = 'PENDING'` holds
one pending request per record and is what the record lock probes (C11) on every update and
delete. A deleted process leaves its final requests (`ON DELETE SET NULL (process_id)`); its
delete guard waits for the pending ones. `data_record_version` gains `approval_request_id` (the
request an approval's write went through, C10), and its `change_source` CHECK adds `APPROVAL`.

Migration 0064 (kn-dev spec p3/12 C9) adds `title_message`, `title_variant` and `detail_field` to
`activity_source`: an `entries` source's title from copy, picked by an enum attribute, and its
second line.

### Module versions (migration 0066, kn-dev spec p4/01)

| Table | Holds |
|---|---|
| `module_version` | the platform registry, one row per (`module_id`, `version`): the distribution's seed (`origin` `distribution`, no URL) and the operator's registrations (`registered`, with the manifest's URL); the tier, the manifest as JSON and its digests, the package's and the UI manifest's digests, the total bytes, `withdrawn` |
| `module_version_file` | each version's files in fetch order (`ordinal`): kind (`manifest`, `package`, `ui-manifest`, `ui-asset`, `wasm`), path, `sha256` and bytes |
| `module_blob` | the registry's file bytes, keyed by `sha256` |
| `tenant_module_version`, `tenant_module_version_file`, `tenant_module_blob` | a tenant's own versions (`tier` `tenant` only), as above with `tenant_id` |
| `module_fetch_budget` | a tenant's fetch window (`modules.fetch.max-per-minute`); its row also serializes the tenant's version writers, so the quota and the stored bytes stay bounded |

The three platform tables have RLS enabled and forced with no policy: only a `PlatformTx` reads
them, and a tenant's request reads the registry with a labelled platform read. The four tenant
tables have the forced `tenant_isolation` policy. A blob belongs to one store (no blob is shared
across tenants or with the platform) and is content-addressed: `module_blob` and the file tables
are `check_catalog` exceptions to the id convention (`testing::module_store_exceptions`). A file
row keeps its blob (`ON DELETE RESTRICT`); deleting a version deletes, in the same transaction,
the blobs no other version of its store references.


### Module invocation (migration 0074, kn-dev spec p4/04)

| Table | Holds |
|---|---|
| `tenant_module.settings`, `.setting_defaults` | an install's own setting values by key, and each definition's default of the installed version; a call's resolved settings are `setting_defaults || settings` |
| `tenant_module_health` | the breaker: one row per install with failures or an open breaker (`state`, `consecutive_failures`, `opened_at`, `retry_at`, `open_seconds`, `probe_id`, `last_failure`); no row means closed; deleted with its install |
| `tenant_module_budget` | an install's one-minute request windows, one row per install: health checks on demand, credential reads and (migration 0078, spec p4/05 C22) published events |
| `module_task` | one async action call waiting for its outcome (`status`, `output`, `error`, `expires_at`, `last_heartbeat_at`), unique by `call_id`; no foreign key to the install, so it outlives an uninstall as a log row |

All three tables have the forced `tenant_isolation` policy.

### Module events (migrations 0077, 0078, kn-dev spec p4/05)

| Table | Holds |
|---|---|
| `tenant_module_subscription` | one row per install, subscription key, event type and collection (`''` for a catalog event): what the fan-out matches; written only by the subscriptions contributor in the apply's `TenantTx` |
| `tenant_module.deliveries_from` | set on install and every enable: an older event is never delivered |
| `event_type.owner` | `module:<id>` on a module package's own entries, NULL on the distribution's |
| `event_dead_letter.tenant_module_id`, `.subscription`, `.event_type` | a module delivery's dead letter; the system collection `tenant-module-dead-letters` reads them through the `security_invoker` view `tenant_module_dead_letter`, which has no `INSERT`, `UPDATE` or `DELETE` grant |

`tenant_module_subscription` has the forced `tenant_isolation` policy.

### Port calls (migration 0080, kn-dev spec p4/07)

| Table | Holds |
|---|---|
| `tenant_module_apply.requires` | the ports the apply consented to, `[{port, version, optional}]`: `POST /api/port-calls` admits a port only when the install's last apply lists it; `[]` for an uninstall and for applies before 0080 |
| `tenant_module_budget.port_calls`, `.port_calls_started_at` | the install's one-minute window of port calls (`modules.ports.max-calls-per-minute`) |

### Service principals (migration 0069, kn-dev spec p4/02)

A module install's service principal is a `platform_user` row with `user_type` `SERVICE` (C14),
written only by the module host (`core_modules::principals`):

- `email` is nullable, with `platform_user_service_email` `CHECK ((user_type = 'SERVICE') = (email IS NULL))`:
  every other row still has an email. `platform_user_service_username` refuses a username on a
  `SERVICE` row, `platform_user_service_status` its statuses other than `ACTIVE` and `INACTIVE`.
- `retired_at` marks a principal whose install was uninstalled (C16); `platform_user_service_retired`
  allows it only on an `INACTIVE` `SERVICE` row, so a retired row never becomes active again.
- The trigger `platform_user_service_kind` refuses a `user_type` change into or out of `SERVICE`.
- `profile.service_principal` marks the principal's own profile (C15); the partial unique index
  `platform_user_service_profile (tenant_id, profile_id) WHERE user_type = 'SERVICE'` keeps one
  principal on it.
- `permission.service_grantable` (default `true`; the seed sets `false` on six entries, C15a).
- The trigger `platform_admin_not_service` refuses an in-effect `platform_admin` row whose grantee is
  a `SERVICE` user (C18): a `CHECK` cannot read `platform_user`.

### Security audit (migration 0021, spec p2/11)

| Table | Holds |
|---|---|
| `event_type` | the `event-types` catalog, read-only |
| `audit_event`, `platform_audit_event` | the log; nothing updates or deletes a row in Phase 2. `0138` adds `audit_event.actor_org_node_id` (not null; the root, the tenant id, for rows from before) and `actor_org_assignment_id`, the actor's org node and assignment (kn-dev spec p9/06 R56; index `audit_event_tenant_actor_node`) |
| `audit_receipt`, `platform_audit_receipt` | the writer's dedup ledger: event id, digest, source |
| `audit_intake_key` | intake's retry key per edge item: digest, window, phase |
| `audit_storage_usage` | per tenant, the stored bytes and rows the watermark reads, changed in the insert's transaction |
| `audit_pending`, `platform_audit_pending` | the source's durable handoff: bytes, digest, lane, charge, next attempt |
| `event_dead_letter`, `platform_event_dead_letter` | what the writer refused, one row per refused message: `0439` adds `fingerprint` (the SHA-256 of subject, headers and payload, unique per consumer), `attempts` and `last_attempt_at`, so an event its source re-publishes adds no row. A row without a fingerprint (a module delivery's, or one from before `0439`) is keyed by its stream position in the tenant table |

Stored bytes count each body plus a fixed 96 for its receipt, or 96 for an intake key. The schema
`audit_queue` holds kn-outbox's five queue tables, written out in the migration, with its own
partition rows: `kn-core`'s audit relay reads it, the ordinary relay never does. Its row count is the
audit partition count, changed only with both queues empty and every writer stopped. A pinned role
has no privilege on any table above. The audit relay needs its own pool connection, so size a pool
for it as for the ordinary relay.

### Org tree (migration 0128, kn-dev spec p9/01)

| Table | Holds |
|---|---|
| `org_node_type` | the `org-node-types` config rows: `name` (unique per tenant), `display_name`, `description`, `allowed_parents` (`jsonb`, the type names a node of the type may sit under). Core's package seeds `root`, which lists none. |
| `org_node` | the `org-nodes` data rows: `parent_id` (`(tenant_id, parent_id)` → `org_node`), `name`, `description`, `node_type` (`(tenant_id, node_type)` → `org_node_type (tenant_id, name)`, restrict), `status` (`ACTIVE`/`SUSPENDED`), `external_key` (unique per tenant when set, `org_node_tenant_id_external_key_key`). `CHECK org_node_root_has_no_parent`: a node has no parent exactly when its id is the tenant's id; `CHECK org_node_only_root_is_root`: exactly that node has the type `root`. |
| `org_node_closure` | one row per (ancestor, descendant) pair, the node itself at depth 0: `(tenant_id, ancestor_id, descendant_id)` the key, `depth` (`smallint`), both ids → `org_node`; `ix_org_node_closure_descendant (tenant_id, descendant_id, depth)`. No creation time and no id of its own (a `check_catalog` exception). |

All three have the forced `tenant_isolation` policy. `org_node` names its type by name, as the API
does (a `check_catalog` exception on convention 1). Only `core_org_tree::create_root` inserts a root
(`core_org_tree::scans::only_create_root_inserts_a_root`): at provisioning, in the provisioning
transaction, and in the post-migrate step `create-org-tree-roots` for a tenant from before. Every
other node write goes through the pipeline and its `org-nodes` hooks, which take the tenant's tree
lock (`TenantTx::lock_org_tree`, advisory class `0x6B6E_6F74`) before any row lock and keep the
closure exact: a create inserts the node's rows, a move deletes the subtree's rows to its old
ancestors and inserts them to its new ones, a delete (of a leaf) removes the leaf's rows.

### Org assignments (migration 0130, kn-dev spec p9/02)

| Table | Holds |
|---|---|
| `org_assignment` | the `org-assignments` data rows: a profile a user holds at a node. `user_id` (→ `platform_user`), `org_node_id` (→ `org_node`), `profile_id` (→ `profile`), each `(tenant_id, …)` and restrict; `status` (`ACTIVE`/`SUSPENDED`), `last_used_at`; `UNIQUE (tenant_id, user_id, org_node_id)`; `ix_org_assignment_node`. The row at the root (`org_node_id = tenant_id`) is the user's **root assignment**. |
| `org_node_invitation` | kn-dev spec p9/07 R20–R23: one row per invitation to a node: `org_node_id` (the invited node, tree-scoped: its `org_node_reach` set and `no_org_node_invitation`), `inviter_id`, `binding_node_id`, `profile_id`, `org_assignment_id`, `user_id`, `existing_user`, `user_type` (`INTERNAL`/`PORTAL`), `subject_generation` and `initiator` (migration 0136, R22: the user's generation and the inviter's credential when written, what kn-identity's delivery matches the event against through `GET /internal/tenants/{tenantId}/org-node-invitations/{id}`), `created_at`; `ix_org_node_invitation_inviter (tenant_id, inviter_id, created_at)` counts an inviter's hour, `org_node_invitation_created (tenant_id, created_at, id)` the retention job `core.org-node-invitations.retention` (`org-tree.invitations.retention.max-age-days`, default 30). |

Columns added: `org_node.access_cutoff_at` (R34: the trigger `org_node_cutoff` stamps it at the
write's clock when a node becomes `SUSPENDED`, and core's `org-nodes` effect when a node moves under a
suspended ancestor; never cleared) and `personal_access_token.org_assignment_id`, `org_node_id`
(R24: the token's binding; partial indexes on the live rows).

Kn-dev spec p9/07 (migration `0133_delegated_node_admin.sql`): `org_assignment` is tree-scoped
(`treeScope: node`, `treeReads: down`) with kn-db's `bound_user_tree_policies`: a binding reads the
rows of its subtree, through `app.current_user_id` its own user's rows at every node, through
`app.current_org_assignment` the assignment it is bound through (kn-dev spec p9/06 R3, migration
`0137`: a hop of work at a node acting through an assignment above it reads that row; kn-db sets it
for `NodeBinding::assigned` below the root, and kn-jobs binds every hop with its context's
assignment), and every service principal's root assignment (`service_principal`, set from the profile by the trigger
`org_assignment_service_flag`: a capability's principal is read in a node-bound write); writes
keep the reach (`schema::tests::org_assignment_policies_are_rendered`). `platform_user.assignment_count`
is kept by the trigger `org_assignment_count` on every insert and delete (R18: ownership compares it
with the assignments below a node). `org_node.suspended_by_node`, `org_assignment.suspended_by_node`
and `platform_user.deactivated_by_node` name the binding node of the node admin that suspended or
deactivated the row (R11, R15, R19). `profile.assignable_profiles` (R5) and `ui_route.node_admin`
(R35) are new columns.

**`platform_user.profile_id` is a projection** (C2). Its one writer is the trigger
`org_assignment_project()` on `org_assignment`: on a root row it sets the column to the row's profile
while the row is `ACTIVE`, and to null when the row is suspended or deleted, under the
transaction-local flag `kn.profile_projection`; `platform_user_profile_projection` refuses any other
write of a non-null value (`schema::tests::profile_id_has_one_writer`,
`another_trigger_cannot_write_profile_id`). So every reader that means tenant-wide authority (the
last-platform-admin counts, the lockout triggers of migrations 0091 and 0097) counts only a live root
assignment. The same trigger bumps the user's `identity_user_security.user_epoch` on every
assignment write, and a root row's status change or delete needs the users write's early admin
guard. `org_assignment_before` refuses a change of `user_id` or `org_node_id`; the
`org_assignment_delegation_profile` and `org_assignment_service_profile` triggers keep a delegation
profile on no assignment and a service profile on its own `SERVICE` principal's root only.
`kn_core::scans::profile_id_readers_are_classified` lists every Rust reader of the column.

The post-migrate step `create-root-assignments` (after `create-org-tree-roots`) gives each tenant's
users that have a profile and no root assignment theirs, then binds the tenant's unbound PATs to
their owners' roots and revokes the rest (reason `assignment-removed`), one `TenantTx` per tenant; a
tenant without a root fails the step.

Test databases only: `migrate()` in `testing.rs` also runs `src/testing/assignments.sql` as the
superuser, into the schema `kn_test`: a user's first root assignment written by
`core_org_tree::assignments::write_root` takes the id kn-service's `TestSigner` signs by default,
and `kn_test.root_profile`, `pre_slice` and `raw_profile` are the fixtures' profile writes.

### Reach (migration 0131, kn-dev spec p9/03)

Every `TenantTx` binds a node: its `BEGIN` sets `app.current_org_node` beside
`app.current_tenant_id`, and a root binding (the node is the tenant) adds `SET LOCAL ROLE
kn_org_root` (`kn_db::NodeBinding`; a path with no caller binds the root with a labelled
`NodeBinding::root`, listed in its service's `scans::root_bindings`). Columns added:
`collection.tree_scope` (`node`, `tenant`, `root`, and since 0132 `root-write`; every system collection `root` but `list-views`) and
`collection.tree_reads` (`down`, `down-and-up` on a `node` collection, else null).

A **tree-scoped table** (every user collection's, in its tenant's data schema) has `org_node_id uuid
NOT NULL` (→ `org_node`, the record's node; reconcile adds it at the tenant's root to a table from
before, C10) with its index, and, beside `tenant_isolation`, one restrictive policy set
(`kn_db::policy::tree_policies`): `node`/`down` reads and writes the bound node's subtree
(`org_node_id IN (SELECT descendant_id FROM org_node_closure …)`, writes checked by one closure
probe), `down-and-up` also reads the node's ancestors, `tenant` is read by every node and written
at the root only (`ck_<t>_root`). Every set is `TO` the app role; the root's own set checks that the
node it writes is one of its tenant's. A `treeScope` change swaps the set under the collection's
lock (`TenantTx::ddl`'s `ReplaceTreePolicies`); `node` → `tenant` with records off the root is `409
TREE_SCOPE_IN_USE`. A unique key is per node by default (`(tenant_id, org_node_id, …)`), tenant-wide
when the key says `scope: tenant`. `check_catalog`'s convention 8 refuses a data table without the
column, its index or exactly one set (`kn_core::testing::tree_scope_exceptions` lists the system
tables that are not tree-scoped, each with its reason). The search tables (`search_document` and
its jobs) stay exceptions with no node column (kn-dev spec p9/05 R7, C1): search reads reach from
the live record inside its statement, so a move needs no reindex.

**`root-write`** (migration 0132, kn-dev spec p9/05 R26): a fourth `tree_scope`, for a system
collection only (`list-views`, `list_view`). Every binding reads it under the profile's grants;
the record routes refuse a non-root write `403 ORG_NODE_READ_ONLY`, and the personal routes
(`/api/me/list-views`) write the caller's own rows at every binding. The table has no
`org_node_id` and no reach policy; instead three restrictive policies `org_root_write_insert`,
`_update`, `_delete` `TO` the app role (a root binding runs as `kn_org_root`, so they never bind
it) admit only rows whose personal column is set (`owner_id IS NOT NULL`; `false` for a
collection with no personal field; `kn_db::policy::root_write_policies`). Convention 8 accepts a
table as `root-write` only with exactly those three, restrictive, on the app role, and no tree
policy or `org_node_id`.

### Custom domains (migration 0135, kn-dev spec p9/10)

| Table | Holds |
|---|---|
| `org_node_domain` | the `org-node-domains` data rows: `host` (unique per tenant, `org_node_domain_tenant_id_host_key`; another tenant's row never conflicts, C2), `org_node_id` (`(tenant_id, org_node_id)` → `org_node`, restrict: R7), `status` (`PENDING`/`ACTIVE`/`LAPSED`), the proof (`token`, `record_name`, server-only), the check clock (`last_checked_at`, `last_check_result`, `proof_missing_since`, `last_api_check_at` for R11's throttle), `lapsed_reason`, `status_changed_at`, and the mirrored certificate state (`certificate_*`, written by the certificate jobs). Forced `tenant_isolation`; a root collection (no `org_node_id` reach column: only a root binding reaches it). |
| `org_node_domain_check` | the `org-node-domain-checks` log rows: `domain_id` (→ `org_node_domain`, cascade), `result`, `checked_at`, `record_name`, `checked_by`. Only the newest `domains.check.history-size` per domain are kept. Forced `tenant_isolation`. |
| `custom_host` | **platform**: each host's one holder (R12): `host` (primary key), `tenant_id`, `domain_id`, `org_node_id`, `generation` (sequence `custom_host_generation`, new whenever the holder changes), the holder's `record_name` and `record_value`, and the takeover contender. The only source of routing (`GET /internal/custom-hosts`). Written only in the labelled `PlatformTx`s `domain claim`, `custom-host release`, `custom-host move`; read in `custom-host registry`. |
| `custom_host_certificate`, `custom_host_revocation` | **platform**: a holder's certificate and its key's vault reference (the ACME slice's), and the revocations a release queues. |

The platform tables have row-level security forced and no policy: only `kn_platform` (BYPASSRLS)
reads them. A tenant row is written only in its tenant's `TenantTx` (rule 4): a claim that
replaces another tenant's holder enqueues `core.custom-host-released` in that tenant's own
transaction, a row that turns `ACTIVE` enqueues `core.custom-host-certificate` in the same one, and the job `core.domain-checks` reconciles any row whose `status` differs from
`custom_host`.

**Surfaces at a node** (migration 0140, kn-dev spec p9/06 R26–R33). `approval_request` sits at its
record's node and each `approval_assignment` at its request's; `bulk_job` at its creator's bound
node, with `org_assignment_id` and `bound_at` (the R1 check: no assignment only at the root) and its
rows and results at the job's node; `document` at its source record's node. Each carries the
`node`/`down` policy set and the `no_<t>` index; `approval-requests`, `approval-assignments`,
`bulk-jobs` and `bulk-job-results` are `treeScope: node` in core's package. A document's own rows
(pages, content, fields, records, views) are reached only through it. `operation_plan` gains
`org_assignment_id`: the drafting assignment, the only binding that lists, reads or carries out the
plan below the root (`PLAN_MISMATCH` reason `binding`).

### Email domains and node-bound sign-in (migration 0142, kn-dev spec p9/09)

| Table | Holds |
|---|---|
| `org_node_email_domain` | the `org-node-email-domains` data rows: `domain` (unique **per tenant only**, `org_node_email_domain_tenant_id_domain_key`: another tenant may hold the same domain, both `ACTIVE`, R10, C1), `org_node_id` (→ `org_node`, restrict: R7), `sign_in_method` (an `auth-methods` name, R23), `status` (`PENDING`/`ACTIVE`/`LAPSED`), the proof (`token`, `record_name`, server-only), the check clock (`last_checked_at`, `last_check_result`, `proof_missing_since`, `last_api_check_at`), `lapsed_reason` (`proof-missing`, `reserved`), `status_changed_at`. Forced `tenant_isolation`; a root collection. |
| `org_node_email_domain_check` | the `org-node-email-domain-checks` log rows (→ `org_node_email_domain`, cascade), as `org_node_domain_check`. Forced `tenant_isolation`. |
| `oidc_provider.org_node_id`, `auth_method.org_node_id` | the node a provider or method is bound to (R12): never the root (`*_not_root`), → `org_node` restrict, so a node with one is not deleted. `kn_auth_methods_usable` counts only tenant-wide methods (R13). |
| `setting_definition.combine` | **platform**: how a definition's `org-node` values combine along a node's path (`intersect`, `union`, `any`, `max`, `min-nonzero`; null takes the nearest value), R24. |

No platform table holds an email domain and no `PlatformTx` writes one: a check activates or
lapses the row in its tenant's `TenantTx`. A decommission deletes, before the nodes, the email
domains, the node setting values, the node-bound methods and then the node-bound providers (R33).
### Node quotas and usage (migration 0150, kn-dev spec p9/11)

| Table | Holds |
|---|---|
| `node_quota` | the `node-quotas` config rows: `name`, `meter` (`records`, `seats`, `portal-seats`, `nodes`), `collection` and `where` for `records`, `node_types`, `entitlement`, `default_limit`, `active`. A root table (no `org_node_id`). |
| `node_entitlement` | one `node-entitlements` row per org node: `org_node_id` (unique, restrict), `values`, `provider`. A root collection. |
| `org_node.entitlement_overrides` | a node's per-key overrides of its caps (R13). |
| `org_node_usage` | direct usage per `(org_node_id, meter)`: `meter` is `seats`, `portal-seats`, `nodes` or `quota:<id>`. Never a root row. Written only by triggers: `kn_node_meter()` (statement triggers `kn_node_meter_ins`, `_upd`, `_del` on a capped table, `SECURITY INVOKER`) and the `SECURITY DEFINER` seat triggers on `org_assignment` and `platform_user`; no Rust writes it (`scans::org_node_usage_has_no_rust_writer`). |
| `member_quota_usage` | tenant-wide rows per member quota and owner (R34), kept by `kn_node_meter()`. |
| `org_node_period_usage` | API calls per node and UTC period (R26), recorded beside `quota_usage`. |

Repairs: `DdlOp::RebuildNodeMeter` and `RebuildSeatMeters` (the migrate step
`build-quota-meters`, `kn-core org-tree recount-usage`).

### Node lifecycle (migrations 0160–0162, kn-dev spec p9/12)

| Table | Holds |
|---|---|
| `org_node_template` | the `org-node-templates` config rows: `name`, `node_type`, `admin_profile`, `settings`, `seed`. A root table. |
| `org_node_offboarding` | one row per offboarding, never deleted: `org_node_id` (no foreign key: it outlives the node), `status`, `node_count`, `requested_by`, `requested_assignment_id`, `confirmed_by`, `not_before`, the step times (`export_ready_at`, `export_expires_at`, `export_erased_at`, `confirmed_at`, `purge_started_at`, `purged_at`, `cancelled_at`), `error_code`, `blockers`, `counts`, `phase` and `cursor` (the export's and the purge's progress), `purge_xid`. The manifest's digest is part 0's `sha256`. Status writes are compare-and-set (R57). |
| `org_node.offboarding_id` | the offboarding that freezes the node's subtree; the partial index `ix_org_node_offboarding` makes the trigger's first probe free when nothing is frozen. |
| `org_node_export_part` | the export's parts: `n` (0 is the manifest), `name`, `kind` (`manifest`, `ndjson`, `file`), `media_type`, `bytes`, `sha256`, `rows`. Read only by the export job and the download routes (`scan::export_parts_are_read_only_by_their_routes`). |
| `org_node_purged_record` | the ledger of purged record ids while their export lives (R36): `internal/record_access` answers from it, and the erasure drains it into `records.erased`. |
| `org_node_tombstone` | one row per purged node: `id`, `parent_id`, `node_type` (a copied name, no foreign key), `external_key`, `depth`, `offboarding_id`, `purged_at`. No name. |

The trigger `kn_org_node_frozen` (migration 0161) runs `BEFORE INSERT OR UPDATE OR DELETE` on the
tables `core_org_tree::lifecycle::FROZEN` lists and on every user collection's table (core-storage's
`DdlOp::CreateFrozenTrigger`); `org_node_domain`, `org_node_email_domain`, `oidc_provider` and `auth_method` take it on `INSERT` only. A frozen row raises
SQLSTATE `KN409`. A delete passes while the offboarding is `PURGING`, and an update passes only in
the purge's own transaction (`purge_xid = pg_current_xact_id()`, migration 0162). `UNFROZEN` lists
the other `org_node_id` tables with their reasons (`freeze_trigger_covers_node_tables`).
`PURGED`, `BLOCKING`, `KEPT` and `RECORD_IDS` classify every table with a node or a typed record
id for the purge (R46, `purge_covers_every_node_table`).

### Saved reports (migration 0449, kn-dev spec p11/02)

| Table | Holds |
|---|---|
| `report_folder` | `report-folders` (kind `config`): `name` (unique per tenant), `display_name`, `parent_id`, `sort_order`. Written at the root |
| `report` | `reports` (kind `config`): `name` (unique per owner, and among those without one), `display_name`, `description`, `folder_id` (`ON DELETE SET NULL`), `definition` jsonb, `owner_id` (null: the workspace's, and only then configuration), `parameter_collections` jsonb (generated: the collections its parameters take a record of, served to nobody; migration 0454, kn-dev spec p11/07 R7) |
| `report_share` | `report-shares`: `report_id`, exactly one of `user_id`, `profile_id` and `node_id` (`CHECK`), `include_below` (a node's only), `access` (`open`, `edit`), `owner_id` (the report's, copied) |
| `report_run` | `report-runs`: `report_id`, `user_id`, `mode`, `status`, `parameters`, `started_at`, `duration_ms`, `datasets` (status and row count each), `definition_hash`, `result_until`, `request` (what a background run needs to run as its person; never served), `reuse_key` (the hash of what a kept live run answers again, kn-dev spec p11/07 R5), `database_ms` and `rows_read` (what it cost, R26) |
| `report_run_result` | A background run's result, or a live run's that may answer again for a few minutes (`id` is the run's): `result`, sealed under the tenant's data key of purpose `documents`, `fingerprint` (the access it was built with), `expires_at` |
| `report_draft` | One question of Ask (kn-dev spec p11/03 R19, R27): `user_id`, `status`, `reason`, `content` (the question, the proposal and its text, sealed under the tenant's data key of purpose `documents` for this row), `fingerprint`, `expires_at`. No generic route reaches it |
| `report_summary` | The words about one run (p11/03 R37): `user_id`, `run_id`, `status`, `content` (the facts and the sentences, sealed as above), `fingerprint`, `expires_at` |
| `report_version` | What a report said after one save (migration 0451, kn-dev spec p11/04 R6): `report_id` (`ON DELETE CASCADE`), `number` (unique per report), `title`, `description`, `definition` jsonb, `owner_id` (the report's, copied), `saved_by` (null for a package), `created_at` (when it was saved). Its owner's alone; no generic route reaches it |
| `report_file` | A report as a file, for one person (migration 0452, kn-dev spec p11/05 R14, R15): `report_id` and `user_id` (`ON DELETE CASCADE`), `node_id` and `assignment_id` (where its person worked when they asked), `status` (`queued`, `running`, `completed`, `failed`, `deleted`), `format`, `dataset`, `request` jsonb (the chosen values, until it ended; never served), `name`, `content` bytea (sealed under the tenant's data key of purpose `documents`), `size`, `records` (whether rows of records are in it), `fingerprint` (the access it was made with), `problem` jsonb, `email_me`, `mailed_at`, `expires_at`. Tenant RLS, forced. A deleted file keeps an empty row until its time is over, so the hourly limit counts it |
| `report_schedule` | What sends a report by itself (migration 0453, kn-dev spec p11/06): `report_id` and `owner_id` (`ON DELETE CASCADE`), `node_id` and `assignment_id` (where its owner worked when they made it), `cron`, `time_zone`, `calendar`, `on_non_working_day` and `next_run_at` (what core-jobs' clock reads), `parameters`, `condition`, `channels`, `attach`, `summary`, `data` (`own`, `copy`), `confirmed` (the hash of what the owner of a copy agreed to), `active`, `paused_reason`, `failures`. Its owner's alone: this table and the seven below are no collections, and only kn-core's `reports::schedules` names them |
| `report_schedule_recipient` | Whom it goes to: exactly one of `user_id`, `profile_id`, `node_id` (with `include_below`), `address` and `chat` |
| `report_schedule_run` | A slot, a Send now, a test, or what a flow sent: `schedule_id` or `sender_id` (neither for a test), `slot`, `test`, `status` and `reason` (what its owner may know), `going` (whether a message of it still has to be made), `worked_at` (turns), `opened`, `recipients`, `agreed` (what a copy's owner had agreed to when it began: a run under other terms than its schedule's ends), `request` (what the form of a test held; never served) |
| `report_delivery` | One run for one recipient (unique per person): `status` and `reason` (what really happened, served only of the owner's own and of copies), `known` (what is told of another person's), `prepared` (decided and kept before it is sent), `fingerprint`, `notification_id`, `channels`, `settled`. An outside address is masked once it has settled |
| `report_delivery_part` | A message and its files while the mail is on its way, or the one copy of a run: `content` sealed under the tenant's data key of purpose `documents`, `expires_at` (a day at most) |
| `report_condition_state` | Whether a schedule's line was crossed the last time, per person; `basis` is the hash of what it was judged for |
| `report_schedule_gone` | A deleted schedule's id, report and owner, so that a mail of it can still be stopped and the stop holds for a later one. It goes with its report or its owner |
| `report_delivery_stop` | Who stopped which schedule or flow; it outlives both. `owner_id` is null for a flow's: the stop holds whoever it runs as. An outside address is its hash alone |
| `report_flow_sender` | A flow that sends a report, by the two names that outlive its edits: `flow` and `report_id` (migration 0454, kn-dev spec p11/07 R17b). A message of it names this id, so a stop holds for a changed or re-made flow |
| `report_result_epoch` | How often a workspace's kept results were forgotten (an erasure); a run that read before it and ends after it keeps nothing (kn-dev spec p11/07 R5) |

`org_root_write_*` admits an owned row from a binding below the root, and no other.

## Export guards (spec p2/20)

`public.kn_export_catalog_guard` and each tenant's `<data_schema>._kn_export_snapshot_guard` are
empty tables that exist for their lock alone (migration `0022`). A configuration export takes
both in SHARE mode before its first snapshot query; a protected writer takes its footprint in ROW
EXCLUSIVE mode before any other lock, in the universal order catalog, sorted tenants, metadata,
`LAST_ADMIN`, rows. Writers stay compatible with each other; an export pauses only them.

- The `tenant` AFTER INSERT trigger `kn_tenant_export_guard` creates the schema (when absent) and
  the guard with the row, so provisioning and fixtures get it in their own transaction. A
  relation already under that name fails the insert: it is never adopted.
- **Tenant guard**: every pipeline write to a non-user collection (`Tx::security_fence`), the
  closed `/api/users`, profile and tenant-status programs, `Loader::install_one`, reconcile, and
  grants. Rows of a user collection are not exported, so their writes take no guard.
- **Catalog guard**: platform content, `package_state`, platform and tier setting values.
- `grant_platform_admin` runs inside provisioning too: a tenant whose metadata the transaction
  already holds was created by it and no export can see it yet, so it declares nothing.

## Module schemas

`field.encrypted` and `field.classification` (migration `0032`, spec p2/21) are a field's
protection. An encrypted field's data column and its companions' are `bytea`, holding `KF` envelopes,
with no index; no read but the record projection selects them.

A module's tables live in its own schema, written by the module's migrations (history table
`_kn_migrations_<repo>`) after core's, as `kn_platform`, under the same conventions and the same
`kn_db::testing::check_catalog`. A module references core's rows by `(tenant_id, …)` and core
never reads a module's tables; the module repo owns the DDL, and this section is the
cross-repo view of it (spec p1/02 Q5, Q7). `kn migrate` applies them in dependency order.

**`identity`** (kn-identity, `crates/kn-identity/migrations/`; spec p1/09a → Storage, spec
p1/09b → Storage). Its `0001` creates the schema and grants the app role `USAGE`; table DML
comes from `0001`'s default privileges here. A kn-identity `TenantTx` uses `identity` as its data
schema (spec p1/09a §9 item 6); it reads no tenant data schema.

| Table | Kind | Notes |
|---|---|---|
| `identity.password_credential` | tenant | A user's password: `user_id`, `password_hash` (argon2id PHC string), `failed_attempts`, `locked_until`, `password_set_at`, `force_change` (a bootstrap password must be changed at first sign-in), `loopback_only` (the well-known password of a local stack: it counts only at a loopback issuer's own address, kn-dev spec ops/dev-quickstart C2), `created_at`, `updated_at`. Unique `(tenant_id, user_id)`: one credential per user. |
| `identity.claim_link` | tenant | A one-time link that sets a first password: `user_id`, `token_hash` (SHA-256, 32 bytes, unique; the token itself is never stored), `login`, `expires_at`, `created_by_tenant_id`, `created_by_user_id`, `minted_by_platform_admin`, `redeemed_at`, `revoked_at`, `revoke_reason` (`superseded`, `user-changed`, `grant-holder`, `credential-reset`). Partial unique index `claim_link_one_open`: at most one open link per user. |
| `identity.client_secret` | platform | A confidential client's secret: `client_id` (unique; a client of the platform setting `identity.clients`), `secret_hash` (HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY`). RLS forced, no policy: only a `PlatformTx` reads it. |
| `identity.grant` | tenant | One authorization of one client for one user: `user_id`, `client_id`, `session_sid`, `code_hash` (unique), `scope`, `auth_time`, `acr`, `refresh_expires_at`, `expires_at`, `revoked_at`, `revoke_reason` (`sign-out`, `refresh-reuse`, `code-reuse`, `client-revoke`, `password-change`, `user-inactive`, `tenant-inactive`). Indexes on open grants per user and per session, and on `expires_at`. |
| `identity.grant_token` | tenant, child of `identity.grant` | One issue of tokens for a grant (generation 0: the code redemption or a direct login): `grant_id`, `generation` (unique per grant), `access_jti` (unique), `access_expires_at`, `refresh_hash` (unique), `refresh_expires_at`, `rotated_at`. `(tenant_id, grant_id)` → `identity.grant` `CASCADE`. |
| `identity.outbox`, `identity.outbox_dead` | tenant | kn-identity's own outbox (`0002`; spec p1/09b → kn-identity's outbox): core's `outbox` and `outbox_dead` in schema `identity`, same columns, keys, policy and autovacuum settings. Holds the `KN_REVOCATIONS` markers (`$KV.KN_REVOCATIONS.j.<jti>`), written in the revoking `TenantTx`; kn-identity's relay drains it (`kn_outbox::QueueSchema::named("identity")`). Core never reads or writes it. |
| `identity.platform_outbox`, `identity.platform_outbox_dead` | platform | The platform queue of the same shape (`0002`). Unused in Phase 1: every marker is a tenant row. |
| `identity.outbox_partition` | platform | kn-identity's 16 partition rows (`0002`), claimed by its relay as core's are by core's. |

Every tenant table has `tenant_id` → `tenant` `RESTRICT`, `UNIQUE (tenant_id, id)`, the one
`tenant_isolation` policy with RLS forced, and its user reference `(tenant_id, user_id)` →
`platform_user (tenant_id, id)` `RESTRICT`: a user with a credential, a link or a grant is never
deleted (users are anonymized). The outbox tables are `check_catalog` exceptions through
`kn_outbox::testing::catalog_exceptions_in`, as core's are. The identity settings are platform content of the kn-identity
package, which `seed-module-registry` installs (owner `module:kn-identity`).

## Migrations

`crates/kn-core/migrations/NNNN_description.sql`, embedded by `sqlx::migrate!` and applied by
`kn-core migrate` in version order, each in its own transaction, as `kn_platform`, with history
in `_kn_migrations_core`. There is no templating: `${…}` is stored as written.

- Concurrent runs serialize on an advisory lock; the second finds nothing to do.
- An applied file whose checksum changed fails the job. A dirty history (a migration that failed
  half way, possible only with `-- no-transaction`) refuses every run until an operator fixes it.
- Versions the binary does not know are accepted (an older release after a newer one migrated).
- `migrate` sets no statement timeout and `lock_timeout` from `db.migrate.lock-timeout-ms`
  (default 10 s; read from the settings tables when they exist, else the embedded default).
  Transactions in `serve` and in the steps take their timeouts from the pool's `TxTimeouts`
  provider at every `BEGIN`: `core_settings::SettingsTimeouts` reads
  `db.tenant-tx.statement-timeout-ms` (the tenant's cached snapshot, else the platform value),
  `db.platform-tx.statement-timeout-ms`, `db.idle-in-transaction-timeout-ms` and
  `db.pool.acquire-timeout-ms` (spec p1/04 C17).
- `serve` never migrates. Its `schema check` startup task keeps it not ready, logging
  ``schema behind: run `kn-core migrate` (missing …)``, until every embedded version is applied
  with a matching checksum.

Post-migrate steps (`kn_core::migrate::steps(nats, binary, segments)`), in order:

1. `provision-streams` (spec p1/05 C15): connects to NATS (`NATS_*` values, the connection named
   after the binary) and creates or updates the core streams, then the KV buckets
   (`kn_nats::buckets::CORE_BUCKETS`: `KN_REVOCATIONS`, spec p1/10 → Revocation view; values
   fixed in code); an immutable mismatch fails the job. `serve`'s `stream check` startup task
   keeps the process not ready until the streams exist.
2. `database_steps()`: each gets the `Db` and opens its own transactions (a `PlatformTx`, or a
   `TenantTx` per tenant).
   - `load-core-metadata-package` (spec p1/03): runs the package checks (including check 8, the
     tables and columns above), applies platform content (one `PlatformTx` per resource),
     installs the core package into every tenant not `DECOMMISSIONED` whose `package_install`
     hash differs (one `PlatformTx` per tenant; a failed tenant rolls back alone), then writes
     `package_state`. Its report is JSON lines on stdout; see
     [`metadata-package.md`](metadata-package.md).
   - `seed-module-registry` (spec p4/01 C21–C23; it replaced spec p1/04 Q5's
     `load-system-module-packages`): checks each module of the distribution's seed
     (`metadata/modules/<id>/`: the manifest pins the package document's bytes, tier `system`),
     then its package (platform content only; checks 9 and 7 against core's platform resources;
     no setting namespace owned twice). In one `PlatformTx` per module it stores the
     `module_version` row (`origin: distribution`, no URL), its `module_version_file` rows and
     blobs, and enqueues `kn.config.module-versions.changed` when something changed; the same id
     and version with other digests fails the step, and a distribution version the seed no
     longer lists is withdrawn, never deleted. It then applies each package's platform content by
     the same rule (one `PlatformTx` per resource, provenance under the module's `package_key`,
     owner `module:<id>`): the `edge`, `identity` and `notify` setting definitions. Report: the
     loader's JSON lines with this step's name. Serve's startup task `module registry seed` waits
     until every seeded version is stored with equal digests.
   - `edge-routes` (spec p1/10 → Sources, Validation, Feed): in one `PlatformTx` that first
     takes `SHARE ROW EXCLUSIVE` on `edge_route` and `edge_route_version` (a concurrent
     `migrate` waits; readers do not), replaces each declared owner's set (`core`'s
     `metadata/system/routes.json`, each module's `routes.json`) with its file, runs
     `kn_routes::validate` on the whole resulting table, and when a route was created, updated
     or deleted bumps `edge_route_version` and enqueues `kn.config.edge-routes.changed` (record
     id: the version row, `version`: the new version). A refused table fails the step naming the
     route ids and commits nothing. A rerun with nothing changed writes and emits nothing.
     Report: one JSON line per changed route, then a summary with the version.
   - `edge-route-policies` (spec p1/10 → Route check): compiles the modules'
     `route-policies.cedar` strictly against the route-check schema (`kn_routes::policies`;
     refused: the step fails), then in one `PlatformTx` (`SHARE ROW EXCLUSIVE` on
     `edge_route_policy`) stores it with a new version and `kn.config.edge-route-policies.changed`
     when the text changed. Report: one summary line.
   - `reconcile-collection-tables` (spec p1/07 → Reconcile contract): for every tenant not
     `DECOMMISSIONED`, one `TenantTx` and one DDL session (lock timeout
     `metadata.ddl.lock-timeout-ms`), it creates what the definitions name and the database
     lacks (schema, table, system column, key (`ck_<t>_tenant` included, spec p2/12), RLS,
     policy, field column, reference, index), in
     that order, and reports a table or column no definition names as `ORPHANED` without
     dropping it. An object that differs from its definition (owner, type, nullability, default,
     key, index, policy) is `FAILED`: that tenant rolls back alone and the step fails. Its report
     is JSON lines on stdout, each with `"step"`; a second run creates nothing.
   - `check-reserved-collection-names` (spec p1/08 finding 22): for every tenant, one
     `TenantTx`, it reports each user collection whose name is reserved (a static `/api/`
     segment of the router, a kn-protocol `api-prefixes.yaml` segment, or a module prefix) as a
     JSON line (`step`, `tenantId`, `collection`, `problem`) and fails, so a release that reserves
     a new name cannot ship over a tenant's collection of that name.
   - `clear-unknown-icons` (kn-dev spec p8/14 C2): for every tenant not `DECOMMISSIONED`, one
     labelled `PlatformTx` with the tenant's export guard, it removes each stored icon name that
     is not of the icon set (R3) from every member a config type's schema marks `x-kn-icon`
     (routes, menus and their items, setup categories, hierarchy levels, collections, field and
     global picklist values): a top-level member becomes null, a nested one leaves its object.
     Each change is a pipeline write as `PlatformWriter::MIGRATE` (a version and a
     `ConfigChanged`); a package row the tenant had not changed keeps its provenance. Report: one
     JSON line per written row (`step`, `tenant`, `collection`, `id`, `action`). A rerun writes
     nothing.
   - `warn-tenants-on-edge-segments` (spec p1/06 C6): logs a warning naming each tenant whose
     slug equals a top-level path segment (`kn_core::tenancy::CoreSegments`: the core listener's
     route table, the edge route registry's declared routes, and the first segment of the issuer
     base's path when `migrate` reads a `KELTA_AUTH_ISSUER_URI` with one, spec p1/10 Q7). It
     fails only when the tenants cannot be read.
   - `warn-ui-routes-on-reserved-segments` (kn-dev spec p4/06 C9): for every tenant, one
     `TenantTx`, it logs a warning naming each `ui-routes` row whose first path segment is
     reserved (`core_model::ui_routes::RESERVED_FIRST_SEGMENTS`, which now holds `modules`): the
     edge or the shell owns that segment under the slug, so the page cannot be reached. It fails
     only when the rows cannot be read.
   - `warn-response-headers-without-module-profile` (kn-dev spec p4/06 C11): logs a warning when
     a stored `edge.response-headers` value has no `module` profile. A stored value replaces the
     seeded profiles whole, and a module route under an unknown profile falls back to `api`,
     whose `Content-Security-Policy` has no `sandbox`: the operator adds the profile.

## Component vocabulary (p2/09)

`metadata/system/collections/components.json` declares the tenant-scoped `component` table as
read-only config with natural key `key`, display field `displayName` and no read permission
beyond API access. Its descriptor rows come from kn-shell's generated catalog via kn-protocol,
installed as core-owned package records into each tenant. The 69-entry source cohort is Shell
`d134022e6140487fca7af391847c6bddaf534865`, copied through Protocol
`e3511a1eb69566307b9c6b769b6b923a4109d0bf`; it includes the formula editor and current field
control/value descriptors. The generic record API serves lists,
filters, sorting and detail; API writes are refused before the access/write stages.
`author_permission` (`0046`, nullable text, spec p2/41 R16) names the permission an author must
hold to place the component in a view (`core-authz::author`).
`surface` and `renderers` (`0112`, nullable text and jsonb array, kn-dev spec ops/ui-portability
R1, R2) say where the component runs (`runtime`, `authoring`) and which renderers draw it; the
setup-code and renderer checks read them (`core_views::portability`).

JSON fields reference fragments of the embedded `component.v1` contract. Generated config
schemas embed the complete descriptor contract and its referenced meta-schema; the validator,
graph walker and package checks share schema resolution. `core_model::components` validates
descriptors and component/action placements. Catalog pages are seeded under User interface.

P2/14 adds internal tenant table `authz_revision` (migration 0016), initialized in tenant
creation before package effects and for existing tenants during upgrade. The forced-RLS row
stores a JSON-safe nonnegative revision and last transaction id for once-per-transaction
bumping. Only the locked row UPDATE is the ordering authority; the transaction id never is.
The same transaction enqueues `authz-generations` through the ordinary outbox. This table has
no metadata collection or public record route.

P2/24 adds `permission.copies` (`jsonb`, qualified fields a permission's route serves as stored
copies) and `record_version.field_ids` (`jsonb`, attribute name to field id at write time, how
history follows a field's identity), in migration 0026. The migration refuses existing grants on a
collection with `fieldGrants: false`; migration 0040 does the same for `ui-slot-assignments`,
which joined that list after 0026 shipped.

### Data keys (migration 0312, kn-dev spec p10/18)

`data_key` (tenant table, forced RLS, one `ACTIVE` row per tenant and purpose), `platform_data_key`
(no tenant column; platform purposes) and `data_key_action` (append-only log of revoke, restore,
rotate, destroy and rewrap-keys with actor, outcome and reason). Wrapped key bytes never leave the
key directory (`protection/keys.rs` is the only module that names the tables); no read answer holds
them. States: `ACTIVE`, `DECRYPT_ONLY`, `REVOKED`, `DESTROYED`.
