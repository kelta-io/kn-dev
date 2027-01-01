# 5. Security section and defect list, re-verified on main

Read: `origin/main` at `5700f045f` (2027-01-01). Nothing was built or run. Every verdict below comes from opening the
file on main today. "Unchanged" means `git diff 9f2b65e48 HEAD -- <path>` is empty. Line counts are non-test / test,
split at the inline `#[cfg(test)] mod`. Paths are relative to the repo root; `KC` = `kn-core/crates/kn-core/src`,
`AZ` = `kn-core/crates/core-authz/src`.

**Short answer.** All six security items and all seven defects are still true. None was fixed by the eleven commits.
Two changed in detail: D1 got wider (reporting added more stored content that only the erasure path forgets), and
S4's counts grew by 24 operations. Reporting did **not** add a third permission engine or a second row/field
enforcement path: it reused the gate, `ReadScope`, `sharing`, the share rules and the acting identity. What it did
add is repetition inside reporting: five private sealed stores with the same access check, and one "who keeps this
report" rule written four times.

---

## Part A. Verdicts

### Security (plan §3)

| # | Verdict | Where on main today | Measure today |
|---|---|---|---|
| S1 | **STILL TRUE**, unchanged | `AZ/compiler.rs:415` `grants_action` (the `writableBy` refusal is `:438`); `AZ/access.rs:203` `allowed` has no such rule. Header `compiler.rs:4-5` still says `access::allowed` "is solely the unit-test oracle" | `access.rs` 536 / 204. 14 production `access::load` call sites, same as at `9f2b65e48`: `api.rs:681,1339`, `safe_mode.rs:157`, `config_api.rs:172`, `config_plan.rs:1915,2108,2202,3190`, `config_export.rs:492`, `package_apply.rs:572`, `collections.rs:776`, `agent_views.rs:332`, `core-modules/src/connected_apps.rs:204,257`; plus `allowed` at `core-modules/src/installs/api.rs:1021`. Reporting added no caller. Estimate −500 to −650 stands |
| S2 | **STILL TRUE**, unchanged | `AZ/compiler.rs` (1,426 / 813). `field_allowed` (`:1169`) is called only from `AZ/field_access/tests.rs:348,353`. `cedar_policy` is imported by six files only: `compiler.rs`, `tenant_edge.rs`, edge `tenant_policies.rs` and `authz.rs`, `kn-routes/src/lib.rs` and `policies.rs`. `core.authz.custom-rules` is still `phase: null` (`inventory/features.yaml:1352-1358`) | By function ranges in `compiler.rs` (schema and helpers `253-410`, policies `568-748`, entity building in `compile` `751-988`, entities and request `1007-1170`, `field_allowed`, `evaluate`): about **820 to 950** Cedar-only lines. The plan's −900 to −1,200 is reachable only at its low end from this file; say **−800 to −950**, +250 |
| S3 | **STILL TRUE**, unchanged (`kn-edge/` has no diff) | `kn-edge/crates/kn-edge-core/src/tenant_policies.rs` `decide` `:1044`, Rust `API_ACCESS` test `:1088`; principal cache holds `system_permissions` (`principal.rs:103`); platform set is 5 rules in 34 lines (`kn-protocol/modules/kn-edge/package/route-policies.cedar`) | `tenant_policies.rs` 1,257 / 1,150; `authz.rs` 426 / 460; `AZ/tenant_edge.rs` 179 / 276; `kn-routes/src/policies.rs` 47 / 49. Estimate stands |
| S4 | **STILL TRUE, counts grew** | `kn-protocol/openapi/**`: `x-kn-caller` 492 (was 468), `x-kn-tree` 526 (502), `x-kn-agent` 487 (463), `x-kn-app-surface` 29, `x-kn-jsonapi` 44 (43). Code lists: `AZ/delegated.rs:42` `COMPUTE_ONLY` (13, unchanged), `AZ/agent_tier.rs:89` `PLAN_ROUTES` (+3 for report schedules) | See B3. Scripts unchanged at 1,706 lines. The saving estimate stands; the "one tag" wording needs a caveat (B3) |
| S5 | **STILL TRUE**; reporting followed it | `sharing` is declared by one collection, `reports` (`kn-core/metadata/system/collections/reports.json:15`). `core.authz.record-shares` and `core.authz.groups` are still `phase: null` (`features.yaml:1306-1312, 1515-1521`). `MANAGE_GROUPS` and `MANAGE_SHARING` still appear only in the seed and two test files | `AZ/sharing.rs` 405 / 56 (+46 for `Person` and `opens`, `:78-99`) |
| S6 | **STILL TRUE**, unchanged | `AZ/snapshot.rs:135` `follower_lost` closes every tenant; `AZ/records.rs:294-310` `converged` → `loader::head` (`AZ/loader.rs:121-127`) and `AZ/caller.rs:232` read `authz_revision` on every request | `snapshot.rs` 507 / 377. Estimate stands |

### Defects (plan §4)

| # | Verdict | Where on main today |
|---|---|---|
| D1 | **STILL TRUE, and wider** (finding 1) | `KC/erasure_jobs.rs:226-320` (redacts audit rows `:283`, tombstone `:290`, `forget_results` `:303`); `KC/org_lifecycle/purge.rs:876-948` (own `PERSONAL` at `:1123`; no redaction, no tombstone, no `forget_results`; the file does not contain the word "report"); `KC/internal/portal_signups.rs:291-327` (clears email and names only, not `username` or `phone`) |
| D2 | **STILL TRUE**, unchanged | `KC/llm/retention.rs:16` `BATCH = 500`, one `DELETE … LIMIT` per table per run (`:44-70`); schedule `46 4 * * *` (`kn-core/metadata/system/records/scheduled-jobs.json:240-249`). `remaining` is reported and nothing reads it |
| D3 | **STILL TRUE**, unchanged | `KC/calculations/retention.rs` `BATCH = 200`; `KC/calculations/store.rs:896-913`: `ORDER BY finished_at LIMIT 200`, and a run with result records that is not `VERIFY` is counted `left` and stays first. Daily at `41 4 * * *` |
| D4 | **STILL TRUE**, unchanged | Three `DELETE`s on `identity.claim_link` in `kn-identity/crates/kn-identity/src`: `store/sql.rs:736-764` (`PASSWORD_RESET`, `EMAIL_VERIFICATION`), `magic_link/store.rs:141-172` (`MAGIC_LINK`, `PORTAL_INVITE`, `PORTAL_SIGNUP`), `store/sql/erase.rs:119` (user erasure). Nothing covers `FIRST_PASSWORD` or `ADMIN_RESET` (`migrations/0003_claim_delivery.sql:21-22`) |
| D5 | **STILL TRUE; word it more exactly** | `KC/connectors/receiver.rs:206-226`: size cap and media type, then the body is read (`:217`), then the registry lookup (`:222`) and signature headers. `KC/webhooks.rs:558-583`: headers parsed, per-tenant slot taken (`:571`), then the body. The connector file has no permit or slot at all. The read is **not unbounded**: it is capped by `connectors…max-body-bytes` (default 262,144) and core has a process body limit (`kn-sdk-rust/crates/kn-service/src/body_limit.rs:35`, wired at `KC/lib.rs:1456`). So the defect is order and the missing per-tenant slot, not size |
| D6 | **STILL TRUE, still "in part"** (read, not run) | `kn-apple/Sources/KeltaKit/Wire/WorkspaceManifest.swift:256-283` `routeOpens` handles `kn.record-detail` and `detail.page` only. The shell applies `form.page` (`kn-shell/src/pages/blocks.tsx:169`, `slots/slots.tsx:255`). File unchanged |
| D7 | **STILL TRUE**, unchanged | `kn-core/crates/core-flows/src/interpret.rs:560` (`a.as_f64() == b.as_f64()`) and `:572` (`partial_cmp`). The alert condition reporting added uses `rust_decimal` (`core-reporting/src/condition.rs:5,227,253`), so reporting did not repeat this |

---

## Part B. What reporting added to the security surface

### B1. Did reporting add a third place that decides permissions? No.

Every separate decision function on main, and what reporting did to it:

| Question | Function | Reporting |
|---|---|---|
| May this profile do this on this collection | `AZ/compiler.rs:415` `grants_action`, behind the bundle | unchanged |
| Same question, second copy (S1) | `AZ/access.rs:203` `allowed` | unchanged; no new caller |
| Same, with no bundle wired | `AZ/records.rs:1969` `CollectionPermission` (`KC/wiring.rs:223`) | unchanged |
| Does the caller hold system permission X | `AZ/records.rs:1220` `permission_result` → `delegated::holds` over the bundle | **reused** by every report check: `CREATE_`, `SHARE_`, `PUBLISH_`, `MANAGE_`, `EXPORT_REPORTS`, `SEND_REPORT_COPIES`, `EXPORT_RECORDS` (`KC/reports.rs:360`, `reports/files.rs:144-146`, `reports/schedules.rs:142-143`, `reports/schedules/api.rs:321-327`) |
| Route check at the edge | Cedar, platform and tenant sets (S3) | unchanged; 24 more routes in the generated tables |
| Which rows of a shared collection | `AZ/sharing.rs:60` `reach`, `:274` `judge` | **extended**: `Person` and `opens` (`:78-99`) ask the same rule for someone who is not the caller |
| Which rows and fields of a collection | the gate's read decision → `core_query::ReadScope` | **reused** (B4) |
| May a flow read this collection | `spec.flow_access.reads()` | **reused** (`KC/reports/report_tools.rs:258`, with `record_tools::run_identity_for_documents` at `:172`) |
| May this person be named as a grantee | `KC/reports/rules.rs:459` `may_name` | **reused** for schedule recipients (`reports/schedules/recipients.rs:83-103`) |
| Act as another person at their node | `KC/calculations/acting.rs:41` `acting_at` → `bound_run_identity` | **reused** by files, deliveries and kn-notify's read (`reports/files.rs:638`, `schedules/reading.rs:176`, `schedules/opening.rs:67`, `schedules/files.rs:198`) |
| Who keeps a report whatever it names | `KC/reports/extension.rs:84-89` `keeps` | **repeated** three more times (finding 3) |
| Is this stored result still this person's to read | `KC/reports/runs.rs:690` `fingerprint` (one function) | compared at **five** separate sites (finding 2) |

Module-supplied reports (`core-modules/src/package_reports.rs`, 151 lines; `KC/reports/packaged.rs`, 234) go through
the package plan and are checked "as the person who installs"; they are stored as ownerless workspace reports, so
the existing `sharing` rule decides who opens them. No new decision. The stop link in a mail reuses kn-notify's
unsubscribe sealer with a second version and AAD (`kn-notify/crates/kn-notify/src/unsubscribe/token.rs`, `seal_stop`).

### B2. "Who can see this" models on main

| # | Model | Stores | Used by | Could one grant model serve? |
|---|---|---|---|---|
| 1 | Owner plus shares (`sharing`) | `report_share`: user, profile or node (`include_below`), level `open` or `edit` (`migrations/0449_reports.sql:44-66`) | `reports` only | This is the model to keep and widen (S5) |
| 2 | Personal rows (`personalField`) | an owner column on the row | 8 system collections: `list-views`, `ui-menus`, `setting-values`, `notifications`, two notification tables, `report-runs`, `report-shares` | Yes: a personal row is model 1 with no shares. Old finding, still valid |
| 3 | Own rows in plain tables, by hand | `user_id` or `owner_id` predicate in each statement | `report_file`, `report_draft`, `report_summary`, `report_schedule`, `report_schedule_run`, `report_delivery`, `report_version`, subscriptions | Partly. See finding 2 and "keep apart" |
| 4 | Schedule recipients | `report_schedule_recipient`: user, profile, node (`include_below`), address, chat (`0453_report_schedules.sql:44-63`) | p11/06 | Same grantee vocabulary and same CHECKs as model 1, plus two outside kinds. It reuses `may_name` and `opens`. A shared grantee column set or type would remove the copy; low value alone |
| 5 | Assignment by profile | `ui-slot-assignments.profile` | pages, tabs, form pages | Different question (which layout), not access |
| 6 | Gate by permission name | `ui-views.requiredPermission`, `ui-routes.permissions`, `document-templates.permission` | views, routes, templates | Different question (feature gate); keep |
| 7 | Read as its record is read | `KC/documents/access.rs` (record read + every field and record the document used) | documents, form documents; kn-files parents | Keep apart: shared by every reader of the record |
| 8 | Home placement | own setting `ui.home.reports` (model 2) or `kn.report` in a view (models 5, 6) | p11/07 R9, R11 | **Already reused**: no new store |
| 9 | Record-following, node admin (by name in code) | none | flow runs, approvals, users, org nodes | Old finding 5; unchanged |

So reporting added **one** new stored "who" list (model 4) and widened model 3 from three tables to eight. It added
no new grant engine. S5 holds and is easier to argue now: model 4 shows a second consumer can reuse `sharing`.

### B3. Access tags and generated tables

- Operations with an agent row: **461** (was 438). With a tree row: **508** (was 484). 43 and 44 of them are reporting's.
- Generated tables that derive from operation tags: **six** (`tree-operations.json` 6,107 lines, `agent-operations.json`
  6,472, `agent-surface.json` 6,060, `agent-tools.json` 32,778, `app-surface.json` 665, `jsonapi-operations.json`
  9,416). Two more derive from system-collection tags (`system-collection-agents.json`, `system-collection-trees.json`).
  Six scripts write them (1,706 lines, unchanged).
- **Caveat for the plan's wording.** Joining the two tables by `operationId`: the tree scope equals the most common
  scope of its caller class on 314 of 461 operations (68 %). The agent tag equals its caller class's most common value
  on 183 of 461 (40 %). There are 216 distinct (caller, tree, agent) combinations, because the agent tag often carries
  a written reason. So "one tag in place of three" removes one tag on about two thirds of operations and a second on
  about two fifths; the rest still write an exception. The saving is in scripts and tables, as the plan's line estimate
  already says, not in 470 × 2 deleted tags.
- Reporting's admin routes (`/api/admin/report-usage`, `…/report-registrations`) are tagged `caller: member` and
  checked by permission in the handler. The caller class does not carry the permission; any merged tag must not
  assume it does.

### B4. Row visibility and field security in reports: one enforcement path

Plainly: **a report reads records through the same decision and the same masks as a list.** It has its own SQL
builder for grouping, and that builder cannot name a table without a scope.

- Decision: `KC/reports/facts.rs:135-147` asks `Asks::decided` → `Decides::decide` → the gate's read decision
  (`KC/metric_definitions.rs:289-350`), once per collection. The result is the same `ReadDecision` a list gets.
- Rows: `core-query/src/report.rs:388-390` `scoped` calls `sql::filtered_by(source, scope.conditions())`. A list does
  the same at `core-query/src/engine.rs:1150`. Report filters render through the list grammar (`crate::sql`).
- Fields: `core-reporting/src/access.rs:292-293` `readable` is `!scope.hides(…) && !denies_key(…)`, the same
  `ReadScope::hides` (`core-query/src/scope.rs:303`) that export, related reads, includes and the pipeline call
  (about 20 files call it).
- Files (PDF, Excel, CSV), mailed copies, scheduled deliveries, the flow tools and kept results all go through
  `ready()` (`KC/reports.rs:346`) as the person concerned, via `acting_at`. A list of records in a file also needs the
  list export's own `EXPORT_RECORDS` (`KC/reports/contents.rs:33,166`).
- A kept result is reused only for the same user and the same access fingerprint (`KC/reports/reuse.rs:55-60`).

I found no second implementation of row or field rules. Nothing here should be changed.

### B5. New defects in the D1–D7 classes

| # | Defect | Evidence | Severity |
|---|---|---|---|
| N1 | **D1 wider** (finding 1) | below | as D1 |
| N2 | `report_schedule_gone` has no time-based clean-up. One row per deleted schedule; it leaves only with its report or its owner | insert `KC/reports/schedules/store.rs:520-531`; deletes only `core-identity-data/src/users.rs:589` and the FK cascade (`0453_report_schedules.sql:193-203`) | low: ids only, small rows. A stop link in an old mail needs the row for a while, not for ever |
| N3 | Reporting retention is a sixth hand-written loop, now over **seven** statements (the plan's evidence said four tables) | `KC/reports/retention.rs:19-45,62-90` | not a defect: it loops 100 × 1,000 per kind, runs hourly (`scheduled-jobs.json:229-233`), and every read also tests `expires_at > now()`. It keeps up. It only adds to the "retention engine" item |

Checked and clean: no float comparison in new report code; no new unbounded body read; expiry is enforced at read
for files, drafts, summaries, results and delivery parts.

---

## Findings

### 1. Anonymizing a user: three copies, and reporting widened the gap
**Verdict: MERGE.** Confidence VERIFIED.

- The shared part is good and reporting used it: the `users` after-write hook `PersonalRows`
  (`kn-core/crates/core-identity-data/src/users.rs:531-556`) runs for all three callers and now deletes ten kinds of
  report rows (`:582-595`: files, schedules, runs, recipients, delivery parts, condition state, stops).
- What only the erasure path does: redact the person's audit rows, write a tombstone, and `forget_results`.
- `forget_results` (`KC/reports/runs.rs:791-811`) grew with reporting. It now also forgets kept results for reuse,
  AI drafts and summaries, **versions**, **files** and **schedule deliveries** for the whole workspace, because any of
  them may hold the erased person's data. Its only product callers are `erasure_jobs.rs:209,303`.
- So after a node purge or an expired signup, other people's report files, delivery parts and kept results that show
  the anonymized person stay until they expire (24 hours by default for files, `reports/files.rs:76`). After a purge
  the access fingerprint usually stops them being served, because the org tree changed; after an expired signup
  nothing does.
- **Single mechanism:** one `anonymize_user(tx, user, cause)` that does fields, hook, audit redaction, tombstone and
  `forget_results`. Callers keep only "who qualifies".
- **At risk:** none; it adds protection. **Decision for the owner** (unchanged from the plan): should a purge and an
  expired signup redact audit rows. Spec p11/02 R28 names only "an executed erasure".
- **Estimate:** −80 to −120, +60 (the two shorter copies are about 75 and 35 lines). Effort S. Risk low. Security path yes.

### 2. Five private sealed stores, one access check written five times
**Verdict: EXTEND EXISTING** (the plan's data item "one private sealed result store", now larger). Confidence VERIFIED
for the three sites compared; LIKELY for the size.

- Tables with the shape "a person, sealed bytes, a 32-byte access fingerprint, `expires_at`": `report_run_result`,
  `report_draft`, `report_summary`, `report_file` (p11/05), `report_delivery_part` with its fingerprint on
  `report_delivery` (p11/06). The plan foresaw the fourth; the fifth arrived too.
- Shared already: `Sealer` (`KC/form_documents/seal.rs`), `ready()`, and the one `fingerprint()` (`runs.rs:690`).
- Repeated: open the row by owner, rebuild `ready`, compare, refuse. `runs.rs:748-781`, `summaries.rs:282-290`,
  `files.rs:151-163`, `schedules/files.rs:187-214`, `drafts.rs:178`. Two of them add the same export test
  (`files::exports` plus `EXPORT_RECORDS`). They differ in the refusal (`409 REPORT_RESULT_OUTDATED` or `404`).
- **Why it matters for security:** each copy is a place where the comparison can be left out. One
  `open_kept(kind, id, person) -> Plain` makes "no bytes without the fingerprint check" true by construction, as
  `Scoped` already does for tables.
- **Keep:** routes, the per-kind refusal, drafts' extra columns. One table is optional; one function is the point.
- **Estimate:** −250 to −400, +120 for the function alone; more with one table and one retention entry. Effort M.
  Risk medium (a wrong merge serves stale content). Security path yes.

### 3. "Who keeps a report" is written four times
**Verdict: EXTEND EXISTING.** Confidence VERIFIED.

The rule "its owner, or for an ownerless report a holder of `PUBLISH_REPORTS` at the root" is at
`KC/reports/extension.rs:84-89` (`keeps`), again inline at `extension.rs:399`, in SQL plus Rust at
`reports/versions.rs:190,204,221`, and at `reports/schedules/runs.rs:461-468`. All four agree today. Make the three
callers use `keeps` (the SQL takes its boolean). **Estimate:** −20, +5. Effort S. Risk low. Security path yes.

### 4. S4: keep the item, correct the sentence
**Verdict: MERGE** (unchanged), with the caveat in B3. Say "one generated `operations.json` and one tag object whose
caller class supplies defaults; about a third of tree tags and three fifths of agent tags stay explicit". Move
`PLAN_ROUTES` and `COMPUTE_ONLY` into it: reporting has already had to edit both lists by hand (`agent_tier.rs`
+3, `delegated.rs:50-58` holds five report paths).

### 5. S5: direction confirmed by reporting
**Verdict: ALREADY REUSED** inside reporting; **CHANGE UNBUILT SPEC** still stands for record shares and groups.

Schedule recipients did not build a second sharing engine: they call `sharing::opens` and `rules::may_name`. The
plan should say so, and should stop describing `sharing` as having one consumer in code: it has one declaring
collection and two callers.

### 6. Small: a generic crate lists report tables
`core-identity-data/src/users.rs:582-595` holds ten `DELETE FROM report_*` statements. Each new personal table needs
an edit in the identity crate, and a missed one is a privacy gap. A declared "rows of a person" list (the retention
item's `retention` block could carry it) would make this data. LIKELY; not urgent.

---

## Right to keep apart

- **Schedules, runs and deliveries as plain tables, not system collections.** Spec p11/06 (design call on R1, R11,
  R12) records why: what an owner may see of a delivery depends on whose figures it is about (R13), which no field
  permission expresses, and plain tables are in no list view, search, realtime frame, export or config tree. I read
  the code and the reason holds for runs and deliveries. Do not move them under `personalField`.
- **Documents' reader check and reports' fingerprint.** A document is shared by every reader of its record and is
  judged field by field (`KC/documents/access.rs`). A report result is one person's and dies with any change of their
  access. Different lifetimes; do not merge.
- **The report SQL builder and the list SQL builder.** Two builders, one scope type. `GROUPING SETS` and joined
  to-one parts do not fit the list statement; the safety property is `Scoped`, and it is shared.
- **`EXPORT_REPORTS` and `EXPORT_RECORDS`.** Figures and rows of records are different exposures; the second is the
  list export's own permission, reused.
- Everything in the plan's "never weakened" list. Reporting touched none of it.

## What I did not look at

- D6 was read, not run. D5: I did not confirm which router the connector receiver is mounted on, so "the process
  body limit also covers it" is LIKELY, not verified.
- S2's line count is by function ranges, not a trial deletion.
- kn-notify's new code beyond the stop token's shape and the header of `attachments.rs` (344 lines); the SMTP
  changes; `core-report-files` (the PDF and workbook writers); `core-jobs/src/clock.rs`.
- The 943-line `reports/schedules/api.rs` and `schedules/turns.rs` beyond their checks; `reports/usage.rs`.
- kn-mcp's report tools, the shell and Apple report screens, and all acceptance suites.
- Whether `users` can hold tenant-added personal fields (open since the first review).
- RLS policy text of migrations 0451 to 0454 beyond the tenant policy and the foreign keys.
- No test, build or measurement was run.
