# Spike (l): `varchar(36)` ids → native `uuid`

**Verdict: PASS (criterion), decision = fallback: keep `varchar(36)` at the cutover.** The cost
is now measured and defensible: about 95 s of cutover window on this host for a 7.1 GB
production-shaped database, a 58 s exclusive lock on `flow_step_log`, and 6.4 GB of WAL. That
cost is affordable. The benefit is not worth it at today's size: 2 % less disk, 31–47 %
smaller id indexes, and query latency within ±10 %, except one index join 29 % faster. The
risk is real: 14 columns hold non-UUID values, a non-UUID now raises an error instead of
returning no rows, every RLS policy needs a hand rewrite, and today's Java services cannot
bind a `String` to a `uuid` column, so a rollback to Java would need a reverse conversion.

**Production half (§11, 2026-11-01): the estimate holds.** The runs used copies of a production
clone with the production image, settings and storage class. Strategy A took 110–119 s, held a
54–62 s exclusive lock on `flow_step_log`, and wrote 5.1–5.4 GB of WAL. All five runs verified
clean. Production has two shapes the synthetic half lacked, and both broke the harness until
fixed: 6 cross-schema FKs from tenant tables to `public.platform_user`, and tables owned by an
application role. The scan found no non-UUID values beyond the known ones. The decision stays:
keep `varchar(36)`.

Re-run (about 35 minutes; starts `kn-spike-l-pg` and removes it at the end):

```bash
cd ~/GitHub/kn-dev/spikes/l-uuid-ids && ./run-all.sh
# KN_RUNS="A:1 B:1" (subset) / KN_SKIP_BENCH=1 / KN_KEEP=1 (keep the container) / KN_SKIP_GEN=1 (reuse template)
```

Outputs land in `results/`: `summary.md` (runs, locks, steps), `steps.tsv` (every step),
`bench.md`, `sizes-{before,after}.txt`, `explain-*.txt`, `verify-*.txt`, `shape.md`, `host.md`,
`vacuum.md`. Scratch files (pgbench logs, disk samples) go to `.work/` (git-ignored). The data
lives only in the container.

Stack: `pgvector/pgvector:pg15` (Postgres 15.19), pinned by digest in `scripts/pg-up.sh`. The
host's psql/pgbench 16.15 connect over TCP. No Rust code: this spike is SQL only, so there is no
`rust-toolchain.toml`.

**Host** (`results/host.md`): Ryzen 9 3950X (16 cores), 62 GiB, a single PCIe 4.0 NVMe under
ZFS, a shared host (load average 15–20 from other work). No replica and no WAL archive.
Production adds replicas and archiving, so WAL volume (§3) is the number to scale. Settings
used: `shared_buffers=4GB`, `maintenance_work_mem=1GB`, `max_wal_size=64GB`, `wal_level=replica`.

## 1. What was built

| Piece | What it does |
|---|---|
| `scripts/apply-schema.sh` | Applies the reference migrations with plain `psql`, in `sort -V` order. That is 62 worker files (V1 baseline + V162–V222) plus the 6 kelta-ai files. Each file runs in one transaction, and all applied cleanly. Flyway placeholders are not an issue: `${...}` appears only inside V169 email-template strings, and the reference sets `placeholder-replacement: false`. `scripts/extra-tables.sql` adds 4 prod tables that no migration creates. `module_async_task` is V223 on current main. `emf_migrations` has the `kelta_migrations` shape (assumed). The other two are the Flyway history tables. The result has the prod numbers exactly: 154 tables, 497 `varchar(36)` columns, 9 `uuid` columns, 219 FKs, 295 policies. |
| `scripts/gen-public.sql` | Generic, catalog-driven fill. Tables are filled in FK order. FK columns pick existing parent ids, and `tenant_id` always picks a real tenant. Enum CHECKs get their first literal; 9 overrides cover the rest. Payload columns get incompressible base64, so on-disk size matches prod (prod sizes are post-compression). Every prod row count is matched. One 80-row table (`mailbox_escalation`) is left empty because of a dedupe unique key. At the end it seeds the prod non-UUID values at the prod counts. |
| `scripts/gen-tenant.sql` | 10 schemas: 9 × 125 tables plus one of 130, which is 1,255 tables shaped like `CollectionTableDdl`: `id`/`created_by`/`updated_by`/`record_type_id` `VARCHAR(36)`. 260 LOOKUP FKs give exactly 5,280 `varchar(36)` columns. Row counts per table follow a Zipf curve. No RLS. |
| `scripts/lib.sql` | Plan, scan, id map, and the two strategies as procedures that commit after every step and log ms + WAL bytes per step (`spike.step_log`). |
| `run-all.sh` | Builds the template once. Each run clones it (`CREATE DATABASE … STRATEGY FILE_COPY`), converts `public` and then the tenant schemas, samples disk every 0.5 s, verifies, and benchmarks (first A run). |
| `scripts/verify.sql` | After every run, checks: 0 `varchar(36)` left; FK count equal and all validated; 295 policies; 146 tables with RLS on and forced; index count equal; row counts equal on all 1,409 tables; 17 system email templates; search trigger present. Then as a non-superuser role: a tenant sees only its own rows, sees the 17 shared system templates, and sees its child rows through the `EXISTS` policy. **All 5 runs: every check ok.** |

Synthetic vs prod (`results/shape.md`): `public` 6,628 MB vs 5,967 MB, with `flow_step_log`
5,906 MB vs 5,165 MB (14 % more, so the times lean high). Tenant schemas 342 MB vs 315 MB, with
735,481 vs 745,834 `varchar(36)` values. Synthetic indexes are freshly built (REINDEX before
every run). Prod's are 2–4× larger from random-insert bloat (`flow_step_log`: 344 MB in prod vs
76 MB here). A rewrite rebuilds them either way, so the time depends on rows, not on bloat.

## 2. What is converted

The plan is the FK closure, not just the `varchar(36)` columns. **538 columns in `public`:**

- the 497 `varchar(36)` columns;
- **35 `varchar(255)` / `varchar(320)` actor columns** that have an FK to `platform_user.id`. Once that key is `uuid`, those FKs cannot be recreated on text columns;
- **6 kelta-ai `tenant_id varchar(255)`** columns (their policies use the same expression).

The tenant schemas convert 5,280 columns.

- **Strategy A, in place.** The steps:
  1. Save, then drop, all 295 policies. Postgres refuses `ALTER … TYPE` on a column used in a policy, including policies on *other* tables (`EXISTS` child policies).
  2. Drop the 219 FKs that touch converted tables.
  3. Run one `ALTER TABLE … ALTER COLUMN … TYPE uuid USING …` per table, with all its columns, each in its own transaction. Columns with defaults get `DROP DEFAULT` / `SET DEFAULT` inside the same statement.
  4. Add the FKs back `NOT VALID`, then `VALIDATE` each one (variant "Aplain": plain `ADD`).
  5. Recreate the policies in a rewritten form (§6).
  6. Run `ANALYZE`.
- **Strategy B, copy and swap.** The steps:
  1. `CREATE TABLE kn_stage_<schema>.t (LIKE … INCLUDING DEFAULTS, CONSTRAINTS, STORAGE, COMPRESSION, GENERATED, IDENTITY, COMMENTS)`, then retype the empty copy.
  2. Copy with `INSERT … SELECT <USING expressions>`.
  3. Rebuild every index from `pg_get_indexdef`. PK and UNIQUE come back through `USING INDEX`.
  4. Swap each table in its own transaction: detach owned sequences, recreate triggers, copy grants and the table comment, `DROP TABLE` the old one, `SET SCHEMA` the new one, restore RLS enable/force, re-own the sequences.
  5. FKs, policies and `ANALYZE` as in A.

  The extra surface B must handle was found by failing runs: sequence ownership, a trigger,
  grants, and 15 table comments. B does not handle publications, replica identity, reloptions,
  statistics objects or column-level grants (none exist here).

## 3. Numbers per strategy and run

All times in seconds. WAL comes from the `pg_current_wal_lsn()` difference. Peak extra disk is
the most `pg_database_size` ever rose above the start. Template: 7,129 MB.

| Run | `public` s | tenant s | Total s | WAL `public` MB | WAL tenant MB | Peak extra disk MB | Longest exclusive lock |
|---|---|---|---|---|---|---|---|
| A-r1 | 76.7 | 18.7 | 95.4 | 5,906 | 466 | 5,835 | 57.9 s, `ALTER flow_step_log` |
| A-r2 | 76.0 | 18.6 | 94.6 | 5,907 | 466 | 5,838 | 57.0 s, `ALTER flow_step_log` |
| Aplain-r1 (plain `ADD FK`) | 76.6 | 19.0 | 95.6 | 5,906 | 466 | 5,815 | 57.7 s, `ALTER flow_step_log` |
| B-r1 | 79.9 | 39.6 | 119.5 | 5,920 | 567 | 6,502 | 10.7 ms swap (`ai_agent`); the copy itself needs the write freeze |
| B-r2 | 79.6 | 39.7 | 119.3 | 5,920 | 566 | 6,501 | 9.7 ms swap (`ai_agent`); the copy itself needs the write freeze |

Where the time goes (A-r1; B is the same shape):

| Step | `public` | Tenant schemas |
|---|---|---|
| Plan + preflight non-UUID scan (online-capable) | 6.1 s | 3.8 s |
| Drop policies + FKs | 0.09 s | 0.12 s |
| ALTER all tables | 67.5 s, of which `flow_step_log` 57.9 s and 5.3 GB WAL | 11.6 s over 1,255 tables; longest 0.14 s |
| FKs back `NOT VALID` + `VALIDATE` | 0.06 + 0.46 s; longest `VALIDATE` 0.11–0.14 s | 0.05 + 0.26 s |
| Plain `ADD FK` instead (Aplain) | 0.50 s; longest 0.11 s | 0.29 s |
| Recreate policies (rewritten) | 0.04 s | none |
| `ANALYZE` | 2.3 s | 2.8 s |
| `VACUUM (ANALYZE)` afterwards (`results/vacuum.md`) | 10.8 s on the 6 biggest tables, 6.9 s for the rest | included |

What the numbers say:

- **`flow_step_log` is the conversion.** Its 3 id columns change, but its 5.7 GB of TOAST
  payload is copied byte for byte. That one table is 76 % of the time and 83 % of the WAL. A
  retention purge before the cutover (V212 `flow_retention_days`) shrinks the cost almost in
  proportion.
- **The two runs agree within 1 %.** FK mode does not matter at this size. `NOT VALID` +
  `VALIDATE` and plain `ADD` both take 0.5 s in total.
- **B is not faster and needs more disk.** The old and new copies coexist until the swap:
  6.5 GB vs 5.8 GB. Per-table DDL makes the tenant phase twice as slow: 1,255 swaps × 7 ms.
  B's only advantages: the old table stays readable during the copy, and rollback before the
  swap is free. To move B's copy before the write freeze you need change capture (triggers per
  table, or append-only catch-up by `created_at` for the log tables). This spike did not
  build that.
- **Online vs window.** The preflight scan can run before the freeze; run it again inside the
  window. A's ALTER holds ACCESS EXCLUSIVE, so it belongs inside the window. A third strategy
  was not tested: add a `uuid` column, backfill in batches before the freeze (an UPDATE that
  leaves TOAST columns alone reuses their TOAST pointers), then swap columns in the window.
  It avoids copying TOAST, but it moves the id to the last column position, so converted
  databases would differ from fresh installs.
- **Scaling.** WAL is the portable number: 6.4 GB per conversion, which replicas must receive
  and the archive must store. Disk throughput here was about 100 MB/s of WAL-logged rewrite. On
  slower homelab disks with a synchronous replica, assume 3–5× the time, so about 5–8 minutes
  of window.

## 4. Benefit

Sizes, freshly built indexes on both sides (`results/sizes-*.txt`):

| Table | Heap MB before → after | Index MB before → after | Total MB before → after |
|---|---|---|---|
| `flow_step_log` | 128.0 → 93.8 (−27 %) | 76.0 → 50.9 (−33 %) | 5,906 → 5,845 (−1.0 %) |
| `flow_execution` | 7.3 → 5.1 | 2.2 → 1.5 | 303.2 → 300.1 (−1.0 %) |
| `record_version` | 56.5 → 48.4 | 15.0 → 7.8 (−48 %) | 114.9 → 99.5 (−13 %) |
| `setup_audit_trail` | 87.6 → 77.1 | 24.1 → 16.5 (−32 %) | 111.8 → 93.7 (−16 %) |
| `security_audit_log` | 21.4 → 16.3 | 14.5 → 10.4 (−28 %) | 36.0 → 26.7 (−26 %) |
| **`public` total** | 414 → 337 (−19 %) | 165 → 113 (−31 %) | 6,628 → 6,494 (**−2.0 %**) |
| **Tenant schemas** | 262 → 262 (rows ~1.1 KB, still 7 per page) | 30 → 25 | 342 → 297 (−13 %) |

Primary keys: `flow_step_log_pkey` 30.5 → 16.3 MB and `setup_audit_trail_pkey` 9.5 → 5.1 MB
(−47 %). Composite indexes on `(tenant_id, created_at)` gain little here because synthetic
timestamps take their `now()` default, so their keys deduplicate. Prod's would gain more.

Latency (`results/bench.md`): one client, warm cache, 200 warm-up + 2,000 measured transactions,
pgbench to the container IP. Values in µs.

| Query | Before p50 / p99 | After + VACUUM p50 / p99 |
|---|---|---|
| PK lookup `flow_execution` | 88 / 133 | 83 / 121 |
| PK lookup `flow_step_log` | 103 / 600 | 98 / 246 |
| Join `flow_execution ⋈ flow_step_log` for one flow (3,147 rows, index-only) | 825 / 962 | **583 / 679 (−29 %)** |
| Join `setup_audit_trail ⋈ platform_user` (tenant page, 50 rows) | 242 / 269 | 234 / 270 |
| `tenant_id` page, explicit predicate | 138 / 158 | 145 / 168 |

- **A rewrite empties the visibility map.** Right after the ALTER (ANALYZE only), the
  index-only join did 3,147 heap fetches and took **2,076 µs**, worse than before. The cutover
  must `VACUUM`, not only `ANALYZE` (17.7 s here).
- Apart from the join, the gain is lost in the round trip. At this scale `uuid` buys disk and
  cache, not latency.

## 5. Columns that need special handling

`spike.scan_nonuuid` found the same 14 columns as the prod scan, at the prod counts. The global
id map is applied to every converted column, FK or not, so references stay consistent
(`results/verify-*.txt`).

| # | Column(s) | Today | Proposed mapping (what the spike did) |
|---|---|---|---|
| 1 | `tenant.id`, `platform_user.tenant_id`, `email_template.tenant_id` (17) | `'system'` | Nil UUID `00000000-0000-0000-0000-000000000000`. `TenantId::parse` refuses nil, so C19 holds. The `email_template.system_rows_read` policy literal `'system'` must become the nil UUID, or the 17 shared templates disappear. |
| 2 | `platform_user.id`, `email_template.created_by` (18) and every actor column that holds it | `'system'` | Nil UUID. Code writes `"system"` as a user id in about 20 places (`RecordVersionHook.java:46`, `FieldHistoryHook.java:41`, `FlowExecutionController.java:428`, `EmailTemplatesController.java:92`, `ModuleController.java:176…`). |
| 3 | `record_tombstone.tenant_id` (355) | `'default'`, the system tenant's *slug* | `00000000-0000-0000-0000-000000000001`. This is a bug upstream: some writer stores a slug where an id belongs. |
| 4 | `user_group.id` (2) and `group_membership.group_id` | `00000000-0000-0000-0000-00000000-000`-shaped, 36 characters, not hex. V45 built them as `'00000000-0000-0000-0000-' ‖ LPAD(SUBSTRING(t.id,1,12),12,'0')` for each tenant. | Re-key to `md5('kn-rekey:' ‖ old)::uuid`. This is deterministic, so every environment gets the same new id. No code refers to them by id. |
| 5 | `oidc_provider.id` (1, a 9-character slug), `setup_audit_trail.entity_id` (1) | slug | **Do not re-key.** The id is part of the Spring registration id `{tenantId}:{providerId}` and of the redirect/ACS URLs registered at the external IdP (`DynamicClientRegistrationRepository.java:87-96,196`, `DynamicRelyingPartyRegistrationRepository.java:75,123`). The spike re-keyed it to measure; a real conversion keeps provider ids as text or adds a `registration_key`. |
| 6 | `analytics_event.member_id` (19), `credential.created_by` / `updated_by` (3 + 3), `flow_version.created_by` (2), `bulk_job.created_by` (1) | free-text actors: emails, client ids, raw `X-User-Id` | NULL when the column is nullable. Nil UUID when it is `NOT NULL` (`bulk_job.created_by` broke the first run). The original strings go to `kn_legacy_id_value(table_name, column_name, row_id, old_value)`: 28 rows. |
| 7 | 35 `created_by` / `updated_by` `varchar(255)`/`(320)` columns with FKs to `platform_user.id` (on `collection`, `field`, `profile`, `page_layout`, `note`, …) | user ids (FK-checked) | Convert with the closure. Prod never scanned them, but the FK restricts them to `platform_user.id` values. |
| 8 | 6 kelta-ai `tenant_id varchar(255)` | tenant ids, not scanned in prod | Convert; scan first. |
| 9 | 10 defaults `(gen_random_uuid())::text`, plus `kelta_migrations.tenant_id` / `emf_migrations.tenant_id` with default `NULLIF(current_setting(...), '')` | text defaults | Rewrite to `gen_random_uuid()` and `(…)::uuid`. The second form now throws on a non-UUID binding at INSERT. |
| 10 | `profile_custom_rules.collection_id` | can hold a collection *name* (`RecordRuleIndex.java:89-105`); 0 rows in prod | Code change or keep as text. |
| 11 | Columns that code fills with non-UUIDs and prod happens not to hold today | `approval_instance` (the UI posts `collectionId` = name, `userId: 'system'`, `processId: ''`, `RecordActionsBar.tsx:97-101`); user-collection `created_by` (the resolver falls back to the raw header, an email for JWT logins, `RecordWritePipeline.java:108-109,237-251`) | After a conversion these writes fail with `22P02`. Today they succeed. |

## 6. RLS policies and index use

Postgres rewrites a recreated policy's text against the new column type. Today's
`(tenant_id)::text = …` becomes `uuid → text` (a function call) and no longer matches a `uuid`
index. The child policies' `(p.id)::text = (x.parent_id)::text` stops using the parent's PK.
The rewrite that keeps index use (`spike.rewrite_policy_expr`):

```sql
tenant_id = (COALESCE((SELECT kelta_pinned_tenant()), NULLIF(current_setting('app.current_tenant_id', true), '')))::uuid
-- child policies: p.id = flow_step_log.execution_id     (casts dropped)
-- email_template.system_rows_read: tenant_id = '00000000-0000-0000-0000-000000000000'::uuid
```

RLS-only queries (no explicit `tenant_id` predicate), run as a non-superuser role, p50 µs:

| Policy shape | Page of 50 from `setup_audit_trail` | Steps of one execution (`EXISTS` child policy) |
|---|---|---|
| Today, varchar: `tenant_isolation` OR `admin_bypass` | **36,314** (parallel seq scan) | 500 |
| kn-db target (C2: no `admin_bypass`), varchar | 285 (index) | 428 |
| uuid, today's text kept, with `admin_bypass` | 50,776 | 12,515 (seq scan of `flow_execution`) |
| uuid, today's text kept, no `admin_bypass` | **42,881** (cast defeats the index) | **8,881** |
| uuid, rewritten, with `admin_bypass` | 54,840 | 444 |
| uuid, rewritten, no `admin_bypass` | **304** (index) | 424 |

What the table says:

- **Unrelated to the id type: today's two permissive policies cannot use any index.** The
  OR with `admin_bypass` forces a seq scan; on varchar it takes 36 ms. This confirms spike a
  (explicit predicate, C6) and C2 (drop `admin_bypass`).
- On varchar the cast is free (`varchar → text` is binary-coercible), so the single policy is
  indexable as written.
- On uuid, the text must change. The new text has a new failure mode: a binding that is not
  a UUID now raises `22P02` instead of reading 0 rows (checked in `verify.sql`). That is fail
  closed, but every caller must expect it.

## 7. Code impact for Kelta Next

- **What `uuid` columns would give the Rust code:**
  - sqlx binds `uuid::Uuid` with no conversion;
  - 16-byte keys;
  - the database itself rejects malformed ids.

  Kelta Next gets the type safety either way. An `Id<T>(Uuid)` newtype can implement
  sqlx `Encode`/`Decode` as `TEXT`, with canonical lower-case `Display` (spike a's `TenantId`
  already formats that way). JSON:API ids are strings on the wire in both cases.
- **On `varchar(36)`, never bind a bare `Uuid`.** sqlx sends it as type `uuid`, and
  `varchar = uuid` fails with 42883. The newtype must encode as text.
- **Today's Java binds every id as `String`:** about 870 `JdbcTemplate` calls, 0 `setObject`.
  With `uuid` columns each of them fails (`uuid = character varying`), unless the JDBC URL sets
  `stringtype=unspecified` or every placeholder gets `::uuid`. So no reference service can
  run against a converted database. That rules out a strangler period and rules out rollback
  to Java without a reverse conversion of the same cost.
- **Id-vs-text comparisons that would change:**
  - all 295 policies; `kelta_pinned_tenant()` returns text (`V201:22-27`);
  - `tenant_db_role.tenant_id` (FK to `tenant`);
  - `current_setting('app.current_tenant_id')` is text by nature, so it needs the
    `NULLIF(…)::uuid` form;
  - `RecordRuleIndex.java:89` (`CAST(c.id AS VARCHAR(36)) = pcr.collection_id`).
- **Searched and found clean:** `search_index` (`record_id` / `collection_id` always ids),
  `setup_audit_trail.entity_id` (ids, except the one OIDC slug), and `security_audit_log.target_id`
  (user id).
- **Non-UUID request ids.** `DynamicCollectionRouter.java:288-291` passes non-UUID path ids
  to SQL on purpose (it falls back to a display-field lookup). PATCH, DELETE and the nested
  routes do no check at all. On `uuid` these become `22P02` errors, so Kelta Next validates the
  id shape before SQL in either case.

## 8. Risks

1. **Hidden non-UUIDs in production.** Every unexpected value aborts its table's ALTER. That
   fails closed (a whole-table rollback), but it stops the cutover. The prod scan covered only
   `varchar(36)`. The 35 actor FK columns and the 6 kelta-ai `tenant_id` columns were never scanned.
   **Retired for today's data (§11):** the clone conversion scanned every converted column and
   found only the known values.
2. **Writes that work today start failing** (§5 #10–11). They are invisible in today's data,
   because nothing such has been written yet.
3. **Policy rewrite by text substitution.** The 4 shapes here are covered (pinned, unpinned,
   child `EXISTS`, the system-row literal). A missed shape fails silently into a seq scan
   (§6, 20–140× slower) or into hidden rows (system templates). A catalog test must assert
   that no policy casts a `uuid` column to text.
4. **Lock and WAL at the prod scale.** 58 s ACCESS EXCLUSIVE on `flow_step_log` here. 6.4 GB
   of WAL must reach the replicas before the window can close.
5. **OIDC/SAML provider ids.** Re-keying breaks federated login (§5 #5).
6. **This host.** Midway through the spike, `docker exec` hung host-wide: systemd was in D
   state and kernel workers were stuck in `cgroup_destroy`. Every script was moved to host
   psql over TCP. The numbers were taken under load average 15–20 from other work, so treat
   them as ±20 %. At the end, **`docker rm -f kn-spike-l-pg` failed** ("did not receive an exit
   event"). Postgres inside it is stopped, but the container and its data layer (about 7 GB)
   are still there, waiting for the host to recover. Remove it once `docker rm -f` works.

## 9. Spec decisions (kn-db slice, Phase 7 migrator)

1. **Keep `varchar(36)` for every id column at the in-place cutover** (closes kn-db Q12).
   `0001` copies the reference id types unchanged.
2. Rust ids are `Id<T>(uuid::Uuid)` newtypes whose sqlx `Encode`/`Decode` is `TEXT`
   (canonical lower case). Binding a bare `Uuid` to an id column is a compile-time or CI
   error (`varchar = uuid` fails at run time).
3. The 14 columns with known non-UUIDs (§5 #1–6), plus `profile_custom_rules.collection_id`,
   decode into a tolerant type (`ActorRef { User(Id), System, Legacy(String) }` / `RawId`),
   never `Id<T>`. Decoding `'system'` into `Id<T>` must not panic a request.
4. Kelta Next validates path, filter and reference ids as canonical UUIDs before SQL. A
   non-UUID gets 404 (path) or 400 (filter), never a SQL error. The display-field fallback
   stays explicit.
5. New writes put only canonical UUIDs into id columns. Actor columns get a resolved user id
   or the `'system'` user id, never an email or a client id. Fix upstream too:
   `X-User-Id` = email (`HeaderTransformationFilter.java:91-93`) and the resolver's raw-input
   fallback (`JdbcUserIdResolver.java:72`).
6. The C2 single tenant policy stays in today's text form on varchar: `(tenant_id)::text = …`
   is indexable there (285 µs vs 36 ms OR-ed). The explicit predicate rule (C6) stays mandatory.
7. The Phase 7 migrator runs the preflight non-UUID scan over **every** id-bearing column
   (FK closure + `tenant_id` of any width) and reports it, even though nothing converts. Cost
   here: 6 s for `public`, 3.7 s for tenant schemas. The report is the input to decision 3 and
   to any later conversion.
8. Fix the upstream data bugs regardless: the `record_tombstone.tenant_id = 'default'` writer,
   name-or-id in `profile_custom_rules.collection_id`, the approval UI posting names into id
   fields.
9. If a later migration converts to `uuid` (after Java is gone), use this recipe:
   - Strategy A, one transaction per table.
   - Purge `flow_step_log` by retention first.
   - Convert the full FK closure, plus `tenant_id` of every width.
   - Map ids through one global id map: `'system'` → nil, `'default'` → `…0001`, hand-seeded
     ids → `md5` re-key. Provider ids stay text.
   - Send unresolvable actors to NULL or nil, with the originals kept in `kn_legacy_id_value`.
   - Rewrite the policies (§6), guarded by a catalog test.
   - Add FKs `NOT VALID` + `VALIDATE`.
   - Finish with `VACUUM (ANALYZE)`, which is mandatory because the visibility map resets.
   - Budget, on this host: about 95 s + 18 s VACUUM per 7 GB with a 5.9 GB TOAST share;
     6.4 GB of WAL; peak extra disk = the largest table. On production storage (§11): about
     115 s per 6.5 GB, 5.2 GB of WAL, and peak extra disk = the largest table's *live* size.
   - Find FKs by catalog, not by schema: drop every FK that points into the converted scope
     from another schema, and recreate it after its referencing side converts (§11: 6 tenant →
     `platform_user` FKs). A copy-and-swap strategy must also copy the table owner.
10. Revisit `uuid` when id-heavy, TOAST-light tables grow by about 10×. Index savings (31–47 %)
    then matter for cache. The conversion cost tracks bytes rewritten, mostly TOAST, not the
    number of ids.

## 10. Not done

- Strategy B with change capture (copy before the freeze) and the add-column/backfill strategy
  were not built. Both are only needed if a conversion must fit a shorter window.
- No replica or WAL archive was in the path, so WAL shipping time is not measured.
- Prod index bloat was not reproduced; indexes were rebuilt on both sides. (§11 runs on
  production's own bloat.)
- `mailbox_escalation` (80 rows in prod) stayed empty because of its dedupe key. That has no
  effect on the cost.

## 11. Production half (prod clone, 2026-11-01)

**Verdict: the synthetic estimate holds.** Compared with the synthetic half, time is 15–26 %
higher, the lock is the same within ±7 %, and WAL is 15–20 % lower. Every `verify.sql` check
passed on all 5 runs. The decision stays: keep `varchar(36)`.

Setup:

- **Clone.** A CNPG cluster restored from the shared cluster's Barman backups (homelab-argo
  `kelta-next/`, whose README also records the restore drill). It uses the production image
  (Postgres 18.6), production settings, 8 Gi with `shared_buffers` 4 GB, and
  `microk8s-hostpath` storage on a cluster node. It has no replica.
- **Source copy.** `scripts/run-clone.sh` prepares one `FILE_COPY` of the control-plane
  database. It renames the tenant schemas `tn_001…` and installs the harness. It runs no REINDEX
  or VACUUM, so production's bloat stays. Each run converts a fresh `FILE_COPY` of that source.
- **Data handling.** The outputs name real tables, so they stay in `prod/` (git-ignored). Only
  aggregates are copied here. The data never left the cluster and worker-01.
- **Load.** Spikes b, c and k queried the same clone during these runs (2–4 concurrent active
  backends). That is part of the ±10 % spread between runs.

Re-run (the clone and a port-forward must be up; see homelab-argo `kelta-next/README.md`):

```bash
# once: psql -c "CREATE DATABASE kn_l_src TEMPLATE emf_control_plane STRATEGY FILE_COPY"
KN_CLONE_ENV=<file exporting PGHOST/PGPORT/PGUSER/PGPASSWORD of the clone superuser> \
  KN_SRC=kn_l_src ./scripts/run-clone.sh          # KN_RUNS="A:1" / KN_APPEND=1
KN_WORK=prod/.work ./scripts/summarize.sh > prod/summary.md
```

### Shape

| | Prod clone | Synthetic (§1) |
|---|---|---|
| Database | 6,450 MB | 7,129 MB |
| `public`: tables / `varchar(36)` columns / converted columns (FK closure) | 153 / 495 / 536 | 154 / 497 / 538 |
| `flow_step_log`: total / heap / TOAST / indexes | 5,228 / 648 / 4,235 / 344 MB | 5,906 / 128 / — / 76 MB |
| `public` indexes | 552 MB | 165 MB |
| Non-public schemas with tables / their tables / converted columns | 27 / 1,255 / 5,281 | 10 / 1,255 / 5,280 |
| FKs / policies / tables with forced RLS / indexes | 490 / 293 / 145 / 1,970 | 479 / 295 / 146 / 1,797 |
| **Cross-schema FKs** (tenant schema → `public.platform_user.id`) | **6** | 0 |
| Table owner | one application role, not the migrating superuser | the superuser |
| Data checksums | on (Postgres 18 default) | off (Postgres 15 default) |
| `max_wal_size` / `wal_level` | 4 GB / `logical` | 64 GB / `replica` |

### Numbers

All times in seconds. Same method as §3.

| Run | `public` s | tenant s | Total s | WAL `public` MB | WAL tenant MB | Peak extra disk MB | Longest exclusive lock |
|---|---|---|---|---|---|---|---|
| A-r1 | 92.8 | 26.6 | 119.4 | 4,882 | 320 | 3,486 | 61.6 s, `ALTER flow_step_log` |
| A-r2 | 83.6 | 26.0 | 109.6 | 5,116 | 317 | 3,486 | 54.3 s, `ALTER flow_step_log` |
| Aplain-r1 | 86.5 | 25.7 | 112.2 | 4,779 | 321 | 3,478 | 56.2 s, `ALTER flow_step_log` |
| B-r1 | 99.8 | 57.2 | 157.0 | 5,554 | 1,017 | 3,867 | 41.5 ms swap; the copy needs the write freeze |
| B-r2 | 86.3 | 48.0 | 134.3 | 4,475 | 606 | 3,866 | 40.5 ms swap; the copy needs the write freeze |
| *Synthetic A (§3)* | *76–77* | *19* | *95* | *5,906* | *466* | *5,835* | *57–58 s* |

Where the time goes in A (A-r1 and A-r2):

| Step | `public` | Tenant schemas |
|---|---|---|
| Plan + preflight non-UUID scan | 9.6–10.0 s (synthetic 6.1 s) | 9.0–9.2 s (synthetic 3.8 s) |
| ALTER all tables | 66–75 s, of which `flow_step_log` 54–62 s and 3.3–3.5 GB WAL | 13.9–14.3 s; longest table 1.6–1.7 s |
| FKs back `NOT VALID` + `VALIDATE` | 0.08 + 2.0–2.3 s; longest `VALIDATE` 1.4–1.5 s (`flow_step_log`), 0.6–0.7 GB WAL | 0.08 + 0.23 s |
| Plain `ADD FK` instead (Aplain) | 2.2 s; longest 1.5 s | 0.3 s |
| Recreate policies (rewritten) | 0.3–1.1 s | none |
| `ANALYZE` | 3.9–4.8 s | 2.3 s |

### What production changes

1. **Cross-schema FKs.** Six tenant-schema reference fields carry an FK to
   `public.platform_user.id`. The synthetic shape had none. The harness converted `public` with
   those FKs still in place, and the first run failed: "foreign key constraint … cannot be
   implemented … character varying and uuid". A conversion that goes schema by schema must drop
   every FK that points into its scope from another schema. It recreates each one after its
   referencing side converts. `lib.sql` now does that (`spike.saved_xfk`). The Phase 7
   migrator's preflight must find these FKs from the catalog, not by schema.
2. **Table owner.** Every production table belongs to one application role, not to the
   migrating superuser. B's staging copy was owned by the superuser, so the swap failed
   ("sequence must have same owner as table it is linked to"). B now copies the owner. That adds
   to B's extra surface (§2).
3. **Bloat.** A rewrite rebuilds every table and index from live rows. The database shrank from
   6,450 MB to about 4,360 MB: −32 % with A, −34 % with B. The synthetic half shrank by 2 %. This
   gain comes from the rewrite, not from `uuid`: `VACUUM FULL` or `pg_repack` give the same
   without a type change. Bloat also explains the peak extra disk. It was 3.5 GB, the live size
   of `flow_step_log`, not its 5.2 GB on disk.
4. **Data checksums.** With checksums on, the first read after A's rewrite sets hint bits and
   logs full-page images. So the public `VALIDATE` wrote 0.6–0.7 GB of WAL and took 2 s. After
   B it wrote none and took 0.4 s. B's index build probably set the hint bits already, inside
   "copy + indexes". Either way the totals are small.
5. **Non-UUID inventory confirmed.** The plan scans every converted column. That includes the 35
   actor FK columns and the 6 kelta-ai `tenant_id` columns, which the production scan never
   covered (§8 risk 1). The scan found the same 5 id-map entries (§5 #1–5) and the same 28
   legacy actor values (§5 #6) as the synthetic seed, and every ALTER succeeded. Today's
   production data holds no other non-UUIDs. The migrator must still scan again at the cutover.
6. **Time.** A took 110–119 s against 95 s synthetic. The tenant phase is 40 % slower (26 s
   against 19 s) on the same 1,255 tables, which are spread over 27 schemas instead of 10. The
   clone's storage is slower and other spikes were running; this spike did not separate those
   causes. The `flow_step_log` lock (54–62 s against 58 s) comes from a smaller table that has
   5× the heap. Production adds replicas and a WAL archive, which this clone did not have. The
   5.1–5.4 GB of WAL must reach them before the window can close (§8 risk 4).

Not measured on the clone: `VACUUM (ANALYZE)` after the conversion, the latency benchmark
(§4, §6), and WAL shipping to replicas.
