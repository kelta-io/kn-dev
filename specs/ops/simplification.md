# Simplification plan: fewer mechanisms, same capabilities, and what to remove

> **Status:** 📝 Proposal, second version, 2027-01-01. Nothing here is approved or built.
> **Source checked:** kn-dev `main` at `5700f045f`, by reading. Nothing was built, run or deleted.
> **Evidence:** the first pass, eight area reviews at `9f2b65e48`, is in [`reports/simplification/`](../../reports/simplification/).
> The second pass, eight reviews at `5700f045f`, is in [`reports/simplification/second-pass/`](../../reports/simplification/second-pass/).
> Where the two disagree, the second pass is right. Each finding has file and line.
> "Checked" below means the lead reviewer also opened the code. Everything else rests on an area review.
> Every line count is an estimate from reading, never from a trial change.

## 0. What changed since the first version

The first version was written on 31 December against `9f2b65e48`. Eleven commits later, all of reporting is built: the builder
(p11/04), PDF, Excel and CSV (p11/05), schedules and alerts (p11/06), and reports on records, Home, lists, flows and modules
(p11/07). The first version asked for those specs to change before they were built. They were built instead.

**Most of that advice was taken anyway.** Each spec was reviewed against `main` before any code, and amended:

| The first version feared | What was built | |
|---|---|---|
| A second canvas and a third undo for the report builder | The view builder's stage and undo moved to `@kn/blocks/design`; both builders use it (checked) | reused |
| The whole UI core inside the PDF renderer | The core runs in kn-core, as kn-mcp runs it. The renderer links neither the core nor the chart crate (checked) | reused |
| An own clock and calendar rescan for schedules | `core-jobs` has one `Timetable`; `report_schedule` is its second table (checked) | reused |
| An own filter editor | Built: a second filter editor in the same package (checked) | copy |
| An own run log and condition format | Built, for a reason that holds (section 9) | keep |
| A second writer to Typst | Built. About 700 of its 1,000 lines draw things a document never has: charts, split tables, tiles | keep |

Reporting also added no third permission engine and no second row-security path. Its reads use the same permission answer,
read scope and field masks as a list.

**What this changes in the plan**
- Stage 0 shrinks: only one unbuilt spec is left to amend (p6/18 part B).
- The authoring work is smaller: about 1,100 lines net to merge, where the first version counted on 3,000 to 5,000 never written.
- Every defect, every security item and every stage 1, 4 and 5 item is still open. Nine of them grew (sections 4 and 6).
- The second pass found where the cost now is, and it is not duplicated code (section 5).

## 1. The answer

1. **The core is sound, and the last four slices mostly reused it.** One config engine, one plan/apply, one settings resolver,
   one job queue, one outbox, one formula language, one clock, one stage.
2. **Duplicated code is no longer the main cost. Fan-out is.** The four reporting commits added 123,000 lines. About 40% is
   product code. About 27% is generated files and recorded fixtures, 14% tests and 11% contracts. Hand-written create, read,
   update and delete code is about 11,700 lines in all of kn-core, under 3% of it.
3. **So the largest gains are in how the next feature is built** (section 5): declare a table once, let the shared UI core draw
   a list of any platform resource, and give the CLI the generated commands that kn-mcp already has.
4. **Forms, PDF templates, emails and reports are two document families and should have one editor session** (section 2).
5. **Security can be simpler in how it decides, not in what it protects** (section 3).
6. **Expect fewer rules to keep in step, more than a much smaller codebase.** Stages 1 to 5 still remove very roughly 20,000
   to 30,000 lines of product code, which is less than one reporting slice added. Separately, about 410,000 lines are old
   evidence or duplicated contract text, 11.7% of the tracked text, and can leave git with no effect on the product.

## 2. One authoring system

**Target, unchanged**

| | Screen document (`view.v1`) | Content document (from `document-template.v1`) |
|---|---|---|
| Used for | pages, dashboards, record forms, report layouts | PDF templates, designed forms, email bodies, rich text |
| Drawn by | `kn-ui-core` on web, Apple, MCP, and now on paper | the Typst renderer for paper, a small HTML renderer for email |
| Turned on or off by | the component catalog | a **profile**: `paper`, `form`, `email` or `text`, each a closed list of allowed blocks |

**Done since the first version:** one stage and one undo for the view and report builders; chart geometry once, in Rust, with
the TypeScript copy deleted; one spreadsheet writer, and CSV through the list export's writer; one way to attach a file to mail.

**Still to do**

| # | Change | Lines (net) |
|---|---|---|
| A1 | **One edit session for the six editors.** Save with conflict check is written 5 times, the leave guard 5, tab drafts 2, undo 2. PDF and form template editors have no undo, draft or leave guard. The report builder's store wins | about −200, and three editors gain undo and drafts |
| A2 | **One filter and condition editor.** The list's (509 lines) and the report builder's (1,023) write the same condition. The report builder hardcodes comparisons per field type; the list reads them from the served schema (checked) | about −200 |
| A3 | One outline for the view and report builders. Delete the view builder's own history list, which repeats the config history one | about −200 |
| A4 | **One value formatter on the server.** The document renderer and the report files crate each format numbers, dates and money. The newer one follows the shared format contract | −350 to −400 |
| A5 | Rich text lowered for Typst once, and one page-picture preview on the web (written 3 times) | about −170 |
| A6 | **Designed forms as the `form` profile** (p6/18 part B, not built: still the one spec to amend). It plans its own copy of 14 blocks the PDF template already has | avoids a copy |
| A7 | **Email bodies as the `email` profile**, with a visual editor and preview. Raw HTML stays as an escape hatch | adds capability |

All editors on one shell now costs about 1,250 lines out and 640 in. A4 and A5 rebuild the 38.9 MB renderer file, so do them
together.

**Stays separate:** the signing and evidence path, placing fields on an uploaded PDF, the report data engine, the flow graph,
the report's own writer to Typst, and report versions (owner-only and deleted on erasure, the opposite of config history).

## 3. Security

Row-level security, profile permissions and row conditions answer different questions. They are not three copies of one policy.
All six items below are still true on `main`; none was fixed.

| # | Change | Why it is safe | Lines |
|---|---|---|---|
| S1 | **One "may this profile do this" rule.** It exists twice and the copies have drifted: the second lacks the modules-only write rule (checked) | Record reads and writes already use the first copy. No data leak was found | −500 to −650 |
| S2 | **Remove the Cedar policy engine.** Rust computes each answer, stores it in Cedar, then asks Cedar for it. Nobody writes policies, and its field check is called only from tests (checked) | Old and new run side by side over the full permission matrix first | −800 to −950 |
| S3 | **Remove the edge's per-tenant policy file.** The edge already holds the caller's permissions | The edge check itself stays, as one function | −1,050 to −1,350 |
| S4 | **Fewer hand-kept access tags.** 461 agent and 508 tree operations carry three tags each. Only 68% of tree tags and 40% of agent tags follow from the caller class, so one tag cannot replace three. The saving is in the scripts and six generated tables | A missing tag still fails the build | less than the first version's −500 to −700; not re-estimated |
| S5 | **One sharing model.** Report schedules reused the report one. Record shares and groups are not built and should reuse it too | A direction on paper | avoids a second engine |
| S6 | Later: **cache permissions by version.** Every request already reads the current version, yet losing NATS makes core answer 503 for every tenant (checked) | An entry keyed by version cannot be stale. Needs CLAUDE.md rule 3 amended | −700 to −900 |
| S7 | New: **one function that opens a kept, sealed result.** Five report stores share the seal and the fingerprint, but "open, compare, refuse" is written at five places | The check can no longer be skipped by a sixth store | −250 to −400, +120 |

**Never weakened:** row-level security and `TenantTx`; field security on every read path; fail closed; the second check inside the
write transaction; the org-tree check at both edge and core; two-sided delegation; revocation speed.

## 4. Defects found on the way

Found by reading. Fix these whatever happens to the rest. D1 to D7 were re-checked on `main` and are all still there.

| # | Defect | Checked |
|---|---|---|
| D1 | **Anonymizing a user is written three times, and the gap grew.** An erasure request redacts audit rows, writes a tombstone and deletes stored report data, now six kinds of it. An org-node purge and an expired signup do none of that | yes |
| D2 | **AI call records can outlive their retention setting.** The daily job deletes at most 500 calls and 500 recordings per tenant | yes |
| D3 | **Calculation-run clean-up can stall.** It takes the oldest 200 each day, and runs it must skip stay at the front | yes |
| D4 | **Ended first-password and admin-reset links are never cleaned up**, except when the user is erased | yes |
| D5 | **The connector webhook receiver reads the body before it looks up the receiver or checks signature headers**, and has no per-tenant limit, unlike the flow receiver. The body is capped at 262,144 bytes by default, so it is the order and the missing limit, not an unbounded read | yes |
| D6 | **An assigned form page appears not to apply on Apple** when a form opens by route | in part |
| D7 | **Flow branches compare numbers as floating point**; documents, forms and report alerts use exact decimals | yes |
| D8 | New: **a flow draft stays in the browser tab after sign-out.** Sign-out clears drafts under one key prefix; the flow designer's key is outside it. The draft is keyed by user, so the next person is not offered it | yes |
| D9 | New, small: the table of deleted schedules (`report_schedule_gone`) has no clean-up by age | no |

## 5. Where a feature's cost goes

The second pass measured reporting as a sample of one feature.

| Where | Product lines added | Note |
|---|---|---|
| Backend (the Rust services) | about 35,000 | about 2,900 of it is hand-written create, read, update, delete |
| `@kn/blocks` (React) | 16,220 | about 14,500 is screens that exist on the web only: the builder, schedule screens, reporting setup |
| `kn-ui-core` (shared core) | 5,438 | reaches web, Apple and MCP |
| kn-apple | 1,330 | drawing only |
| kn-cli | 1,130 | hand-written |
| kn-mcp | 55 | its tools are generated from the contracts |
| Recorded fixtures and generated files | about 33,000 | committed |

The renderers are thin, and the generic record path is used where it fits. Five changes would make the next feature cheaper.

| # | Change | What it removes | Lines |
|---|---|---|---|
| F1 | **Declare every tenant table once**, as data, beside the system collections: the person column, the expiry column and its setting, the node column, what erasure does, whether content is sealed. Retention, anonymize, erasure, node purge and the test lists read it. 174 of kn-core's 292 tables are not collections. One report table is named in 7 hand-kept lists in 3 crates, and anonymize gained a hand list of ten deletes (checked) | D1 as a class: a table cannot be forgotten. An undeclared table fails a test | −900 to −1,400, with stage 5's retention row |
| F2 | **A platform operation as a view source and a row action.** A module's own route can already feed the shared data table and its row actions, from metadata. The platform's own resources cannot, so schedules hand-drew five lists in React | Those lists now, and later Setup's hand-written admin lists (the first pass put those at 1,500 to 2,500 lines). They would also appear on Apple and MCP | about −800 now |
| F3 | **A contract-driven CLI command.** kn-mcp got reporting for 55 lines. The CLI bundles the same generated operation list and uses it for one verb. About 14 of its 32 hand-written verbs are a single call. Downloads, waits and name lookups stay | Most per-feature CLI code | −900 to −1,200 |
| F4 | **Generic routes for the common shapes:** one route set for a person's own rows (three copies today, and reporting added four resources beside them); "POST starts work, GET polls" through the generic create with a hook, as flow runs and bulk jobs do (13 families do it by hand); one JSON:API body reader and list helper (18 hand parsers, 28 paging sites) | Apply to new specs first. Convert built reporting code only when it is open anyway | −2,500 to −3,500, +600 |
| F5 | **One registration per block.** Adding a block means 16 hand-edited places and 14 regenerated files. The core holds ten hand-kept match tables | Edits per block | not estimated |

F1 and F4 touch security paths. F2 has one open design step: how the core learns which operations a caller may use.

**A rule for new specs.** The spec template does not ask what a slice reuses. Add one line per resource: which generic path it
uses (system collection, config kind, personal rows, job resource), or the reason it cannot. The reviews against `main`
before the build caught four of the six problems the first version named; keep them as standing practice.

## 6. The plan

Each stage can stop without leaving the system half changed. The Phase 6 gate is still open (kelta-io/kn-dev#1281): stage 0 can
start now, and code stages should wait for it or accept another gate run.

### Stage 0. Direction on paper (small, now)
- Amend p6/18 part B to the `form` profile (A6).
- Point the unscheduled record-shares and groups rows at the report sharing model (S5).
- Add the reuse line to the spec template (section 5).
- Take section 7.3 off the list.

### Stage 1. Fix, delete, get a safety net (small, low risk)
- Fix D1, D2, D4, D5, D8 and D9. D3 goes with Q9. Each fix is also the merge: one anonymize function, the shared retention
  engine, one link clean-up, one webhook receiver.
- S1, one permission rule.
- Delete dead code: the TypeScript view validator (1,827 lines, checked; only its own tests and re-exports use it, p2/46 ordered
  it deleted, and both p11/04 and p11/07 added rules to it), and three more TypeScript helpers with no caller.
- Delete `metric-drivers`: same answer and shape as `report-drivers`, and no screen uses it (about −600 with tests).
- Take evidence and duplicated contract text out of git: gate result dumps (269,836 lines), the whole core package embedded as
  "examples" in its own schema (111,478), and schema snapshots (28,231). Keep a summary and a digest.
- **Make the nightly run green, then run all acceptance suites in it.** Nightly has no pass in its last 50 runs and the gate 3
  in its last 100 (checked on GitHub, 1 January). Nightly still runs 1 of 16 browser suites. Reporting's 186 gate cases have
  no gate run recorded in the tree. Every later stage needs this net.

### Stage 2. Authoring (medium)
A1 to A5, then A7. A6 when p6/18 part B is scheduled.

### Stage 3. Simpler authorization (medium, every PR reviewed by Craig)
S2, then S3, then S4, and S7. Afterwards, split the security crate so that review covers security code: about 24,000 of its
41,000 lines are config, screens or routes.

### Stage 4. Finish the shared UI core (large)
- F2, the operation source, first: the rest of this stage builds on it.
- Move the detail, form and tree pages to the shared core and delete the React versions: 6,000 to 7,400 lines. Today a
  collection's metadata decides which of two form engines a person gets (checked), and no spec owns finishing this.
- Resolve "which page does this route show" once, in the core. This fixes D6.
- Replace the 39 near-identical config editor views with one. Turn the simple bespoke Setup screens into ordinary lists and
  forms, including the new reporting setup screen (about −400).
- Say a schedule in words once, in the core. It is written three times: web, CLI, core (−120 to −160).
- F5, one registration per block.

### Stage 5. Merge the backend twins (medium, independent PRs)

| Merge | Lines |
|---|---|
| F1: tenant tables declared once; retention, anonymize and erasure read the declaration. Report retention is hand-written and went from 4 tables to 7 | −900 to −1,400 |
| F4: personal rows, job resources, one body reader | −2,500 to −3,500 |
| F3: the contract-driven CLI command | −900 to −1,200 |
| Three delivery workers in kn-notify into one. Push and channels still differ by one line (checked in the first pass, re-read in the second). Reporting had to add one column to all three tables | −500 to −800 |
| New: the schedule queue onto the job queue. Schedules re-implement claiming, tries, backoff and crash recovery in 556 lines, because the job queue has no per-kind limit and no "defer without counting a try". Give it both | −200 to −300 |
| Metrics onto the report engine: serve a metric result as a one-data-set report, and write a metric's measure and filter in the report's shape. Security path, high risk, so after stage 3 | −600 to −750 product |
| Web and email domain verification | −600 to −1,100 |
| Member and node quotas | about −900 |
| Audit hooks declared on the collection | −600 to −800 |
| Six copies of "one-time link, sealed mail, audit", and the token minting copies | −700 |
| The identity re-check protocol that carries one yes/no value | −600 to −900 |
| Shared start-up code for the module services. Skip it for any service moved by Q5 | −700 to −900 |
| Per-minute budget tables (eight, plus one in-memory limiter the first version missed), formula caches | about −350 |

`_aggregate` keeps its route and its builder: merging it would save about 100 lines on the busiest read.

### Stage 6. Larger changes, each its own decision
Q3 to Q7 and Q9 to Q11 below.

## 7. Features to remove

Sections 1 to 6 keep every capability. This section does not: each row takes something away, so each is Craig's decision.
**How use was judged:** the last recorded production use of today's Kelta (kept in git history), the configuration of a planned
tenant, its written list of platform needs, and the manifests of the modules outside this repository. "No recorded use" on an admin
route is weak evidence; an empty table is strong evidence.

**Phase 10 mostly stays.** It has no production use because its tenant has not moved. That tenant already configures lifecycles,
seal rules, range keys, money, ledgers, atomic writes, typed ids and calendars. Its needs list also asks for lookups and decision
tables, defined fields, the LLM step, connectors, analytics extraction, key management, erasure and node reach.

### 7.1 Built, recommend removing

| Feature | Why | Lines (estimate) | What stays |
|---|---|---|---|
| **Calculation runs** (p10/06) | The one module that would use them keeps its own runs. Reporting does not use them | about 6,000 | Flows, jobs, the module protocol |
| **Data snapshots** (p10/07), together with calculation runs | Besides runs, only an optional link on a generated document uses them. Reporting does not | about 3,700 | Record history, seal rules |

- **Calculation runs need two helper moves first, not one.** Reports use the shared hash helper, and seven report files, defined
  fields and connectors use its "act as this person" helper (checked).
- That module's needs list still asks the platform for a "deterministic run primitive". **Decide before its run phase is built:**
  either it adopts p10/06, or p10/06 goes. Removing it also removes defect D3, so do not fix D3 first.
- The reporting spec names snapshots as a possible later source for "as of month end" reports. If you want that, keep snapshots.

**JavaScript extensions stay** (Craig, 2027-01-01): they are to be the simple way to add logic without writing a module.
Earlier drafts of this plan recommended removing them. What follows from keeping them:

- **Today a JavaScript extension reaches a tenant only inside a module.** It is a capability in a module's manifest, installed
  with the module (p4/11). Nothing in the tree uses one.
- **The part that works without a module is not built.** Tenant scripts were planned on this runtime from Phase 3 (p3, Q2):
  a script step in a flow, and a script on a record's save. The flow engine knows the `script` step kind and refuses to run it.
- So the engine earns its place once that slice is built. Its four inventory rows stay on the list (7.3), and Q6 asks when.

### 7.2 Two features, one job: keep one

| Keep | Retire |
|---|---|
| Operation plans (p8/06): a person approves what an agent or token proposed | The separate approval by digest: `config/approvals`, `kelta approve --digest`, `kn config approve`. An operation plan already wraps a config plan. It must first accept a plan made by CI with a token |
| `report-drivers` (p11/03) | `metric-drivers` (p8/09), in stage 1 |

### 7.3 Approved or planned, not built: take off the list

- **Tenant database** (p8/01), with its six draft test files. Nobody due to move needs it, and it would add a second storage path
  to every tenant-isolation rule.
- **Five inventory rows another feature already covers:** `core.query.openapi`, `core.identity-data.anonymization`,
  `dataops.csv-import`, `core.metadata.schema-history`, `core.authz.delegated-admin`.
- **Seventeen `later` rows with no recorded use, or that only served today's Kelta:** `core.authz.custom-rules` (goes with Q2),
  `core.tenancy.config-health`, `core.tenancy.bootstrap-token`, `environments.promotions`, `environments.snapshots-diff`,
  `external-data.materialize`, `mcp.admin-api-spec-tools`, `dataops.dedup-merge`, `files.image-transforms`,
  `files.media-fields`, `identity.saml-slo`, `identity.sms-otp`, `campaigns.tracking`, `alerting.alert-latency`,
  `alerting.synthetic-events`, `observability.user-activity`, `observability.legacy-redirects`.

Earlier versions also listed the four `core.scripts.*` rows here. They stay: they are what lets a tenant add logic without a
module (7.1), and one of them, the script step in flows, has recorded use.
All 22 rows are unchanged on `main`. This deletes almost no code. It stops 22 features from being built by default.

### 7.4 Worth a question, not a recommendation

- **The Apple app** (about 20,700 product lines, 38 commits in 30 days). It is the largest optional piece. About 65% of it is
  the renderer, and under 3% repeats logic of the shared core, so it is not wasteful; the question is only whether it is used.
  The planned tenant builds its own mobile apps. See Q11.
- **Older MCP protocol versions.** Four versions are served. Count them in the request log, then drop what no client sends.

### 7.5 Looked unused, keep

Bulk jobs (the planned tenant's imports, and p8/26), the git connector (in use), sandboxes, approvals, public photo intake
(approved 30 December for a tenant move), push, node reach, outbound webhooks and record shares (both still unbuilt), and Setup's
record browser (about 100 lines over the normal list).

## 8. Decisions for Craig

| # | Question | Recommendation |
|---|---|---|
| Q1 | Amend p6/18 part B, add the reuse line to the spec template, and keep the review against `main` before every build? | **Yes.** The review is what kept reporting from copying the stage, the clock and the UI core |
| Q2 | Will tenants write their own access policies soon? | If not, **remove Cedar**. If so, keep it for those policies only |
| Q3 | Replace the rate-limit ledger (11 tables, a Postgres C extension, a clock-recovery design) with one row per key? | **Yes.** Limits still work. Exactness across clock jumps goes, and a retried request may count twice. Reverses your 6 Nov decision. Check daily guest budgets first |
| Q4 | Allow version-keyed caches (S6, amends rule 3)? | **Yes, after stage 3** |
| Q5 | Fold observability, files, MCP and notify into core's process? | **Pilot observability only**, then decide. Edge stays separate. Identity is a separate question |
| Q6 | JavaScript extensions stay (decided 1 January). When is the tenant scripts slice built, so that one can be added without a module? | **Write one spec for it now and schedule it with the next phase.** Until then the engine is kept and no tenant can use it without a module. Let that spec decide which of the four script rows it covers |
| Q7 | Squash the 247 migrations and delete one-off repair steps? | **Yes, once, just before the first tenant moves.** Staging and dev databases must be reset |
| Q8 | Should a node purge and an expired signup also redact audit rows, write a tombstone and delete stored report data (D1)? | **Yes to all three** |
| Q9 | Calculation runs: does the out-of-tree module adopt them, or do they go, with data snapshots? | **Remove both**, unless that module will adopt them or you want "as of" reports. Decide before its run phase starts |
| Q10 | Take the tenant database and the 22 rows off the list (7.3)? | **Yes** |
| Q11 | Will a tenant or your own team use the Apple app in the next six months? | If yes, keep it. If not, **pause it**: keep the code, stop requiring each screen change to reach it |
| Q12 | Build F1 and F2 before the next large feature, or after it? | **Before.** They are what make the next feature cheaper, and each later feature adds tables and screens to convert |
| Q13 | Move built reporting code onto the generic routes (F4), or only new code? | **Only new code**, and reporting when it is open anyway. It is a security path and the gain is modest |

## 9. Looks redundant, right to keep

- Lifecycles, approvals, flows, validation rules: different moments, one formula engine.
- Job queue and scheduler: layers. Connectors and API operations already share the sender.
- Record history, config history, the audit log, and report versions; rollups and reports; documents and uploaded files.
- Tenant, sandbox, org node, customer.
- Every sign-in method, and identity's own pages before sign-in.
- Member and admin MCP addresses. The module protocol for modules outside this repository.
- **From reporting:** schedule runs and deliveries as their own tables (what an owner may learn about another person's delivery
  is a per-row rule); the alert condition, which is 295 lines, and as a formula would save about 100 of them; delivery files beside report
  files; a saved list view beside a report's record set; `EXPORT_REPORTS` beside `EXPORT_RECORDS`; the report SQL builder
  beside the list's.
- The alerting module: it watches things outside the platform and needs only the send port. No overlap with report alerts.
- Two renderers (the MCP view is the web's), Swift Charts, sign-in on three platforms.

## 10. Not covered

- The code of modules in other repositories: alerting, billing, support, campaigns. Check them before changing a port they call.
- Handlers in kn-identity, kn-notify, kn-files, kn-mcp and kn-edge were not counted in section 5. Identity and edge have no
  change since the first pass.
- Most Swift view bodies, connected-app scopes, custom-domain certificates, the 320,000 lines of recorded UI fixtures.
- Cost to the acceptance suites of each stage. Stages 3 and 4 will change many cases.
- Removal was checked by reading callers and configuration, never by a trial deletion. Staging use was not checked.
- D6 and D9 were read, not run. F2's permission step and F5's size are not worked out.
