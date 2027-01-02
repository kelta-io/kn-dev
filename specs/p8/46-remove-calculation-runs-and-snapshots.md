# P8.46 — Remove calculation runs and data snapshots (security)

> **Status:** ⚪ Draft, 2027-01-02. The removal itself is decided (Craig, 2027-01-01: [p8/44](44-data-safety.md) §5 Q1, plan Q9); this
> file says how.
> **Security slice:** it deletes a platform writer's path through the record pipeline, a guard on user collections, a sandbox world and
> eleven listed security paths, moves the helper that makes a run identity, and drops tables that hold personal data. Craig reviews the
> spec and its PR (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/`, `kn-protocol/`, `kn-sdk-rust/`, `kn-sdk-web/`, `kn-mcp/` (its manifest),
> `acceptance/`, `inventory/`, `monorepo/`, `.github/`. **One PR** ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different one.
> **Reference:** none. Both features exist only in Kelta Next.
> **Source checked:** kn-dev `main` at `3dce462f4`, 2027-01-02, by reading. Nothing was built.
> **Withdraws:** [p10/06](../p10/06-calculation-runs.md), [p10/07](../p10/07-data-snapshots.md). **Amends:** p10/01 R8 (the engine's
> lifecycle goes, the rest stays), p6/12 (the document's snapshot link), p4/01 and p4/11 (the manifest's `calculators` and `pure`), p10/08
> (its erasure gap closes), p10/09 (four id prefixes go).
> **Builds on:** p1/03 (an orphaned package row is removed by an explicit migration), p10/01, p11/05, p11/06.

## 0. Why

| # | Observation | Where |
|---|---|---|
| E1 | Nobody uses either. No collection, flow, module or page in any repository of the organization names a calculation kind, a snapshot spec, or one of the four flow tools; the two module repositories' copies of the manifest schema are the only hits. Reports, which were the likely user, were built without them. | organization code search and the local clones, all branches |
| E2 | They are large: about 10,400 lines of Rust and about 2,650 lines of tests, before contracts, seeded rows and generated files. | `core-calculations/`, `kn-core/src/{calculations,data_snapshots}*`, `core-metadata/src/snapshots/`, `core-wasm/src/calculate.rs`, `core-modules/src/pure_action.rs`, `kn-extension/src/calculator.rs` |
| E3 | They reach into shared code that must stay correct: a sixth origin in the record entry, a change source, a guard run on every write of every user collection, two cases in the lifecycle save rules, a trait in approvals. Each later change there has to reason about them. | `core-api/src/records.rs`, `core-metadata/src/{pipeline,hooks,lifecycles}.rs`, `calculations/derived.rs`, `core-approvals/src/lib.rs` |
| E4 | An erased person's values stay in `data_snapshot_item` and `calculation_subject_input.document`. | p8/44 E12 |
| E5 | The clean-up of runs can stall (plan D3). It was left unfixed because the feature goes. | `calculations/retention.rs` |

## 1. Scope

Inventory rows removed: `core.calculations.runs`, `core.calculations.kinds`, `core.calculations.replay`, `core.metadata.snapshot-specs`,
`core.api.data-snapshots`, `core.flows.snapshot-capture` (the last three are in the file twice; both copies go). Gate suites that
lose cases: `api`, `automation`, `modules`, `ui`.

After this slice the platform has no calculation runs, kinds, calculators or data snapshots: no table, route, flow tool, setting,
permission, event type, module capability or document link. Everything else behaves as before, byte for byte where a caller can see it.

**What a tenant uses instead.** A batch over many records: a bulk job (p6/09) or a flow's `map`. Arithmetic: a formula, a rollup, a
decision table or the JavaScript step (p8/42). A module's own logic: its actions and jobs. What a record said on a day: its history. A
record that may not change any more: a seal rule or a lifecycle's final state. Figures kept as they were: a report's stored file (p11/05).

**Reuses.** The removal adds no resource, screen or job. Two helpers that other features use move (R1, R2). Package rows are deleted by
a migration, the way p1/03 names for orphaned rows.

### For the implementer

Delete from the leaves inwards, and let the compiler lead: first the move of the two helpers (R1, R2) with their callers, then the
dedicated modules, then the seeded rows and contracts, then the branches in shared code, then the migration. `rg -i 'calculat|snapshot'`
finds many things that stay; §4 lists them. Generated files are regenerated, never edited.

## 2. Behavior to keep

### 2.1 What moves, unchanged

| # | Rule | Where today |
|---|---|---|
| R1 | **Work done as a person who is not on the request keeps its one helper.** `Acting`, `Unavailable`, `busy`, `acting`, `acting_at` and `permitted` move as they are to `kn-core/src/acting.rs`. Connectors, the revalidation of defined values, report runs, files, drafts and schedules call them there. `install_input_identity` had only the run engine as its caller and goes. The list of files that may make a run identity names the new file in place of the old, and so does the security list. | `kn-core/src/calculations/acting.rs`; `core-authz/src/run_identity.rs`; `.github/security-paths.yaml` |
| R2 | **A hash already stored or already confirmed stays the same.** The SHA-256 of a value's RFC 8785 form moves beside that form, as `kn_service::operation_plan::sha256`, lowercase hex. Report runs (`definition_hash`) and the confirmation of report copies use it. Its shared vectors move to `kn-protocol/schemas/canonical-json/hash-vectors.json`, and the test over them moves too. `core_llm::request::digest` is the same function and calls it. The check for floats in a result goes. | `core-calculations/src/hash.rs`; `core-llm/src/request.rs`; `reports.rs`, `reports/schedules/copies.rs` |
| R3 | **Lifecycles on user collections do not change**, `approvalOnly` transitions included: same graph rules, codes, approvals and `record.transitioned` events. What goes is only what the engine needed on `calculation-runs`: the seeded item `calculation-stages`, the stage lock, and the code `lifecycleEngineStage`. A lifecycle can then name a user collection only. | `core-metadata/src/lifecycles.rs`; p10/01 |
| R4 | **Approval of an LLM step's answer does not change** (p10/12 R27, R28). The approvals crate loses `CalculationStages` and `CalculationOutcome`, and keeps every `llm-calls` branch. | `core-approvals/src/{lib,submit,decide,process}.rs` |
| R5 | **Module code keeps running.** The write world, the JavaScript world, the renderer, the flow script and the `log` interface are untouched. Only the world `kn:extension/calculation@1.0.0` and its interface `calculator` go. | `core-wasm/`; `kn-protocol/wit/kn-extension/` |
| R6 | **Documents keep working.** Generating, previewing, replaying by idempotency key, listing, reading and deleting a document are unchanged, without the optional `snapshot` relationship and `snapshotDigest`. | `kn-core/src/documents/{generate,read,store}.rs` |
| R7 | **An entry already in the audit trail stays readable, exportable and verifiable.** The nine event types leave the catalog, so nothing can write them again. Stored rows keep their type as text; the trail's reads, the export and `kn audit verify` do not look a stored type up in the catalog, and a test holds that. | `kn-core/src/audit_chain/`; `kn-audit/src/catalog.rs` |

### 2.2 What goes

| # | Rule |
|---|---|
| R8 | **Routes.** Every path under `/{slug}/api/calculation-runs` and `/{slug}/api/data-snapshots` answers `404`, as any unknown collection does, and so do `calculation-kinds` and `snapshot-specs`. The four names and the two permission names are free again. |
| R9 | **Collections and seeded rows.** `calculation-kinds`, `calculation-runs`, `snapshot-specs`, `data-snapshots`; the flow tools `calculation.run`, `calculation.close`, `snapshot.capture`, `snapshot.read`; the job types `core.calculations.retention`, `core.snapshots.retention` and their two schedules; the permissions `RUN_CALCULATIONS`, `MANAGE_SNAPSHOTS` and their two grants; the lifecycle `calculation-stages`; nine event types; the three routes and three views `core.snapshot-specs`, `.new`, `.edit` with their texts; 29 settings: every `calc.*` (19) and `snapshots.*` (9) and `quota.calculation-subjects-per-month`. |
| R10 | **The record pipeline** loses the origin, the request flag and the hook context of a calculation write, and the change source `CALCULATION` (R14). |
| R11 | **The guard on every user collection's writes goes** (`calculation-output`). A collection that held a kind's results becomes an ordinary one: its rows stay, and whoever holds edit access can change them. The code `derivedRow` stays: flow tools use it. |
| R12 | **Modules.** The manifest loses `calculators` and `actions[].pure`, the component world, and the codes `calculatorWorld` and `pureAction`. A newly fetched, registered or seeded manifest that has either is `INVALID_MANIFEST`, as any unknown member is. **A version already stored that has them keeps working**: the two members are ignored. The guest SDK's `calculator` module goes; the next SDK release carries the change. kn-mcp's manifest no longer asks for `RUN_CALCULATIONS`. |
| R13 | **Error codes, contracts, docs and the runbook** of both features go (§7, §8). No stub, alias or "removed" answer stays behind. |

### 2.3 Stored data

| # | Rule |
|---|---|
| R14 | **One migration does all of it, in one transaction.** In this order: the check of R15; the package rows of R9 with their provenance; the rows that describe the four collections; the two `document` columns and their constraints; the function `kn_data_snapshot_held`; the seven tables (`calculation_subject_input`, `calculation_subject`, `calculation_run`, `calculation_kind`, `data_snapshot_item`, `data_snapshot`, `snapshot_spec`), each `DROP TABLE` **without** `CASCADE`, so a reference the check missed fails the migration and changes nothing. A `data_record_version` or `record_transition` row whose change source is `CALCULATION` becomes `SYSTEM`; it keeps its author, time and values; then the check constraint is rebuilt without the value. |
| R15 | **The migration refuses to remove what a tenant still uses.** It stops, changes nothing, and names each item as `<tenant slug>: <kind> <name>`, at most 50 and then a count, for: a flow whose definition uses one of the four tools, active or not; an unfinished flow run with a waiting step of one of them; a field of a user collection that references one of the four collections; an enabled module whose current version declares `calculators`. The operator changes these in the old release and runs `migrate` again. Stored runs, kinds, snapshots and specs, and what only configures them (R16), are **not** in the list: they are deleted. |
| R16 | **Deleted with the package rows**, in every tenant, `DECOMMISSIONED` ones too: every profile's grant of the two permissions, tenant-made profiles included, and the same names in a connected app's `permissions`, which could otherwise not be saved again; stored values of the 29 settings at every layer, and their usage counters; list views, object and field grants, retention policies and configuration history **of the four collections**; lifecycles and approval processes on them, with the approval requests, assignments and transitions of runs; waiting and dead jobs of the kinds `core.calculation.plan`, `.chunk` and `.purge`. |
| R17 | **Not touched:** records a run wrote; audit entries; the history of the catalogs themselves (`flow-tools`, `permissions`, …); finished flow runs and job runs that name a removed tool or type; documents; what an admin agreed to when a module was installed (`tenant_module.grants` and its applies). That record may name `RUN_CALCULATIONS`, which then grants nothing, and the install keeps working. |
| R18 | **`migrate` is clean afterwards.** The package load after the migration reports none of R9's rows as `ORPHANED`, a second `migrate` changes nothing, and a new database and an upgraded one have the same schema. |
| R19 | **Old migrations are never edited.** `0291`, `0301` and the later ones that name these tables (`0302`, `0330`, `0360`, `0390`, `0418`, `0419`, `0424`) stay byte for byte: some copy a policy from `calculation_run`, which still exists when they run. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Two features go, with no replacement of their own. | Yes | E1 to E5; decided. |
| C2 | History rows that said `CALCULATION` say `SYSTEM`. | Yes, in `_history` | One value fewer in the contract. `SYSTEM` is what the platform's own writes carry, and the author stays. Nothing is in production. |
| C3 | The package rows go by SQL in the migration, not by a step through the record pipeline. | No | The tables and the rows that describe them must go together: between them every pod would fail. No `ConfigChanged` is sent (rule 3): a running old pod cannot use these rows once the tables are gone, and a new pod loads everything at its start. |
| C4 | An upgrade can stop on R15. | To the operator | The alternative is a tenant's flow that fails at night. |
| C5 | The id prefixes `cki`, `cru`, `dsn`, `ssp` are free, not reserved. | No | No id that carries one can be found any more, and R15 and R16 leave no stored reference. |
| C6 | This upgrade breaks the release before it: an old pod fails on these tables. | To the operator | p8/44 Q5 allows it until the first tenant's data is imported, and its upgrade test reports it. It is one more reason to land this first. |

## 4. Not in this slice

| What | Why |
|---|---|
| Reports "as of month end" | p11 named snapshots as a possible source. That idea is dropped with them. A scheduled report whose file is kept already answers "what did it say at month end"; a live "as of" would be its own spec over record history. |
| Anything else called snapshot or calculator | It stays: a config tree's snapshot, a record version's `snapshot`, a flow run's step snapshots, a template's render snapshot, database snapshot isolation, today's Kelta `metadata_snapshot` in the importer, reporting's `calc`, Typst's `calc`, the icon names, the route and schema snapshot tests. |
| `core_api::records::documents_read` and `Origin::Documents` | Documents use them. Only `snapshot_read` goes. |
| The module repositories' copies of the manifest schema | They are refreshed with the next SDK release; an older copy only allows two members the host refuses. |
| p8/44's store list | If 44d has landed, its list has these tables as `kept` (p8/44 R26). This slice removes those entries; its test fails otherwise. |

## 5. Open questions

None that need a product decision. Three calls made here that Craig may want to change:

- **Order.** This is built after p8/44's PR merges. Both change the erasure code, the org-tree lists, the security list and the migration
  numbers, and that PR is already being built. It must still land before any tenant's real data (p8/44 Q1).
- **Stored runs and snapshots are deleted without an export** (R15, R16). There is no real data yet.
- **The upgrade stops, rather than switching a tenant's flow off** (R15, C4). Only a person can say what the flow should do instead.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `core_authz::run_identity::tests` (the file list); the existing suites of connectors, revalidation and reports unchanged | kn-core unit and DB |
| R2 | `kn_service::operation_plan::tests::hash_vectors`; `authz_it::reports::schedules` unchanged | kn-sdk-rust unit; kn-core DB |
| R3 | `core_metadata::lifecycles` tests and `records_it` lifecycle tests unchanged, without their `calculation-runs` cases | kn-core |
| R4 | The DB tests of LLM review unchanged | kn-core DB |
| R5 | `core_wasm::tests` unchanged without `calculators`; `check::tests::the_calculation_world_is_unsupported` | kn-core unit |
| R6 | `authz_it::documents` unchanged; `a_snapshot_relationship_is_refused` (`400` at its pointer) | kn-core DB |
| R7 | `audit_chain::it::a_row_of_a_removed_type_reads_exports_and_verifies` | kn-core DB |
| R8 | `acceptance/api/tests/removed-collections.spec.ts › the four collections answer 404` | api |
| R9 | `core_model` registry and package tests; the seeded-row goldens; `core_settings::seed::tests` | kn-core unit |
| R10, R11 | `scans::no_calculation_origin` (no `CALCULATION` source and no `Request::calculation` in any crate); `migrate::removed_features::tests::a_former_result_row_can_be_edited` | kn-core unit, DB |
| R12 | `core_modules::manifest::tests::{calculators_is_an_unknown_member, pure_is_an_unknown_member}`; `authz_it::module_installs::a_stored_version_with_pure_still_runs`; kn-protocol's invalid manifest examples | kn-core, kn-protocol |
| R14, R16, R17 | `migrate::removed_features::tests::{every_trace_goes, history_keeps_its_author, records_and_audit_stay, an_install_consented_with_a_gone_permission_works}`: a database at the migration before, filled with one of everything in two tenants, then migrated | kn-core DB |
| R15 | `migrate::removed_features::tests::{each_use_is_named_and_nothing_changes, a_missed_reference_fails_the_drop}` | kn-core DB |
| R18 | `migrate::removed_features::tests::{nothing_is_orphaned, a_second_run_changes_nothing, fresh_and_upgraded_schemas_match}` | kn-core DB |
| R19 | The same tests: they start from a database the old migrations made, and a changed checksum stops `migrate` | kn-core DB |

The PR also shows, by hand: `rg` over the repository for the names in R9 finds only the old migrations, the specs, the new migration, its
tests and history notes.

## 7. Contracts touched

- **Deleted in `kn-protocol/`:** `openapi/core/calculation-runs.yaml`, `openapi/core/data-snapshots.yaml`,
  `schemas/config/types/{calculation-kinds,snapshot-specs}.v1.schema.json`, `wit/kn-extension/{calculator,calculation}.wit`, the nine audit
  examples.
- **Changed:** `openapi/core/documents.yaml` (`snapshot`, `snapshotDigest`); `errors.yaml` (the six `CALCULATION_*` and four `SNAPSHOT_*` codes,
  `outputNotUnique`, `lifecycleEngineStage`, `calculatorWorld`, `pureAction`); `schemas/module/manifest.v2.schema.json` with its examples and
  `scripts/module-manifest.mjs`; `schemas/events/{event-types.v1.yaml,audit-event.v1.schema.json,record-transitioned.v1.schema.json}`;
  `schemas/metadata/record-version.v1.schema.json`; `schemas/calculations/hash-vectors.json` (moved, R2); `modules/kn-mcp/kn-module.json`;
  `packages/protocol/src/index.ts`; `ids.lint-baseline.json`; everything in `generated/`.
- **SDKs:** `kn-extension` (`calculator`, its vectors link), `kn-module` (the pack checks, the generated types), `kn-audit` (nine catalog
  entries and their details), `@kn/sdk` (`readSnapshot`, the generated core types).
- **Migration:** the next free number when the PR is built. `kn-migrate-from-kelta`'s `target-history-phase9.json` gains it if its test asks.

## 8. Docs to update

- `kn-core/CLAUDE.md` (the two package rows), `kn-core/docs/{errors,system-collections,authorization,schema,documents,modules}.md`;
  `docs/runbooks/calculations.md` is deleted; `.claude/docs/wasm.md`.
- `.github/security-paths.yaml`: the eleven entries of p10/06 and p10/07 go, `kn-core/src/acting.rs` joins; then `scripts/codeowners.py`.
  `monorepo/symlinks.txt` loses the vectors link.
- `inventory/features.yaml` (§1); the READMEs of `acceptance/automation` and `acceptance/modules`; `acceptance/org-tree/isolation.yaml`.
- Specs: the status lines of p10/06 and p10/07 say "removed by" with the PR; `p10/README.md`; p11/07 and `p11/README.md` lose the "as of
  month end" source; the plan's §7.1, D3, Q9 and G6; this status line.
