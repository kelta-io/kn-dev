# 8. Backend structure: what one feature costs, and what the generic path could carry

Read on `main` at `5700f045f`. Nothing was built or run. Line counts are product Rust with inline
`#[cfg(test)]` modules and `*_it` files taken out (script: `scratchpad/w8/loc.py`). "CRUD lines" are a
tally of handler functions by name (`list`, `get`, `resource`, `parse_*`, `create`, …; script
`w8/crud.py`): an estimate, checked by reading about a third of the files.

## The short answer

**There is no large structural simplification of the kind "turn the platform's own features into
collections".** I looked for it and the numbers say no:

- kn-core has 431,000 product lines in 42 crates. Hand-written CRUD plumbing (list, get, render, parse,
  insert, update, delete) in all 56 bespoke route and store files is about **11,700 lines, 2.7%**.
- Reporting's backend is 35,000 lines (`kn-core/src/reports` 17,929, `core-reporting` 13,893,
  `core-report-files` 3,223). Its CRUD plumbing is about 2,900 (8%). The rest is real work: the engine,
  the checker, delivery, paper, AI.
- Three widenings of the generic path would retire about 2,500 to 3,500 of those lines and add about 600.

**What a feature really costs is fan-out, not handlers.** The four reporting commits added 123,176 lines:
product 49,295 (40%), generated files and fixtures 32,876 (27%), unit and crate tests 16,892, contracts
13,260, acceptance 3,663, metadata 4,656. A bespoke table is then named by hand in five to seven other
places in three crates. Findings 1 and 6 are about that, and are worth more than the CRUD lines.

Reporting did reuse the platform where it mattered (see "Already reused"). The plan must not say it
copied the record path: four of its resources are system collections with no handler at all.

## Ranked

| # | Finding | Verdict | Lines (est.) | Effort, risk |
|---|---|---|---|---|
| 1 | Declare every tenant table once; drive retention, anonymize, erasure, purge and test lists from it | EXTEND EXISTING | −900 to −1,400, +300 | M, med, security yes |
| 2 | One route set for personal rows; new personal resources are collections | EXTEND EXISTING | −900 to −1,300, +200 | M, med-high, security yes |
| 3 | Job resources: create through the pipeline, and let a static POST fall through to the generic GET | EXTEND EXISTING | −800 to −1,200, +150 | M, med, security partly |
| 4 | One JSON:API body reader and one list helper for bespoke routes | MERGE | −600 to −900, +100 | S, low |
| 5 | Setting values: three route families, one table | MERGE | −300 to −400 | S-M, med, LIKELY |
| 6 | A bespoke resource's shape is hand-written in six places | CHANGE UNBUILT SPEC (rule) | per resource | paper |
| 7 | Rules tested at two levels with the same cases | CHANGE (rule) | per slice | paper |
| 8 | Setting defaults stated in JSON and again in Rust (485 sites) | DELETE | small | S, low |
| 9 | Row-security boilerplate copied in migrations (162 policy statements) | EXTEND EXISTING | small | S, low, security yes |

## The route table (399 routes)

`kn-core/src/snapshots/kn_core__routes__tests__route_table.snap`, classified by rule (script in this
session; a family is the path up to its first id).

| Group | Routes | Families |
|---|---|---|
| Generic record API (`/{collection}…`) | 15 | 1 |
| Config engine (`/admin/config/…`) | 18 | 1 |
| **Bespoke CRUD** (list, get, create, change, delete on a named resource) | **187** | **53** |
| Bespoke read-only (computed lists, catalogs, manifests) | 47 | 35 |
| Operations (POST-only nouns, sub-paths under an id) | 59 | 48 |
| Internal (service to service) and JWKS | 61 | |
| Ingress (module proxy, hooks, socket) and health | 12 | |

The 15 generic routes serve 120 system collections and every tenant collection. The 187 bespoke CRUD
routes serve 53 families. Of those 53:

- **21 sit on a table that is already a system collection** (sandboxes, setting-values in three
  families, ui-menus, list-views, credential-tests, config-git-pushes, bulk-jobs, data-snapshots,
  calculation-runs, flow-runs, report-runs, org-node-offboardings, tenant-module-applies, tenant-modules,
  dead-letters, both domain checks, module-tasks, record-transitions). 13 of them forward GET to the
  generic handler (`core_api::records::list_with`, `get_with`, `list`, `get`). Two write a list and a read by hand:
  data-snapshots (`data_snapshots/read.rs:361-490`) and calculation-runs (`calculations/routes.rs:340-462`).
- **About 27 are "start a job" resources**: POST starts work, GET polls, PATCH cancels.
- **12 are platform tables** with no tenant (tenants, tiers, platform admins, platform credentials and
  their tests, module versions, signing keys and rotations, data keys and their actions).
- **The rest have no collection**: documents, form documents and reviews, operation plans, audit exports,
  verifications and custom types, analytics grants, tokens, and six of reporting's.

## Reporting, resource by resource

19 tables (`migrations/0449`–`0454`, 576 lines); 4 are system collections. 45 routes: 23 CRUD, 10
read-only, 9 operations, 3 internal.

| Resource | Served as | Bespoke CRUD lines (read+render+parse / write) | What it needed |
|---|---|---|---|
| reports | system collection, generic path, new `sharing` attribute (`core-model/src/spec.rs:287-307`) | 0 (rules in hooks: `rules.rs` 688, `extension.rs` 477) | Nothing. The generic path was widened, correctly |
| report-folders | system collection, config kind | 0 | Nothing |
| report-shares (grants) | system collection, `personalField` + `personalRead: self` | 0 | Nothing. `report-grantees` (204) is a people search, a real computed read |
| report-runs | system collection, log. GET forwards to generic (`runs.rs:77-95`) | 12 / 0 | POST, cancel and `result` are operations |
| report-versions | own table, 2 GET routes | 167 / 0 (write is an `EffectHook`, `versions.rs:56-100`) | Owner-only read, "in person only", no config history for owned rows |
| report-files | own table | 143 / 103 of 660 | Sealed bytes, expiry, owner only |
| report-drafts, summaries | own tables | 196 / 53 of 813 | Sealed text, expiry, owner only |
| report-schedules | own 2 tables | 406 + `form.rs` 404 / 387 of 2,021 | Owner only, admins included. Child recipient rows |
| schedule runs, deliveries | own 3 tables | 166 / 85 of 451 | What the owner sees depends on whose figures (p11/06 R13) |
| subscriptions | computed over recipients and stops | 63 / 42 of 278 | A computed list and a stop |
| admin registrations ×2, usage | computed admin lists | 299 / 52 of 424 | Aggregates; no definition shown |
| alerts | a column of the schedule + `report_condition_state` | in schedules | `core-reporting/src/condition.rs` (295): one threshold |

**The stated reason for leaving the generic path** (p11/06 "Settled in the build", R1, R11, R12): what
an owner may see of a row depends on whose figures it is about, "which no field permission can say", and
the rows must be in no list view, search, realtime frame, export or config tree. That is true of runs and
deliveries. It is not true of the schedule itself, which is a plain personal row: `notification-preferences`
and `notification-destinations` are exactly that (`kind: data`, `owner`, `personalField`) and go through
the generic path today.

## Findings

### 1. Declare every tenant table once — EXTEND EXISTING — VERIFIED

**Evidence.** A system collection with `personalField` is anonymized for free: the users hook loops
`registry.collections()` and calls `store::delete_owned` (`core-identity-data/src/users.rs:548-556`,
`core-metadata/src/store.rs:951`). Reporting's personal tables are not collections, so the same file
gained a hand list of ten `DELETE` statements (`users.rs:581-595`). The same tables are then named again in:

- `kn-core/src/reports/retention.rs` (116): seven "delete where expired, in batches" statements. There are
  seven such modules in kn-core (1,017 lines) and eight more, with a shared `mod.rs`, in
  `core-jobs/src/retention/` (1,131);
- six `forget` functions for erasure (`reports/{ai,files,reuse,versions,schedules}.rs`, `runs.rs:791`);
- `kn-core/src/schema.rs` (1,612, mostly table lists for tests, e.g. `:825-842`, `:936-939`, `:1246`);
- `kn-core/src/testing.rs`, `protection/documents.rs` (re-seal on key change), `form_documents/seal.rs`,
  `core-authz/src/field_access/scans.rs`, `docs/schema.md`.

`report_file` alone is named in 7 hand-kept places outside its module, in 3 crates. 174 of the 292 tables
in kn-core's migrations are not collections, so this is the normal case, not the exception.

**Mechanism.** One declaration per tenant table, in data, beside the system collections: the person
column, the expiry or age column with its setting, the node column, what erasure does, whether content is
sealed. A collection declaration already carries half of these (`personalField`, `nodeField`, `kind`).
Add `served: false` for a table with no API, so "in no list, search, export or tree" holds by
construction, which is what p11/06 wanted. Retention, anonymize, erasure, node purge and the test lists
read the declaration. `core_org_tree::lifecycle` already works this way for freeze and purge, with a test
that fails on an unlisted table.

**At risk.** A table dropped from a list silently keeps personal data. Keep the existing test that
compares the live schema with the register, and make an undeclared tenant table fail it.

**Estimate.** The plan already has "retention declared on the collection" (−500 to −800) and the purge
list. Beyond that: the anonymize lists, the `forget` functions and the hand test lists, about −400 to
−600 more. The gain is mostly that a new table is one declaration, not seven edits. Effort M, risk
medium, security path yes.

### 2. Personal rows: one route set, and new ones are collections — EXTEND EXISTING — VERIFIED (routes), LIKELY (estimate)

**Evidence.** `core-authz/src/personal.rs` (417) serves `/me/ui-menus` and `/me/list-views` over shared
handlers and `Pipeline::for_owner`; its header says a later personal type "adds its routes here".
`core-settings/src/own.rs` (186) is a third copy for `/me/setting-values`. Ten plus five routes, hand-
registered per type. Reporting then added four more personal resources as bare tables with full
hand-written reads (versions, files, drafts, schedules: about 900 read, render and parse lines).

**Mechanism.** `GET|POST|PATCH|DELETE /api/me/{collection}` for any collection that declares
`personalField`, over the existing personal pipeline. Two new declared attributes cover what reporting
needed: `personalRead: self` already means "not even an administrator"; add `inPerson: true` for "no
connected app, assistant or staff acting as them" (`reports/ai.rs` `in_person`). `report-schedules` becomes
a personal collection: its cross-row checks (`api.rs` `checked`, `may_name`, `times`) stay as validator
hooks, and `form.rs` shrinks to what field definitions cannot say.

**Keep apart.** Schedule runs and deliveries: R13 is a real per-row rule. Sealed tables (files, drafts,
summaries, results): the row may be declared (finding 1) but the bytes need their own open-and-check.

**Estimate.** Personal routes −350. Schedules −400 to −600. Versions and file rows −150 to −300. Adds
about 200. Converting built reporting code is churn on a security path for a modest gain: do the route set
now, apply the rule to unbuilt specs (record shares, groups), and convert schedules only if that code is
open anyway. Effort M, risk medium-high, security path yes.

### 3. Job resources — EXTEND EXISTING — VERIFIED

**Evidence.** Two styles exist for "POST starts work, GET polls":

- Through the generic create with an effect hook: `flow_runs.rs:216-232`, `bulk_jobs/create.rs:568`.
- By hand: domain checks and email-domain checks (`domains/api.rs:78-160` and `email_domains/api.rs`, the
  same 14/43/100 lines each), credential tests, config-git pushes, snapshots, calculation runs, audit
  exports and verifications, offboardings, revalidations, key actions, rotations, report runs and files.

Every family with a static POST must also re-register GET, because the static path shadows
`/{collection}` (comment at `domains/api.rs:63`; 13 families forward this way). Snapshots and calculation runs went
further and wrote their own list, each with its own paging (`page[after]` in `data_snapshots/read.rs:334-
440`, unlike every other list).

**Mechanism.** (a) A route helper that registers a bespoke POST on a collection's path and sends the
other methods to the generic handlers. (b) New job resources use the flow-runs pattern: a `log`
collection, generic create, a hook that checks and enqueues. (c) Snapshots' "visible if its subject is
visible" is `readThrough`, which `bulk-jobs` already declares.

**Keep apart.** The work each job does, and cancel where it has real rules (calculation `patch`, 150 lines).

**Estimate.** −800 to −1,200 (the two check families, the forwarders, two hand lists, four to six hand
creates), +150. Effort M, risk medium. Calculation runs and snapshots are removal candidates in the plan
(Q9): skip them if that is decided.

### 4. One body reader and one list helper — MERGE — VERIFIED

18 files parse a JSON:API document by hand (each has its own `TYPE_MISMATCH` literal: offboardings,
provision, vault ×2, protection, module signing, form documents, federation, both domain files, documents
×2, snapshots, calculations, audit chain, modules, sandboxes, invitations). 29 files use
`core_api::body`. Paging is hand-parsed at 28 `Page::parse` sites; reporting wrote its own helper for it
(`schedules/api.rs:70-131`: `asked`, `window`, `repeated`, `filtered`) and three files beside it parse
again (`versions.rs:238-251`, `usage.rs:96-107`, `registrations.rs`). Move that helper to `core-api`
and use it. About −600 to −900, +100. Effort S, risk low. Not a security change in itself, but some
files are on security paths.

### 5. Setting values: three families, one table — MERGE — LIKELY

`/admin/setting-values` (`core-settings/src/api.rs`, about 460 CRUD lines), `/me/setting-values`
(`own.rs` 186) and `/admin/tenants/{id}/setting-values` (`tenant_settings.rs` 350) each have their own
list, get, create, update, delete and renderer. They differ in who the caller is and which scopes they may
name. I read the function lists and one create, not every body. One handler set with a scope resolver:
about −300 to −400. Effort S-M, risk medium (platform-for-tenant writes).

### 6. A bespoke resource's shape is hand-written in six places — rule for new specs — VERIFIED

For `report-schedule`: the JSON Schema (`kn-protocol/schemas/reporting/report-schedule.v1.schema.json`,
1,002 lines), the OpenAPI paths (`openapi/core/reports.yaml`, 1,571 for reporting), a hand list entry in
`scripts/generate-protocol-types.mjs:132-135`, the Rust reader (`schedules/form.rs`, 552), the Rust
renderer and SQL (`store.rs`), the migration, and the web form model
(`kn-sdk-web/packages/blocks/src/report-schedule/form.ts`, `port.ts`). Generated from those:
`packages/protocol/src/index.ts`, `sdk/src/generated/core.ts`, `agent-tools.json`, three operation files,
`agent-surface.json`.

kn-core does not use generated Rust types for request bodies; only `kn-sdk-rust/crates/kn-module` does.
So CLAUDE.md rule 9 ("Rust and TS types are generated from it") holds for TypeScript and not for core's
handlers. Seven core files validate against a schema at run time (`core-modules/src/manifest.rs`,
`audit_chain/record.rs`, `connectors/runtime.rs`, …); reporting's handlers do not.

For a system collection (`report-folders`): one declaration and one migration by hand. Everything else is
generated (`schemas/config/types/*.json`, 68 files, 27,956 lines; the `examples` of `package.v1.schema.json`).

**Rule.** A new resource is a declared collection unless the spec names what the declaration cannot say.
Where it is bespoke, the handler validates the body against the published schema and hand code holds only
cross-field rules. Not worth retrofitting.

**The two directories asked about.** `schemas/metadata` grew 3,466 lines: all of it is
`package.v1.schema.json`, which is 113,126 lines of which 1,648 are schema and the rest the whole core
package as `examples` (150 entries). Every change under `kn-core/metadata/system` is paid twice. The
plan's stage 1 already removes it; it has grown since. `schemas/documents` grew 7,096: one new schema
(`report-render.v1`, 333) and five example pages for the paper renderer (6,763), which are test fixtures.

### 7. Tests: the same rule at two levels — rule — LIKELY

| Commit | Product (with inline tests, all languages) | Unit and crate tests | Acceptance | Generated, fixtures | Contract |
|---|---|---|---|---|---|
| p11/04 `8b2d69ff2` | 15,713 | 4,805 | 781 | 6,716 | 2,308 |
| p11/05 `dfb94d818` | 9,517 | 2,630 | 688 | 10,715 | 2,163 |
| p11/06 `af18c1953` | 14,679 | 3,726 | 1,053 | 2,831 | 5,641 |
| p11/07 `5700f045f` | 9,386 | 5,731 | 1,141 | 12,614 | 3,148 |

Reporting has 6,818 lines of crate integration tests (`kn-core/src/authz_it/reports/`, 77 tests) and 2,940
of API acceptance (`acceptance/api/tests/reports/`, 98 cases). In the specs' test maps, 33 of 83 rule rows
(by a text match) name both a `.spec.ts` case and a DB or unit test (13 of 25 in p11/04, 11 of 21 in p11/06). Example:
p11/04 R6, `versions.spec.ts › one per change…` and DB `versions_are_kept`. I compared names and maps, not
assertion by assertion. Some pairs are right: the DB test checks the stored row, the black-box test the
answer. The rule CLAUDE.md already states (black-box in `acceptance/`, internal beside the code) is the
fix: a rule visible at the API gets one acceptance case, and a crate test only for what the API cannot show.

### 8. Setting defaults twice — DELETE — LIKELY

722 definitions in `metadata/system/platform/setting-definitions.json` (52 for reports), each with a
`default`. 485 call sites pass the default again (`view.u64_or(KEY, 50)`; 63 in `kn-core/src/reports`).
The definitions are always seeded, so the literal is dead unless they drift. Read the seeded default, or
test that the two agree. I did not check whether such a test exists.

### 9. Row-security boilerplate — EXTEND EXISTING — VERIFIED

`CREATE POLICY tenant_isolation` is written 162 times in 98 migration files, and `FORCE ROW LEVEL SECURITY`
192 times. `0449` and `0453` loop over table names in a `DO` block; `0451`, `0452` and `0454` write it out
again. One SQL function (`kn_tenant_table(name, root_write)`) makes a new table one line and the policy
text one definition. It does not shrink history unless the migrations are squashed (plan Q7).

## System metadata

`kn-core/metadata/system` is 51,221 lines. It grew 1,339: setting definitions +476, `flow-tools` +294
(report tools for flows), `ui-views` +331 and `ui-routes` +112 (the report pages and Setup screens),
`ui-messages` +90, event types, permissions. Those are all data, as the rule asks.

Declared in Rust that could be data: the per-table facts of finding 1; the setting defaults of finding 8;
the type-name list of `generate-protocol-types.mjs`. Right to stay in Rust: the six kernel collections
(`core-model/src/kernel.rs`, 946: needed before any package loads), hook bindings (`wiring.rs`), and the
handler's own permission check (77 `permission_result` sites in 47 files: the handler is the
enforcement, the contract tag the claim).

## Migrations and tables

- 247 migration files: kn-core 197 (11,975 lines), kn-identity 28, kn-notify 18, kn-files 4.
- Reporting: 6 files, 576 lines, 19 tables. The four commits reviewed added 4 files and 378 lines.
- kn-core creates 292 tables. 120 are system collections (118 matched by name). **174 are outside
  collections**, 15 of them reporting's. Largest groups: audit 17, platform 17, report 15, rate 11,
  tenant 11, document 8, module 7.

## Crates

42 crates under `kn-core/crates`. No finding.

- `core-report-files` (3,223; one dependent, kn-core): keep. It isolates `rust_xlsxwriter`, `icu` and
  `kn-ui-core`; in `core-reporting` they would compile into kn-mcp too.
- `kn-chart` (1,045, in `kn-ui-core/crates`): keep. Three dependents (`core-reporting`,
  `core-report-files`, the WASM build) and no dependency but `serde_json`.
- Thin crates: `core-calculations` (219; two dependents) goes with calculation runs if the plan's Q9
  removes them. `core-events` (431), `core-outbox` (620), `core-llm` (544) and `core-decisions` (924) are
  leaf crates with 3 to 15 dependents: folding them saves nothing.
- The real weight is the host crate: `kn-core` holds 139,352 product lines, a third of the whole.

## Already reused (credit)

- **The clock.** p11/06 did not copy the scheduler: `core-jobs/src/clock.rs` (423) is one `Timetable`
  trait with two implementations (`core-jobs/src/scheduler.rs:220`, `reports/schedules/clock.rs:141`).
- **Saved reports, folders and shares** are system collections on the generic path; sharing is a declared
  attribute, "so no code names the collection".
- **Run reads** forward to the generic list and get. **Versions are written by an `EffectHook`.**
- **Paper** runs the shared UI core in kn-core (`core-report-files/src/lib.rs:1-3`), as the plan asked.
- **CSV cells and the formula guard** come from `core-api` (`core-report-files/Cargo.toml:15-16`).
- **Sealing** uses the one `Sealer` (`runs.rs:44`), still in `form_documents/seal.rs`.

Not done, and the first pass asked for it: the sealed stores were built as five tables
(`report_run_result`, `report_draft`, `report_summary`, `report_file`, `report_delivery_part`) with one
shape; schedule runs are their own table, not `job-runs`.

## Keep apart

- **Platform tables** (tenants, tiers, platform admins, platform credentials, signing and data keys).
  p1/03 C26 forbids shared-tenancy collections, rule 4 keeps `PlatformTx` distinct, and most hold secrets
  or keys. A `platform` tenancy would retire about 400 safe lines (tiers, platform admins) and weaken a
  boundary. Not worth it.
- **Operations** (59 routes: checks, previews, drills, transfers, evaluations). They are not CRUD.
- **Computed reads** (usage, registrations, subscriptions, grantees, sources). They could not be records.
- **Schedule runs and deliveries.** p11/06 R13 is a per-row rule the access stage cannot state.
- **The alert condition** (295 lines, one threshold). A formula would be more code, not less.

## Not looked at

- kn-identity, kn-notify, kn-files, kn-mcp, kn-edge, kn-observability handlers. All counts are kn-core's.
- The bodies of most write handlers: the CRUD tally is by function name.
- Whether reporting's hand-written reads match their JSON Schemas; whether a test ties Rust setting
  defaults to the definitions.
- `core-authz/src/api.rs` (tenants, platform admins, manifests) beyond its route list.
- The UI render fixtures (`kn-protocol/ui/conformance/render/models`, 320,539 lines, of which 37,135 are a
  component catalog repeated in each of 125 files): the UI area's to judge.
- Test overlap assertion by assertion; the acceptance gate lists.
