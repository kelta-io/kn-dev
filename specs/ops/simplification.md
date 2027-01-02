# Simplification and completeness plan: fewer mechanisms, same capabilities, and one path from idea to production

> **Status:** 📝 Proposal, third version, 2027-01-01. Only Q1, Q9, Q14 and Q17 (section 8) and step C1's spec are decided. Stage 2 is built as [p8/45](../p8/45-one-authoring-system.md); its PR waits for Craig's review. Stage 1 is built (section 6, "What stage 1 did"); no other stage is.
> **Source checked:** kn-dev `main` at `5700f045f`, by reading. Nothing was built or deleted. Part two also ran
> the published images locally.
> **Evidence:** the first pass, eight area reviews at `9f2b65e48`, is in [`reports/simplification/`](../../reports/simplification/).
> The second pass, eight reviews at `5700f045f`, is in [`reports/simplification/second-pass/`](../../reports/simplification/second-pass/).
> Where the two disagree, the second pass is right. Each finding has file and line.
> "Checked" below means the lead reviewer also opened the code. Everything else rests on an area review.
> Part two (sections 11 to 16) asks whether the features make a complete solution, and how Setup should change.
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

7. **Completeness comes before size.** The engines are sound, but the path from a developer's change to production, the restore, the
   upgrade and Setup have open joints (part two). Steps C1 and C2 in section 15 go before stages 2 to 6.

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

Seen on a running stack, all small:

| # | Defect | Checked |
|---|---|---|
| D10 | **Calendars cannot be created or edited from their own screen:** New links to the same page | tested |
| D11 | "Request" and "Endpoint requests" on the Setup page are dead links | tested |
| D12 | In the Add field panel, a missing display name leaves the error out of view, so Add field appears to do nothing. The optional "Applies when" formula is labelled "(required)" | tested |
| D13 | `kn config plan` prints only a code, such as `TREE_INVALID` or `IN_USE`. The server had sent the file and the reason | tested |
| D14 | One readiness report in this public repository links a private dashboard host, against rule 0 | yes |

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
- Amend p6/18 part B to the `form` profile (A6). Done with p8/45's spec.
- Point the unscheduled record-shares and groups rows at the report sharing model (S5).
- Add the reuse line to the spec template (section 5). Done with p8/45's spec.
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

**What stage 1 did** (one PR, 2027-01-01):
- **Fixed:** D2, D4, D5, D8 and D9. D1 goes with the data safety spec (p8/44, slice 44d), which rewrites that erasure path.
- **S1:** one rule, `access::decides` and `CollectionAccess::may_write`. What `/api/me/permissions`, a config plan and a
  module's consent say about a collection only modules write is now what the gate does.
- **D5 is a limit, not one receiver:** the connector receiver verified with no bound on deliveries in flight. Both receivers
  now take a slot from one type (`kn-core/src/inbound_slots.rs`) before they read a body. Their checks stay apart: each has
  its own signature schemes and answers.
- **D9:** a deleted schedule's row goes with its runs. One that somebody stopped stays, because the stop holds for a later
  schedule of the same report (p11/06 R19).
- **Found on the way:** the wrapper around every view's record actions dropped the page's drafts, list density and org node,
  so kept report drafts, the question before leaving, density and filters by the person's own node did not work in a view.
- **Deleted:** the TypeScript validator and four helpers, `metric-drivers`, the embedded examples and the schema snapshots.
  One screen did use the validator, the builder's upgrade dialog; it now asks the server.
- **Kept:** the gate result dumps. `parity.yml` reads them, so they are marked as generated instead (`.gitattributes`).
- **Nightly:** its two failures are fixed. It does not run every suite: the gate does, on both topologies, and passed on
  `main` on 1 January after 9.5 hours. A nightly with all suites needs the gate to be much faster first.

### Stage 2. Authoring (large: one PR)
Specified in [p8/45](../p8/45-one-authoring-system.md): A1 to A7, designed forms (p6/18 part B) included, in one PR. Decided by Craig on
2027-01-01: blocks with a preview for mail, with HTML kept; designed forms now; a conflict offers "theirs or mine". The PR
waited for the Phase 6 tag, set on 2027-01-02, because that gate covers PDF templates and forms.

**What stage 2 did:** built, 2027-01-02. What it changed in its spec is in p8/45 §9.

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

The removal of both is specified in [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md).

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
| Q1 | Amend p6/18 part B, add the reuse line to the spec template, and keep the review against `main` before every build? | **Decided 2027-01-01 for p6/18, as recommended** ([p8/45](../p8/45-one-authoring-system.md) §5). **Yes.** The review is what kept reporting from copying the stage, the clock and the UI core |
| Q2 | Will tenants write their own access policies soon? | If not, **remove Cedar**. If so, keep it for those policies only |
| Q3 | Replace the rate-limit ledger (11 tables, a Postgres C extension, a clock-recovery design) with one row per key? | **Yes.** Limits still work. Exactness across clock jumps goes, and a retried request may count twice. Reverses your 6 Nov decision. Check daily guest budgets first |
| Q4 | Allow version-keyed caches (S6, amends rule 3)? | **Yes, after stage 3** |
| Q5 | Fold observability, files, MCP and notify into core's process? | **Pilot observability only**, then decide. Edge stays separate. Identity is a separate question |
| Q6 | JavaScript extensions stay (decided 1 January). When is the tenant scripts slice built, so that one can be added without a module? | **Write one spec for it now and schedule it with the next phase.** Until then the engine is kept and no tenant can use it without a module. Let that spec decide which of the four script rows it covers |
| Q7 | Squash the 247 migrations and delete one-off repair steps? | **Yes, once, just before the first tenant moves.** Staging and dev databases must be reset |
| Q8 | Should a node purge and an expired signup also redact audit rows, write a tombstone and delete stored report data (D1)? | **Yes to all three** |
| Q9 | Calculation runs: does the out-of-tree module adopt them, or do they go, with data snapshots? | **Decided 2027-01-01, as recommended** ([p8/44](../p8/44-data-safety.md) §5). **Remove both**, before any tenant's real data moves in. Spec: [p8/46](../p8/46-remove-calculation-runs-and-snapshots.md) |
| Q10 | Take the tenant database and the 22 rows off the list (7.3)? | **Yes** |
| Q11 | Will a tenant or your own team use the Apple app in the next six months? | If yes, keep it. If not, **pause it**: keep the code, stop requiring each screen change to reach it |
| Q12 | Build F1 and F2 before the next large feature, or after it? | **Before.** They are what make the next feature cheaper, and each later feature adds tables and screens to convert |
| Q13 | Move built reporting code onto the generic routes (F4), or only new code? | **Only new code**, and reporting when it is open anyway. It is a security path and the gain is modest |
| Q14 | Finish steps C1 and C2 (section 15) before any tenant's real data moves in? | **Decided 2027-01-01, as recommended** ([p8/44](../p8/44-data-safety.md) §5). **Yes.** They cover data loss on restore, an unproven upgrade, and lifecycles and approvals people cannot use |
| Q15 | Redesign Setup around objects, people, flows, connections and releases? | **Yes, in two PRs first:** repair the generated form, then prove Objects and Integrations |
| Q16 | Is a feature "a git branch and a sandbox", with no change-set object of our own? | **Yes.** It is also what the git connector and sandboxes already assume |
| Q17 | When does "no expand/contract before production" end? | **Decided 2027-01-01, as recommended** ([p8/44](../p8/44-data-safety.md) §5). **The day the first tenant's data is imported.** From then on a check refuses a one-step breaking migration |
| Q18 | Should a sandbox get realistic data? | **Seed data now, masked copies later.** Masking is what other platforms value most, but it needs G5 first and a tenant that asks |
| Q19 | How far do approvals go now? | **Notice and reassign now.** Deadlines, groups and stand-ins when a tenant needs them |
| Q20 | Build whole-tenant export and deletion (O6) before a contract asks for it? | **Specify it now, build it with the first contract that needs it.** It is large |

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

# Part two. Is it a complete solution?

Craig asked (1 January) whether every feature adds up to a product a company can deploy, build on, release, upgrade and run each
day, and whether Setup should be redesigned around use cases. Seven reviews followed one person each through the specs and code:
[`reports/simplification/completeness/`](../../reports/simplification/completeness/). The lead reviewer also ran `main`'s published
images on a laptop and worked through Setup as an administrator. "Tested" below means seen there.

## 11. The answer

1. **The engines are complete. The joints between them are not.** One plan/apply, one module protocol, one job engine, one audit
   chain, signed calls and secrets handling are sound, and no review asks to replace any of them.
2. **No feature can yet go from a laptop to production on one documented path.** Each piece was built alone: sandbox, git,
   environments, modules, reference data, approvals. Most of the fix is joining them.
3. **The two most dangerous days have no procedure:** an upgrade with real data, and a restore.
4. **When something fails or waits, nobody is told.** That covers flows, jobs, imports, connectors and approvals.
5. **Yes, redesign Setup, as views over blocks that exist and not as new code** (section 14). Craig's reading is right: of 50 core
   menu entries, 29 follow a table and 9 follow a job.

| Journey | Verdict | What breaks it |
|---|---|---|
| Install in production | Not complete | No production manifests or guide in the repository; no platform release has ever been tagged |
| Build a feature | Works, in pieces | Setup, sandbox and CLI each work. No page joins them, and sandboxes hold no data |
| Save to git | Partly | A sandbox's save compares with today's base branch, so it can propose deleting a colleague's merged work |
| Promote to another environment | Partly | Addresses, issuers and approvers cannot differ per environment; modules and calendars do not travel |
| Apply to real data | Partly | Atomic and digest-bound, but the plan does not say which rows a change affects |
| Undo | By hand | Revert in git, or item by item. Dropped data is gone. No platform we compared has a data-safe undo either |
| Upgrade the platform | Not proven | No test from one version to the next; one failed tenant keeps every new pod out of service |
| Back up and restore | Missing | No runbook, and the files clean-up deletes attachments after a restore in the wrong order |
| Ship a module | Inside complete, outside not | No local loop, no CLI, and installs are outside git |
| Onboard a company | Partly | Imports cannot link records; no bulk invite; no first-run guide |
| Run it each day | Partly | Good logs and retries, but no alerts and no one place to look |
| End a contract | Missing | A tenant can be neither exported nor deleted whole |

## 12. How a developer takes a feature to production

**Target.** A feature is **a git branch and a sandbox**. Do not build a change-set object: git already is one (Q16).

| Step | Today | To make it one path |
|---|---|---|
| 1. Start | Create a sandbox; the copy has no data. Or start a local stack, which compiles for 16 to 28 minutes by its own document | The sandbox records the commit it came from and can load a seed folder. The quick start pulls published images |
| 2. Build | Setup, files or an agent | Nothing to add. The sandbox page lists what changed since the copy |
| 3. Save | One rolling pull request for the whole workspace. It carries the developer's email as the identity flows run as | Commit only the changes, on the recorded commit, and let git merge |
| 4. Review | The pull request lists steps by type and key | It also says which rows are affected, which values would be lost, and what the target lacks |
| 5. Test | Decision tables have tests, and the shared workflow does not run them | Run them. Then let validation rules and lifecycle guards carry tests the same way |
| 6. Apply to test, then production | Works, with a reviewer and a person's approval for destructive steps | Values per environment are marked. Modules are named in `requires` |
| 7. Carry data | No step exists | Seed rows travel beside the tree. Large fills run as a bulk job named in the pull request |
| 8. Clean up | – | The old field goes in a second, later pull request |

**What happens to real data, tested on a local stack**

| Change | Result |
|---|---|
| Make a field required | Saved at once with no warning. Existing records stay empty and break the rule |
| Change a field's type | The plan says `replace (destructive)` and holds a count it does not print. A script cannot apply it; a person must approve. By the code, every value in the column is then lost |
| Rename a field | Not possible in Setup. In git it is a delete and a create, so the values are lost |
| Delete a field in use | Refused, and it names the user. Good, but only after you press Delete, and with no record count |
| Change an object's ID prefix | Refused, and the table is safe. One review had read this as data loss. The message does not explain itself |

**The rule to write down:** add the new field, fill it, switch to it, then remove the old one in a later release. Modules and the
platform's own migrations need the same rule. `No expand/contract before production` is right today and must end on a date (Q17).

**Modules.** The service, plan, consent, upgrade merge and uninstall are good. Four joints are open: installs and versions are not in
the config tree, so a promoted tree fails without saying "install module X"; one service serves every installed version, and its calls
do not say which; there is no supported way to run a module beside a local platform; and nobody is told when one fails. The README
and roadmap still promise module micro-frontends, which p4/16 removed.

**Which tool for which job** is written nowhere. Two reviews drafted it. Stop at the first line that does the job: a field, rule or
formula; a flow with decision tables; a script step in the flow (being specified); an API or connector; a JavaScript hook inside the
save; a module with its own service. Configuration that many tenants reuse without code is a bundle.

## 13. Do the features fit together?

Review 6 checked 49 features against 13 things each should take part in. Whatever is *declared* once (export, plan, history, audit,
CLI, agent tools) is nearly complete. Whatever must be *built per feature* is patchy: 18 of 49 have a screen made for the job, and
none has a guide for an administrator. Merge none of the features; join these.

| # | Gap | Smallest fix | Size | Checked |
|---|---|---|---|---|
| G1 | **No screen can move a record through its lifecycle**, and direct edits of that field are refused. Lifecycles cannot be used by people | Buttons on the record page from the `meta.transitions` the server already sends, in the shared core so Apple gets them | M | yes |
| G2 | **An approver is not told that an approval waits.** No reassign, no stand-in, no deadline | Copy the task-assignment notice. Let an administrator reassign. Deadlines and stand-ins later | M | yes |
| G3 | **Nobody is told that a flow, job, import or connector failed**, and no such event for flows and jobs can start a flow | Two events, one grouped notice to administrators, and a list on the Setup home. Scheduled reports already do this: copy them | M | in part |
| G4 | **Values per environment are built but not marked.** No collection marks a field | Mark addresses, issuers, redirect addresses and `runAs`. A test lists every such field that is not marked | M | yes |
| G5 | **A sandbox can mail real people.** kn-notify has no notion of a sandbox | One delivery mode, `live`, `members only` or `capture`. Sandboxes default to members only | M | yes |
| G6 | **Erased personal data stays in snapshots** | Call the redaction that exists: only a test calls it. Removing snapshots (Q9) also closes this | S | yes |
| G7 | **Clean-up is off and no screen says so.** 13 of 16 dry-run switches are on by default, which makes the erasure report's limits untrue | One clean-up page: what would go, and a button to arm it. The erasure report says "not armed" | S | yes |
| G8 | **A flow cannot wait for an approval**, though two specs say it can | `wait` on `approval.submit`, with the durable wait the AI review step has | M | yes |
| G9 | **Imports cannot link records.** A reference cell needs the other record's internal id | Accept `field.uniqueField` as a column, then a mapping step, then bulk invite | M | no |
| G10 | **No restore for ordinary records**, and no answer to "why can't this person see it?" | Open the existing revert to records with history; an Access panel on the person's page | M each | no |
| G11 | **A leaver breaks automation quietly.** Flows that run as them fail at the next event | "Before you deactivate" on the person's page: flows, jobs, approvals and reports that depend on them | M | no |
| G12 | **Calendars, rates and defined fields have no history and no way to travel** | Write versions for them; let seed data update by key, with a plan | M | no |
| G13 | **Flows can ship in any module package**, though p4/03 refused that because a flow can run as someone else | Limit it to the platform's own modules, or show it in the consent | S | no |

**Running the platform**

| # | Gap | Smallest fix | Size | Checked |
|---|---|---|---|---|
| O1 | **Restore.** No runbook. Every 15 minutes the files clean-up compares up to 100 stored attachments per tenant and marks those whose object is missing or different for deletion | One runbook and one finishing command. The clean-up stops and reports when many objects are missing | M | clean-up yes |
| O2 | **Upgrades are unproved** | Tag releases. Test the previous release with data → migrate → restart an old pod → new pods → roll back | M | no tags: yes |
| O3 | **After `migrate`, an old pod that restarts never becomes ready.** One tenant's failed package keeps every new pod out | Accept a newer installed package, as the schema check does. Close only the failed tenant | S–M | first half |
| O4 | **NATS state has one copy and no setting for more**, and losing NATS closes authorization for everyone | One replica setting. S6 removes the second half | S | yes |
| O5 | **No production manifests, install guide, alert rules or operator dashboard** | Publish staging's shape as a generic folder that staging then uses; one guide; one rules file | M | files: yes |
| O6 | **A tenant cannot be exported or deleted whole** | Extend the org-node offboarding to the whole tenant | L | no |
| O7 | **Each idle tenant runs about 8,300 jobs a day**, counted from the seeded schedules. The load was not measured | Queue the every-minute sweeps only when there is work | M | no |
| O8 | **The recovery runbook names `kn ui reset` and `kn config refresh`, which the all-in-one binary lacks** | Add them, and test that every command in a runbook exists | S | yes |
| O9 | Two shared secrets cannot be rotated without stopping everything; the operator has no way into a tenant for support | Accept a current and a previous value; a time-limited grant from the tenant's administrator | M each | no |

Two earlier recommendations gain weight. **Q3** also removes a Postgres C extension that ordinary managed Postgres does not offer.
**S6** also ends NATS as a single point of failure for every tenant.

## 14. Setup, redesigned around the work

**What is wrong, as seen**
- **The generated form is the worst part, not the menu.** A new lifecycle asks the administrator to type the object's name, and its
  states go into a text box. Approvals and connectors are the same. On the 17 generated editors, 37 of 42 structured fields are raw JSON.
- **No system field has a label.** All 1,335 fields of the 120 system collections lack a display name, so screens show `displayName`,
  `isSystem` and `profileId`. Every record page shows `createdAt`.
- **Help is written for us.** 262 field descriptions and 353 setting descriptions cite spec or rule numbers. Permissions do too.
- **The menu follows features.** 58 entries in 8 groups, 21 of them under Administration. Users and People are two menus over one
  collection. Git sits under Data model and Sandboxes under Environments.
- **22 configurable types have no entry**, among them mail wording, shared picklists, decision tables and record buttons.
- **Nothing is joined around a thing.** Thirteen collections describe an object, each on its own screen. An API used in a flow takes 4
  records over 8 screens.

**What is right, and is the model:** the collection wizard, the object page's five tabs, the org node page, the module pages, the
credential editor, the flow run viewer, and above all that Setup itself is data.

**The new shape**

| Area | One workspace per | Joins |
|---|---|---|
| Objects | object | fields and rules, pages, lists, lifecycle and approvals, automation, **who has access**, protection, used by, history |
| People and access | person; sign-in | one people list, places they work, access and why, before you deactivate; providers, domains, MFA |
| Automation | flow | design, runs, schedule, used by |
| Pages and look | page | pages, menu, theme, domains |
| Messages and documents | message | mail wording with preview and test send, categories, templates, mail log |
| Integrations and apps | connection; module | address, secret, operations, calls, inbound, used by |
| Environments and releases | release | changes since the last release, plan, sandboxes, git, drift, applies |
| Health and compliance | – | needs attention, quotas, audit, erasure and retention |
| Advanced | – | today's plain lists, which all stay |

Operator pages move to a Platform area that only operators see. The **Setup home** shows what needs attention, what changed lately, and
"I want to…" links for the common jobs. A new workspace starts with a checklist whose ticks come from real state.

**Features that would make it better, most valuable first:** where used, on every item (the API exists, two screens use it); search
that finds a flow, field or mail by name, not only a page; access explained for a person and for an object; preview and test send
for mails; guided set-up for sign-in and for a connection; what a change does to existing rows, before saving; "which feature do I
use?" help on each page. The comparison found the same list in Salesforce, ServiceNow and Power Platform. It found no product that
previews the number of affected rows, so that would be ahead of them.

**How to do it**
1. **Repair first (one PR).** Draw choices, references and every JSON field that has a schema; labels for system fields; help text
   without spec numbers; the dead links; the missing menu entries. This helps every screen and is right whatever else is decided.
2. **Prove it on Objects and Integrations (one PR)**, then repeat five tasks with someone new to the product. Targets: an API used in
   a flow in 3 screens, not 8; an approval started from the object; no typed names and no JSON in either.
3. **Then the other areas.** One review judged 6 to 8 ordinary PRs in all. Nobody has tried it.

**Rule: a workspace is a view. A new block needs a reason.** The reporting setup screen took 457 lines of its own code; six of those would
undo sections 2 to 6. Old list addresses stay, so links and tests keep working. Step 1 uses the form engine that stage 4 moves to, so
do not improve the old one.

## 15. Order

| Step | Contents | When |
|---|---|---|
| **C0** | Direction on paper: Q14 to Q20, the "from idea to production" page, the which-tool guide, the runbook fixes (O8), entry pages that still promise module micro-frontends | now |
| **C1. Nothing lost** ([p8/44](../p8/44-data-safety.md)) | O1, O2, O3, O4, G5, G6, G7, G13; the plan prints what it already counts; a warning before "required" | **before any real data** |
| **C2. Usable by people** | G1, G2, G3; Setup repair (section 14, step 1) | before the first tenant moves |
| **C3. One path** | G4, save from the sandbox's commit, `requires` with modules, seed data beside the tree, affected rows in the plan | before a tenant has two environments |
| **C4. Setup** | Objects and Integrations, then the rest; where used; search | with stage 4 |
| **C5. Daily work** | G8 to G12; tests for rules; the local module loop and `kelta module` commands | as tenants need them |
| **C6. At scale** | O5 before a second installation; O6 and O9 before a contract that asks; O7 before many tenants | by trigger |

C1 and C2 come before stages 2 to 6. They protect data and make built features usable; the later stages make the code smaller.
Stage 1 and C1 can run together. C1 to C3 are mostly security paths, so Craig's review time is the limit.

**Accept, and only document:** no promise of a data-safe undo; directory sync (SCIM) and SAML until a customer needs them; no four-eyes
step inside the platform, because the pull request is one; no bundle uninstall; no module downgrade; secrets typed once per
environment; restoring one tenant by copying records back from a restored cluster.

## 16. Not covered by part two

- Most findings come from reading. The live walk covered Setup, one new object, its fields, one record, and config export and plan,
  as a platform administrator on an empty workspace. No sandbox, module install, restore, upgrade or mail was run.
- The gaps marked "no" in the Checked column rest on one review each. Repeat them before writing a spec.
- Accessibility, speed with many records, languages, Android, and the private staging manifests and backups.
- The comparison with other products used public pages, and many vendor claims only through search summaries.
