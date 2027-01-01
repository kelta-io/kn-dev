# 5. Data: reading, aggregating, versioning, storing

Paths are under `kn-core/crates/` unless they start with another top directory. Sizes are source
lines without tests (`scratchpad/data5/loc5.py`). Savings are estimates from reading, not from a
trial refactor. Nothing was built, run or tested.

Confidence: **VERIFIED** = I read both sides. **LIKELY** = read one side fully and the other in part.
**GUESS** = by name, schema or size only.

## Ranked

| # | Finding | Verdict | Net lines | Effort | Risk | Security path |
|---|---|---|---|---|---|---|
| 1 | Three aggregate engines: `_aggregate`, metrics, reports | MERGE into the report engine | −1,000 to −1,300 | L | high | yes |
| 2 | Retention: one engine exists, at least 8 features go around it | EXTEND EXISTING | −500 to −800 | M | med | part |
| 3 | `domains` and `email_domains` are a copied pair | MERGE | −600 to −750 | M | med | yes |
| 4 | Anonymizing a user is written three times, and the copies differ | MERGE | −150 | S | med | yes |
| 5 | Report results, drafts, summaries and (unbuilt) files | CHANGE UNBUILT SPEC p11/05 | −150 to −250, and avoids about 300 | M | low | yes |
| 6 | Six per-minute budget tables with the same code | MERGE | −200 to −250 | S | low | part |
| 7 | Audit export and node export | MERGE the storage half | −200 to −300 | M | med | yes |
| 8 | Small exact copies: CSV cell, download answer, purge list | DELETE | −100 | S | low | part |
| 9 | Report versions (unbuilt p11/04) | KEEP the owner rule, reuse the version store | avoids about 150 | S | low | yes |

Findings 1–8 come to roughly 2,900–3,900 lines out of about 112,000 in kn-core: 3%. The gain is fewer places
where a rule on access, money or personal data must be kept equal by hand, more than the line count.

---

## 1. One aggregate engine instead of three

**MERGE. VERIFIED.** The report engine wins.

| | `_aggregate` | Metrics | Reports |
|---|---|---|---|
| Code | `core-query/src/aggregate.rs` 817, `engine.rs:832` | `core-query/src/metrics.rs` 1,420; `kn-core/src/metric_definitions.rs` 820 | `core-query/src/report.rs` 1,240; `core-reporting/src/plan.rs` 1,228 |
| SQL | own `select` (464–552) | none: writes `_aggregate` parameter strings (`read_of`, 1000) | `Groups`, with joins and GROUPING SETS |
| Time buckets, filled gaps | yes | through `_aggregate` | yes, reusing `aggregate::buckets` |
| Compare with a previous period | no | `pair` (910) | in `plan::groups` (600–977) |
| Ratio | no | `ratio` (768) | `What::Ratio` |
| "What moved this figure" | no | `drivers` (1301) | `core-reporting/src/drivers.rs` 474 |
| Statements per answer | 1 | up to 4, or 8 for a ratio | totals and groups in one |

The report engine already accepts a metric as a value (`core-reporting/src/check.rs` uses
`core_query::metrics::{MeasureDef, Metric}`), so it does everything the other two do. Reports came last
(p11/01) and reused parts of the older code without replacing it: accident of slice order.

**Target.**
- A metric answer is a one-dataset report: the metric's collection, its time bucket and dimensions as rows,
  `{metric}` as the value, `compare` on.
- `_aggregate` stays as a small cacheable GET that builds one `Groups` with no joins.
- One `drivers`, the one in `core-reporting`.
- The metric definition, its write checks (`core-authz/src/metrics.rs` 626) and `ask` stay.

**Differences that must survive.** These are behaviour, not reasons for separate SQL:
- A metric with any field hidden from the caller answers `404 METRIC_NOT_FOUND`. A report marks the value hidden.
- `_aggregate` refuses a hidden field for the whole request.
- `_aggregate` refuses a money field of open currency. Reports answer `Mixed`.
- `_aggregate` orders by count, then key.

**Recorded reason.** p11/README line 167 and p11/01 K1 (line 58) say both routes keep answering as today. That
promises the answers, not the code.

**Estimate.** About 800–900 lines of `metrics.rs` and its `Reads` impl, 250–300 of `aggregate.rs`, less about 150
of adapters. Keep the existing acceptance tests of both routes as the guard.

**Who uses them.** `_aggregate`: kn-ui-core (`controller.rs:1387`, lists, tree, line grid), kn-sdk-web tree and
list, kn-shell `MenuCount.tsx`, `record_tools.rs`. Metrics: the view source `metric` (`controller.rs:1392`) and MCP.

**View sources.** `view.v1` has `aggregate`, `metric` and `report` sources. Keep all three names as author-facing
shortcuts. A `kn.stat` comparison needs two `_aggregate` sources paired in the client (p2/43 R26, R28); once
`_aggregate` runs on the report engine, a `compare` parameter would let one source do it.

**Also here: date presets resolve in three places.** `core-query/src/metrics/range.rs` 247,
`kn-ui-core/crates/kn-ui-core/src/daterange.rs` 621, `kn-sdk-web/packages/blocks/src/date-range/model.ts` 287 plus
`zone.ts`. Shared vectors keep them equal, and p11/01 R18 had to add one preset to each. The two Rust files could
be one small crate (LIKELY, −200). The TypeScript one goes only if web blocks call the WASM core; `relative.ts`
also uses `zone.ts`.

**Not part of this merge:** rollups, `core-metadata/src/rollups.rs` 970 (I read its header and SQL builder). They
store a value in the write's transaction, lock parents, and ignore the reader's access by design. KEEP APART.

## 2. One retention engine, declared by data

**EXTEND EXISTING. VERIFIED** for the kn-core and kn-notify files; kn-identity's I read in part.

`core-jobs/src/retention/mod.rs` (500) already has the engine: trait `Log`, batches, locking, dry run, holds,
summary. Eight logs use it at about 60 lines each, and those files differ only in table, age column, "is finished"
predicate and setting names. `bulk_jobs/retention.rs` (142) uses it too.

These write their own loop:

| File | Lines | What differs |
|---|---|---|
| `kn-core/src/reports/retention.rs` | 97 | 4 tables; no dry run |
| `kn-core/src/llm/retention.rs` | 89 | one 500-row batch a run; no dry run |
| `kn-core/src/calculations/retention.rs` | 69 | sweep in `store` |
| `kn-core/src/data_snapshots/retention.rs` | 110 | audits each delete |
| `kn-core/src/documents/retention.rs` | 244 | holds, usage, audit: partly essential |
| connectors, `config_git/store.rs`, `analytics/jobs.rs`, `org_lifecycle/erase.rs` | not measured | own deletes |
| `kn-notify/…/retention.rs` + `notifications/retention.rs` | 160 + 150 | copies `Bounds`, `Summary`, the SQL macro |
| `kn-identity/…/retention.rs` | 477 | same algorithm; most of the file is the signed job call |

Setting names differ too (`max-age-days`, `retention-days`, `keep-days`), and only some have a dry run.

**Target.** A `retention` block on the system collection JSON: age column, finished predicate, setting, holds, audit
event. The one engine reads it. Features keep a hook only for side effects (document usage, audit). Move the batch
engine to a shared crate for notify and identity. No collection JSON has a retention attribute today.

**Keep apart.** `audit_chain/retention.rs` (247) removes whole sealed blocks so the chain still verifies.
User-collection `retention-policies` (`erasure_jobs.rs:679–821`) act on tenant records through the pipeline.

**Do it before p11/05 and p11/06**, which each add another retention job.

**Risk.** A wrong predicate deletes live rows. Keep each log's present tests and compare a dry run before and after.

## 3. Web domains and email domains are one feature written twice

**MERGE. VERIFIED** for `store.rs`; the other files by a line comparison, not read in full.

`kn-core/src/domains/` and `kn-core/src/email_domains/`. After removing the words "email" and "custom", lines that
match in order, blank lines and whole-line comments left out (tests counted):

| File | Web | Email | Matching |
|---|---|---|---|
| `api.rs` | 206 | 192 | 178 |
| `store.rs` | 262 | 333 | 231 |
| `hooks.rs` | 461 | 513 | 302 |
| `check.rs` | 229 | 151 | 85 |
| `jobs.rs` | 299 | 77 | 48 |

`store.rs` has the same functions (`get`, `many`, `page`, `throttle`, `checked`, `activate`, `lapse`, `delete`,
`record_check`) with only the table name changed. Both already share the state machine
(`core_tenancy::domains::proof`), and the email store imports `at` and `us` from the web one.

**Target.** One `domain_proof` module (TXT proof, throttle, activate, lapse, checks, sweep) over a small descriptor.
I lean to one table `org_node_domain` with `purpose` `web` or `email`, and one checks table.

**Essential differences to keep.** Certificates and host routing (web); `sign_in_method` and its rules (email). A
web host belongs to one tenant on the whole platform (`custom_host`); two tenants may both hold the same email domain
(p9/09 R3). So the platform claim stays on the web side only.

**Estimate.** 844 matching lines, less about 150 for the descriptor.

## 4. Anonymizing a user: three copies that disagree

**MERGE. VERIFIED.** Worth doing first: small, and it may be a privacy gap.

| | Erasure `erase_users`, `erasure_jobs.rs:226–320` | Node purge `users`, `org_lifecycle/purge.rs:876–950` | Expired signup, `internal/portal_signups.rs:291–327` |
|---|---|---|---|
| Fields cleared | email, username, first, last, phone | the same five, own constant (1123) | email, first, last; **not** username or phone |
| Audit rows redacted | yes | **no** | **no** |
| Tombstone | yes | **no** | **no** |
| Stored report results deleted | yes | **no** | **no** |
| `user.anonymized` audit event | no | yes | no |
| Invalidates the principal itself | yes | yes | no |

The comment at `erasure_jobs.rs:223` says it is "the one function p9/12 R49 runs". It is not: R49's code is the
second copy. p10/08 R46 says redaction runs "when a user is anonymized (R18) or a subject erased", then names only
the erasure operation as the caller, so the spec does not settle whether the purge should redact.

p9/12 R49 also clears "every tenant-added `users` field"; neither constant does. I did not check whether `users` can
have tenant fields today.

Cleanup of personal rows (drafts, summaries, owned reports, sign-in receipts) hangs on the `users` update hook, so
I expect all three to get it.

**Target.** One `anonymize_user(tx, user, cause)`; callers keep only their own "who qualifies" test.
**Question for the owner:** should a purge and an expired signup also redact audit rows? I would say yes for the purge.

Related: deleting a record's history and search rows is also written more than once. `core-metadata/src/erasure.rs:714`
(`remove_history_and_search`) is the one to keep; `purge.rs` has its own deletes at about 655–690 and 739.

## 5. One private sealed result store for reports

**CHANGE UNBUILT SPEC p11/05. VERIFIED** (migrations 0449 and 0450, their stores, the spec).

`report_run_result`, `report_draft` and `report_summary` have one shape: a person, sealed bytes, a 32-byte access
fingerprint, `expires_at`. All three are read by that person only, and a changed fingerprint answers
`409 REPORT_RESULT_OUTDATED`. p11/05 R14–R19 adds a fourth, `report_file`, with the same rules, its own routes and
its own retention.

**Target.** One table `report_artifact` (`kind`, `run_id?`, `status`, `content`, `fingerprint`, `expires_at`) with one
open-and-check function, one retention entry, one erasure line. `report_file` becomes a kind. Routes stay as they are.

**Differences to keep.** A draft has `step` and `reason`, no run, and no fingerprint until it has an answer. If those
columns make the table awkward, leave the draft out and merge the other three.

**Sealing is already one mechanism** (`kn-core/src/form_documents/seal.rs`, `Sealer`), used by forms, documents and
reports. It only sits in the wrong module. Move it; do not redesign it.

## 6. Six per-minute budgets

**MERGE. VERIFIED.** These do the same thing: insert the row if missing, lock it, restart after 60 seconds, else count
one or answer the wait.

- `api_call_budget`: `kn-core/src/api_calls/caller.rs:162`
- `llm_call_budget`: `kn-core/src/llm/client.rs:280`
- `connector_call_budget`: `kn-core/src/connectors/store.rs:512`
- `module_fetch_budget`: `core-modules/src/store.rs:758`
- `credential_test_budget` and its platform twin: `kn-core/src/vault/store.rs:233`

`tenant_module_budget` and `tenant_module_caller_budget` (`core-modules/src/installs/store.rs:118–154`) do it in one
upsert with an extra key. That upsert is the better form.

**Target.** One table `rate_window (tenant_id, key, subject, count, window_started_at)` and one `take(tx, key, subject, max)`.
The platform credential budget needs a platform row, so it may stay separate.

**Keep apart.** `quota_usage`, `org_node_usage`, `org_node_period_usage`, `member_quota_usage`, `document_usage` and
`audit_storage_usage` are metered totals, not rate limits. They may have overlaps of their own: I read only the schemas.
`connector_usage` also holds `in_flight` and `paused_until`.

## 7. Two exports that store files in parts

**MERGE the storage half. LIKELY.**

`audit_export` + `audit_export_part` (`audit_chain/export.rs` 642, routes in `audit_chain/api.rs`) and
`org_node_offboarding` + `org_node_export_part` (`org_lifecycle/export.rs` 1,073, `download.rs`, `erase.rs`). The part
tables are near-identical (number, name, media type, bytes, sha256, rows). Each side has its own gzip NDJSON writer,
size cap, expiry, erase and download.

**Target.** One `export_part` table and one parts module: write, cap, download, expire, erase. What goes into an
export stays where it is, because the contents share nothing.

## 8. Exact copies to delete now

**DELETE. VERIFIED.**
- `csv_cell` in `core-api/src/export.rs` and `cell` in `kn-core/src/bulk_jobs/results.rs:65` are the same function
  body: quoting plus the spreadsheet-formula guard. A security guard should exist once. p11/05's CSV must use it too,
  with `export::cells` for values.
- The "attachment, no-store, nosniff" answer is built by hand in `documents/read.rs:405`,
  `org_lifecycle/download.rs:169`, `audit_chain/api.rs:982`, `bulk_jobs/results.rs:186` and `core-api/src/export.rs:722`.
  Three already share `disposition()`. Add one `attachment(name, type, bytes)` beside it. p11/05 R16 would be the sixth.
- The node purge's `TABLES` (`org_lifecycle/purge.rs:444`, 26 names) repeats the 26 `phase::OTHER` entries of
  `core_org_tree::lifecycle::PURGED` (`lifecycle.rs:209`). Put `PURGED` in delete order and read it.

`lifecycle.rs` is a pattern worth copying: every table with `org_node_id` is listed as frozen or not, and as purged,
blocking or kept, each exception with its reason, and a test fails on a table in neither freeze list. Retention and
erasure (2, 4) have no such check that I found.

## 9. Versions

**CHANGE UNBUILT SPEC p11/04, a little. VERIFIED** for the two history tables.

| Store | Holds |
|---|---|
| `record_version` | every config type |
| `data_record_version` | records of user collections |
| `form_template_revision` | a form template's source and blank PDF, per version |
| `report_version` (unbuilt, p11/04 R6–R8) | a report's definition |

- **`record_version` and `data_record_version`: KEEP APART.** The columns are nearly the same and the code is already
  one family (`core-metadata/src/history.rs` 797, `history/data.rs` 525). The data one is keyed by field id, filtered by
  the reader's field access, and has its own volume and retention.
- **`form_template_revision`: KEEP APART.** It is an input to rendering a signed form, not a history view.
- **`report_version`:** the spec has a real reason for not using the generic history. An owned report writes none,
  because `VIEW_SETUP` opens the history of every config type (p11/02 R23). So keep owner-only reading and R8's
  "a transfer deletes earlier versions". But a workspace report would then have two histories, which the spec accepts
  (R7). Cheaper: store owned versions in `record_version` with an owner column that every generic reader excludes, and
  keep the spec's own route. If that exclusion is judged too easy to miss, build the spec as written. The saving is small.
- **The setup audit is already right:** `core-authz/src/config_audit.rs` is a read view of `record_version`, with no
  writer of its own.

---

## Run logs: leave the tables, share the lifecycle

**KEEP APART. LIKELY** (schemas compared, code sampled). Flow, job, calculation, report, bulk, LLM, connector, config
apply and git push runs each have a log, and most are already system collections of `kind: log` with generic reads.
They share about eight columns (status, queued, started, finished, error code, who). The rest is specific: a
calculation run has 17 counters and timestamps of its own. One wide table would save little and mix access rules.

Two cheap improvements:
- **One status vocabulary.** Reports use `completed` and `timedOut`, flows `SUCCEEDED`, bulk jobs `COMPLETED`,
  credential tests `PASSED`.
- **One helper for "claim, work, store, give up, stop when cancelled".** `reports/background.rs`, `drafting.rs` and
  `summarizing.rs` each write it. p11/05 and p11/06 add more. Estimate −100 to −150 (LIKELY).

## Looks redundant, right to keep apart

- **Document bytes and kn-files.** p6/12 C22 keeps issued documents in Postgres so issuing and storing commit together.
  Permissions differ too. The tables are the seam if size ever forces a move.
- **Report schedules and `scheduled-jobs`** (unbuilt p11/06). Schedules are personal data; jobs are configuration that
  needs a workflow permission. R5 already shares the clock code, which is the right amount.
- **Search.** `core-search` has its own index but takes row conditions from core-query's SQL builder (`backend.rs`), so
  access rules are not repeated.
- **Data snapshots and calculations.** Snapshots read through the record engine (`data_snapshots/capture.rs:177`).
  Calculations take their settings pin from a snapshot and list subjects through the record tools. No second query path.
- **Analytics extraction** (`core-analytics` 3,442). It makes database views for outside tools and reuses the record
  filter grammar. It is a contract, not another report engine. I read only the planner's header.

## Tables against "every config type is a collection"

275 table names appear in the migrations and 120 system collections exist, so about 155 tables are not collections.
Most are right: outbox, queue, vault, audit chain, module store, sealed content, counters. I found no large config
type stored outside the collections.

What is bespoke is mostly routes on tables that already are collections:

| Module | Lines | Could shrink? |
|---|---|---|
| `calculations/routes.rs` | 1,009 | List and read, in part. Create, cancel and close are real actions |
| `org_lifecycle` | 5,204 | Export storage only (7) |
| `audit_chain` | 4,694 | Export storage only (7) |
| `form_documents`, `documents` | 4,347 + 4,019 | See the templates area |
| `reports` | 5,888 | Result stores and job plumbing (5) |
| `domains` + `email_domains` | 1,913 + 1,548 | Yes (3) |
| `connectors`, `llm`, `api_calls` | 3,966 + 1,505 + 1,358 | Budgets (6) and retention (2). Whether the three outbound callers share more was not read |
| `vault`, `protection`, `bulk_jobs`, `data_snapshots` | 7,535, 3,810, 4,213, 2,004 | Nothing found at this depth |

## Suggested order

1. Findings 8 and 4: small, and both remove a safety rule kept in several places.
2. Finding 6, then 3.
3. Finding 2, before p11/05 and p11/06 are built.
4. Change p11/05 (finding 5) and p11/04 (finding 9) on paper now.
5. Finding 1, as its own slice with a spec. It is the largest and touches the access path.
6. Finding 7.

## Not looked at

- kn-mcp and kn-cli query code, beyond a search.
- The config writers (`core-config`, `core-config-git`, `core-config-tree`) and the p7/03 import.
- `core-metadata/src/ledger_group.rs` and `core-query/src/running.rs` (the p10/04 ledger).
- How document-assets store their bytes. kn-files I only sized.
- The metered usage and quota code. `core-storage`.
- The bodies of `hooks.rs`, `check.rs` and `jobs.rs` in the two domain modules.
- Field protection access logs, notify delivery logs beyond their retention, and flow version storage.
