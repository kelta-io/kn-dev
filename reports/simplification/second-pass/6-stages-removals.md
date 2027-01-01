# 6. Re-check of plan stages 1, 4, 5 and the removal list (section 6)

Read: `scratchpad/main` at `5700f045f` (2027-01-01). Plan and evidence were written at `9f2b65e48`.
Every number below was measured today. Sizes are git-tracked lines unless a row says "non-test".
Nothing was built or run. The GitHub API was not called.

## Summary

- **No item in stages 1, 4, 5 or section 6 is done.** Every claim I re-checked is still true; no
  commit since the plan removed or merged anything the plan names.
- **One plan number is low, one claim is incomplete, one row is wrongly grouped** (see "Corrections").
- **The four reporting commits made nine of the plan's items bigger** (see "Made bigger").
- Reporting did reuse several existing mechanisms. The plan must not call those copies (see "Reused").

## Corrections the plan needs

| # | Plan text | What main shows | Verdict |
|---|---|---|---|
| C1 | 6.1: removing calculation runs needs one move, "the shared hash helper, which reports use" | Two helpers that live in the calculations module are now shared. `core_calculations::hash::of` has 2 report users (`reports.rs:382`, `reports/schedules/copies.rs:27`; 1 at the plan's commit). `calculations/acting.rs` (103 lines, "act as the owner in a background job") is used by 7 report files, `defined_fields/revalidate.rs:654`, `connectors/flow_tool.rs:90` and `calculation_tools.rs`. Reporting widened it in place (`acting_at`, +18 −12). Also `core-metadata/src/lifecycles.rs:1239,1377` calls `core_calculations::stages` | CHANGED: move `hash.rs` (90) and `acting.rs` (103) out first; decide what lifecycles do with engine-owned stages |
| C2 | 6.1: data snapshots "about 2,500" lines | 3,705 non-test: `kn-core/src/data_snapshots*` 2,235, `core-metadata/src/snapshots*` 1,182, `snapshot_tools.rs` 288. The plan's number left out the spec hooks and the flow tool. Files unchanged since the plan | WAS WRONG (scope of the count), not a change on main |
| C3 | 6.3 lists `core.scripts.*` (4) as "no recorded use, or only served today's Kelta" | Three rows record zero use. The fourth, `core.scripts.invoke-script-action` (`inventory/features.yaml:2619`), records active flow steps in today's Kelta and says its tenants "migrate after it ships" | WAS WRONG for that one row: it needs a replacement (a flow step, a connector or a module action) named before it leaves the list |
| C4 | 6.4: Apple app "about 19,000 lines, 36 commits in December" | 20,747 product Swift lines, 8,902 test and test-support lines; 38 commits in December (same 38 in the last 30 days) | CHANGED (+1,141 product lines from two reporting commits) |
| C5 | Q7: "241 migrations" | 247: kn-core 197, kn-identity 28, kn-notify 18, kn-files 4 | CHANGED (+6) |
| C6 | Stage 1: evidence lines 270,000 / 108,150 / 28,000 | 269,836 / 111,478 / 28,231 | CHANGED for the middle one (+3,328) |

## Stage 1

| Item | Verdict | Where, and the number today |
|---|---|---|
| TypeScript view validator, dead | **STILL TRUE, and it grew** | `kn-sdk-web/packages/blocks/src/view-runtime/check.ts` is 1,827 lines (was 1,809). Tests: `check.test.ts` 281, `corpus.test.ts` 132. A grep of its 12 re-exported names over kn-sdk-web, kn-shell, kn-cli, acceptance, kn-mcp and kn-ui-core finds only `index.ts`, its two tests and `upgrade.ts` (`structureProblems`, `ViewProblem`). `ViewComponentContract` is still used by `registry.tsx` and must move first. p2/46 R3 and C1 (`specs/p2/46-ui-core.md:83,189`) still order it deleted. Commits `8b2d69ff2` (p11/04) and `5700f045f` (p11/07) each added rules to it (+21 −3): scatter charts, `kn.text`, report placement |
| Leftovers around it | STILL TRUE | `upgrade.ts` 94 (+120 test), used only by setup's `builder/Upgrade.tsx` (70); `transitions.ts` 90 (+33), `decimal-exact.ts` 137 (+84), `date-range/init.ts` 101: each imported only by its test and `index.ts` |
| Gate result dumps | STILL TRUE | `reports/p5-gate.json` 174,143, `p2-gate.json` 71,629, `p1-gate.json` 24,064 = **269,836**. Plus `reports/p*-acceptance-tests.json` 14,055 and `acceptance/milestones/` 8,315 |
| Core package embedded as `examples` | STILL TRUE, bigger | `kn-protocol/schemas/metadata/package.v1.schema.json` is 113,126 lines; without the top-level `examples` key it is 1,648. So **111,478** are examples (was 108,150). All four reporting commits rewrote the file; 234 commits have touched it |
| Schema snapshots | STILL TRUE | `kn-core/crates/core-metadata/src/schema/snapshots/*.snap`: 68 files, **28,231** lines, beside `kn-protocol/schemas/config/types/*.json`: 68 files, 27,956 |
| Commits `775f499ce` and `b49289d52` | They added **no evidence dump** | `775f499ce`: 14 files, +775 −40, none under `reports/`. It is gate tooling: `gate.yml` +127, `inventory/gen/split_fixture_evidence.py` 234 with a 162-line test, `merge.mjs`, `verdict.mjs`, a schema. `b49289d52`: 3 files, +23. So the dumps did not grow; the machinery around the gate did |

**Totals.** Command: `git grep -Ic '' | awk -F: '{s+=$NF} END{print s}'` (text files only).
Tracked text: **3,486,523 lines** in 13,057 files (3,366,412 at the plan's commit).

| Class | Lines | Share |
|---|---:|---:|
| The plan's three (gate dumps, embedded examples, schema snapshots) | 409,545 | 11.7% |
| Plus `reports/*-acceptance-*.json` and `acceptance/milestones/` | 431,968 | 12.4% |
| Other generated or derived text: `kn-protocol/ui/conformance/` 433,355; `kn-protocol/generated/` 64,087; `kn-protocol/ui/mcp-view/` 24,804; other `generated` and `built` paths 29,406; other `.snap` 9,586; lock files 31,602 | 592,840 | 17.0% |
| All of the above | 1,024,808 | 29.4% |

The conformance vectors are shared test fixtures for three renderers, not evidence. I did not judge
whether they can leave git. Of the 124,034 lines added since the plan, 21,856 are conformance
vectors, 4,295 generated files, 3,466 the embedded examples and 3,097 catalog files: about 26%.

**Nightly and gate health, from the tree alone**

What the tree shows:
- `nightly.yml` (379 lines) runs at 03:37 UTC: Rust, TypeScript, browser, the UI core benchmark,
  `acceptance/ui-runtime`, the Apple release build and the migration rehearsals. Its Quality Gate is
  not required (`.claude/docs/ci.md:205-214`). **It runs one of the 16 Playwright suites under `acceptance/`.**
- The last two commits to `nightly.yml` are fixes for a failing nightly: `a9805ab93` (2026-12-24)
  and `6bc048842` (2026-12-30). `acceptance/ui-runtime/README.md:169` records that 11 cases had
  failed on main unreported because nothing ran them.
- Committed gate results exist for phases 1, 2 and 5 only, each `passed: true` (2026-11-02,
  2026-11-11, 2026-12-30). Phases 3 and 4 are closed by decision (`specs/p3/closeout.json`,
  `specs/p4/closeout.json`). There is no result for phases 6, 8, 9 or 11.
- `distribution.yaml` is at `phase: 9`. `acceptance/gate/p11.yaml` (new, 24 suites, 186 cases) says
  it "cannot run as a gate until the platform is pinned at phase 11". Each of p11/04 to p11/07 §9
  records its cases as passed on a local native stack and "not run" in a gate.
- There are now nine gate lists. Their hand-recorded case counts moved with reporting: p1 is 1,746
  (the evidence said 1,719) and p5 is 4,398 (was 4,314).

What the tree cannot show: how many nightly or gate runs passed, whether the nightly is green
today, or how long a gate takes. The plan's "0 of 49" and "5 of 125" need the Actions history.
The tree is consistent with them and does not contradict them. **Nothing since the plan moved the
acceptance suites into the nightly; the opposite happened: one more gate list and 775 lines of
gate tooling.**

**Defects D1 to D5, D7.** None is fixed. D2: `llm/retention.rs:16` `BATCH = 500`. D3:
`calculations/retention.rs:20` `BATCH = 200`. D4: kn-identity has no diff since the plan.
**D1 is wider.** `reports::runs::forget_results` (`reports/runs.rs:791`) now forgets six kinds of
stored report data (reuse keys, summaries and drafts, versions, files, schedule parts, results);
at the plan's commit it forgot two. Its only callers are still `erasure_jobs.rs:209` and `:303`.
An org-node purge and an expired signup still skip all six.

## Stage 4

| Item | Verdict | Where, and the number today |
|---|---|---|
| Detail, form and tree pages in React and in the core | **STILL TRUE** | `kn-shell/src/pages/blocks.tsx:117` keeps React `<RecordDetail>` as the fallback. `:170-189` still picks the core form only for a collection with `onCreate` related lists or a derived field, else React `<RecordForm>`. `HierarchyPage.tsx:85,126` and `mfe/setup/.../ConfigEditor.tsx:197,228,288` still use the React blocks |
| React side, 5,000 to 6,500 lines | STILL TRUE | Whole files: `RecordDetail.tsx` 1,251, `RecordForm.tsx` 1,127, `RecordList.tsx` 680, `Tree.tsx` 1,094, `tree/` 1,568 non-test, `RelatedList.tsx` 392, `FieldControl.tsx` 624, `PicklistControl.tsx` 157, `TreeSelect.tsx` 148, `clientRules.ts` 212, `view-runtime/formula.ts` 131 = 7,384. Applying the evidence's "own logic" line ranges gives about 6,070. No file moved to the core |
| No spec owns finishing it | STILL TRUE | No spec added or changed since the plan mentions the route pages; `specs/p2/46-ui-core.md:548` still says they "stay standalone" |
| About 36 near-identical config editor views | STILL TRUE | `kn-core/metadata/system/records/ui-views.json`: **39 of 153** seeded views hold one `kn.config-editor` (39 of 146 at the plan's commit). 18 config types. Props beyond `configType` and three routes: `fieldEditors` 5, `actions` 2, and one each of `columnLayout`, `filters`, `defaultSort`, `startValues`, `readOnlyFields`. 25,013 bytes of JSON |
| Simple bespoke Setup screens | CHANGED: one more | `kn-shell/mfe/setup` changed +1,534 −1,068. The deletions are the stage overlay moving to `@kn/blocks` `design/` (reuse). The additions are a new bespoke screen, `blocks/reporting/` (`Reporting.tsx` 457, `SlowestReports.tsx` 133, `reporting.ts` 116, `unsaved.ts` 53, `ReadFailure.tsx` 29, descriptor 70; test 440). Its header says it is "a screen over rows that exist": permission rows and setting values |

## Stage 5, row by row

| Row | Verdict | Where, and the number today |
|---|---|---|
| Three delivery workers in kn-notify | **STILL TRUE: three, not four** | `worker.rs` 497 (was 462), `push/worker.rs` 786, `channels/worker.rs` 549. The push and channel run loops (`push/worker.rs:169-229`, `channels/worker.rs:186-246`) still differ in one line, the consumer. `broker_down`, `finish`, `nak`, `task` are in all three. Three tables and the view `notify.delivery_v` remain. kn-notify's +2,675 lines are attachments (`attachments.rs` 344), the stop link, the `report-delivery` purpose and tests; they extend the mail worker |
| Web and email domain verification | STILL TRUE, unchanged | `kn-core/src/domains/` 1,946 and `email_domains/` 1,542. After removing the words "email" and "custom", blanks and comments: 898 of the email side's 1,303 lines match the web side in order (`api.rs` 183 of 192, `store.rs` 231 of 333, `hooks.rs` 317 of 513) |
| Member and node quotas | STILL TRUE, unchanged | `core-metadata/src/quota/member.rs` 472, `node.rs` 777, `node/rules.rs` 434, shared `node/meters.rs` 269. Four collection files remain: `member-quotas`, `node-quotas`, `user-entitlements`, `node-entitlements` |
| Retention engines | **STILL TRUE; reporting added no new loop but widened a hand-written one** | The engine is `core-jobs/src/retention/mod.rs` (499) with 8 logs of 58 to 179 lines. Own loops: `reports/retention.rs` **116 lines, 7 tables** (was 97 and 4: p11/05 added files, p11/06 added delivery parts and schedule runs), still no dry run; `llm` 89; `calculations` 69; `data_snapshots` 110; `documents` 244; kn-notify 160 + 150; kn-identity 477. No collection JSON has a `retention` attribute |
| Audit hooks | STILL TRUE, unchanged | `seal.rs:608-672`, `lifecycles.rs:1698-1762`, `egress_hosts.rs:176-250`, `llm.rs:789-845`, `connectors.rs:515-600`; also `defined_sets.rs:71`, `erasure/hooks.rs:58`, `snapshots/hooks.rs:108`. 49 `impl EffectHook` in kn-core (48 before); the new one is report versions, not an audit hook |
| One-time link, sealed mail, audit | STILL TRUE, unchanged | kn-identity has **no diff** since the plan. 9 `FrozenRequest::freeze` sites: `recovery.rs:672`, `magic_link.rs:485`, `headless/mod.rs:638`, `delivery/commands.rs:464`, `delivery/automatic.rs:305,618,663`, `delivery/notices.rs:80`, `delivery/notify.rs` |
| Identity re-check protocol | STILL TRUE, unchanged | `delivery/fence.rs` (197 lines) still takes only `platform_admin()` from the observation (`:189`). My grep finds 24 non-test `security_subject(` call sites and 18 `fence::Error::Replan` arms; the evidence said 21 and 16. The files are identical, so the difference is how each count was made |
| Start-up code of module services | STILL TRUE, unchanged | Non-test lines, names normalised. `config.rs`: observability 229, files 225, 222 match. `cli.rs`: 80 and 94, 77 match. `wiring.rs`: 370 and 595, 305 match. kn-mcp matches observability at 217, 79 and 309. kn-notify differs more (`config.rs` 91 of 216) |
| Per-minute budget tables | STILL TRUE: eight tables | `api_call_budget`, `llm_call_budget`, `connector_call_budget`, `credential_test_budget`, `platform_credential_test_budget`, `module_fetch_budget`, `tenant_module_budget`, `tenant_module_caller_budget`. No new table. **The plan missed a ninth limiter kept in memory**: `reports/grantees.rs:35-50` counts searches per person per minute in a `Mutex<HashMap>` "in this process" (added by p11/02, before the plan). With several pods the limit is multiplied |
| Formula caches | STILL TRUE: five copies | `MAX_PLANS = 4096` at `rules.rs:46`, `conditions.rs:52`, `derive.rs:61`, `lifecycles.rs:87`, `seal.rs:60`. Reporting added none |

## Section 6

| Item | Verdict | Where, and the number today |
|---|---|---|
| JavaScript extensions | **STILL TRUE: unused** | None of the 12 `kn-module.json` or 12 `kn-package.json` files in the tree declares `hooks`, `validators`, `calculators` or `wasmComponents`. `@kn/extension` is imported only by its own build scripts. No p11 spec mentions it. Size: `@kn/extension` 2,546 text lines (948 source, about 560 built `node/*.js`, 505 tests); `kn-js-engine` 5,253 (1,383 source, 1,104 tests, a 2,398-line nested `Cargo.lock`); `core-wasm/src/js.rs` 360 + 256 tests; `kn-js-engine.wasm` 1,351,698 bytes, committed twice. About 3,300 product lines: the plan's 3,500 holds. No diff since the plan. The sandbox's `render.rs` did change (+85): the report PDF uses it, so "keep the sandbox" is now more firmly right |
| Calculation runs (p10/06) | STILL TRUE, with C1 | 6,053 non-test lines (`kn-core/src/calculations*`, `calculation_tools.rs`, `core-calculations`), 1,229 test. **Reporting does not use a calculation run.** It uses the two helpers in C1. Its own runs are `report_run` and `report_schedule_run` |
| Data snapshots (p10/07) | STILL TRUE, with C2 | Callers outside the module: `calculations/create.rs:271`, `calculations/plan.rs:298,394,535-570`, `documents/generate.rs:150,695,732` (the optional link), `snapshot_tools.rs` (a flow tool). **Reporting does not use a snapshot.** A report run reads in one `REPEATABLE READ` transaction and keeps its own sealed result (`report_run_result`); a schedule keeps `report_delivery_part`. One possible future user is now written down: `specs/p11/07-everywhere.md:49` lists "'as of month end' from data snapshots (p10/07)" as out of scope |
| `core_calculations::hash` users | CHANGED | `reports.rs:382` (the definition hash) and `reports/schedules/copies.rs:27` (what a copy's owner agreed to). Two, was one |
| Digest approval and operation plans | STILL BOTH | Route table: `POST /{slug}/api/admin/config/approvals` (line 98) beside the four `operation-plans` routes (220-223). `kn-cli/src/commands/approve.ts` still has `--digest`; `kn/src/config_export/plan.rs:383` still has `approve`. No diff since the plan |
| `metric-drivers` and `report-drivers` | STILL BOTH | `GET /{slug}/api/metric-definitions/{name}/drivers` (`metric_definitions.rs:53,762`; `core-query/src/metrics.rs:1301`) and `POST /{slug}/api/report-drivers` (`reports/drivers.rs` 201, `core-reporting/src/drivers.rs` 475). The MCP tool `list_metric_drivers` is still generated |
| Tenant database (p8/01) | STILL UNBUILT | `specs/p8/01-*.md` status: "No code, no contract and no test exists". `acceptance-drafts/p8-01/` still holds six files, 383 lines: four `*.spec.ts`, `support.ts`, a README |
| The 26 inventory rows | **NO ROW CHANGED** | All 26 are `decision: later`, `phase: null`. Five are `reviewed` among the 21 (`core.tenancy.config-health`, `files.image-transforms`, `files.media-fields`, `identity.saml-slo`, `identity.sms-otp`) and two among the five (`core.query.openapi`, `core.authz.delegated-admin`); the rest are `draft`. A field-by-field comparison of every row's decision, source, why, target and status against the plan's commit finds no change in the whole file (414 rows). See C3 for the one row the plan grouped wrongly |
| Apple app | CHANGED (C4) | 38 commits in the last 30 days, 2 since the plan: `ChartViews.swift` 726 lines changed, `ChartModel.swift` 369 new, `ReportPlaceViews.swift` 382 new |
| Migrations | CHANGED (C5) | 247 |
| MCP protocol versions | STILL TRUE | `kn-mcp/src/transport.rs:50`: `2026-07-28`, `2025-11-25`, `2025-06-18`, `2025-03-26`. `:60` assumes `2025-03-26` when a client names none. The file is 4,003 lines, 2,006 before its tests. The version is logged only when refused (`:1216`), so "count them in the request log" needs a counter added first |

## Made bigger by the four reporting commits

1. **The dead validator.** Two commits added rules to `check.ts` that `core-views` also holds.
2. **The embedded examples.** +3,328 lines; every reporting commit rewrote the 113,126-line file.
3. **The hand-written reports retention loop.** 4 tables to 7, still outside the shared engine.
4. **D1.** Erasure forgets six kinds of report data; the two other anonymize paths forget none.
5. **Three notify tables.** `0018_report_deliveries.sql` adds `unlisted` to `email_message`,
   `push_message` and `channel_message`, then rebuilds `delivery_v`: one fact written three times.
6. **A fourth delivery state table, in core.** `report_delivery` and `report_schedule_run`
   (`migrations/0453`) carry `status`, `attempts`, `not_before` and `job_id`, and
   `reports/schedules/turns.rs:6` says "Nothing here is tried again by the queue: a row counts its
   own tries" (`released`, `:334-350`). A report mail now passes three retry layers in series: this
   row, notify's `notification_send`, then the mail worker's row and stream.
7. **Both record stacks.** p11/07 R6 patched the React `RecordDetail.tsx` tab order as well as the core.
8. **Bespoke Setup screens.** One more, about 860 product lines.
9. **Gate lists and the Apple app.** A ninth list with hand-kept counts; +1,141 Swift product lines.

Also: the calculations module gained five more users of its `acting` helper (C1).

## Reused by reporting: do not call these copies

- **Schedules run on `core_jobs`' clock.** `reports/schedules/clock.rs:4` implements
  `core_jobs::clock::Timetable`; `form.rs:10` uses `core_jobs::cron`. There is no second scheduler
  loop. The own table is a recorded design call (`specs/p11/06-delivery.md:30,127`: `scheduled-jobs`
  is administrator configuration in the config tree; a person's schedule is not). The reason is sound.
- **The stop link is the unsubscribe token, version 2** (`kn-notify/src/unsubscribe/token.rs:12-14`),
  same key, its own associated data. It is not a seventh one-time-link mint.
- **Mail with files goes through the existing notify port and mail worker** (port versions 5 and 6).
- **Audit uses the shared writer** (`core_metadata::audit::builder` and `record`, `reports/rules.rs:134`).
- **One "act as the owner" function**, widened in place.
- **The PDF runs in the existing sandbox** (`core-wasm/src/render.rs`).
- **The stage overlay moved from Setup to `@kn/blocks` `design/`** and both builders use it.

## Findings for the plan

**F1. Put report retention on the shared engine when stage 1 fixes D2 and D3.** EXTEND EXISTING.
Evidence: `reports/retention.rs` (116, 7 statements of one shape) against `core-jobs/src/retention/mod.rs`
and its 8 logs. Winner: the shared engine; each report table becomes one `Log` (age column, finished
predicate, setting). Kept: the order "results before runs". Gained: dry run and holds. Estimate: −60
lines, judged from the 58 to 67 lines a simple log takes and that six of the seven share one shape.
Effort S, risk low (a wrong predicate deletes live rows: keep the present tests). Security path: no.
Confidence: VERIFIED for the loop; LIKELY for the size.

**F2. One anonymize function must call one "forget what reports kept" function.** MERGE (this is D1).
Evidence above. Risk if left: a purged node or expired signup keeps sealed results, files and delivery
parts that can hold the person's values. Effort S, security path yes. Confidence: VERIFIED for the callers.

**F3. Move `hash` and `acting` out of the calculations module now, whatever Q9 decides.**
EXTEND EXISTING. 193 lines move, none are removed. It makes removing p10/06 a deletion with no
reporting change. Effort S, risk low, security path yes (`acting` builds a run identity). VERIFIED.

**F4. `report_delivery` beside a merged notify delivery table: KEEP APART, but drop its own retry.**
The row is essential: it records per recipient why nothing was sent (`conditionNotMet`, `noAccess`,
`left`), which notify cannot know. The `attempts` and `not_before` arithmetic copies what `kn-jobs`
policies do. I read `turns.rs` in part and did not read `settling.rs` or `sending.rs`. Estimate not
given. Confidence: LIKELY.

**F5. The in-memory grantee limiter joins the budget merge.** MERGE. `reports/grantees.rs:35-50`.
One `take(tx, key, limit, window)` covers it. About −20 lines. Effort S. Security path yes. VERIFIED.

**F6. Stage 1's "run all acceptance suites nightly" should now also say: stop adding gate lists.**
CHANGE UNBUILT SPEC (ops). `p11.yaml` is the ninth list and cannot run until a pin moves. 186 cases
have run only on a developer's stack. Confidence: VERIFIED from the tree.

## Not looked at

- The Actions history: pass counts of the nightly and the gate.
- Stage 5's `_aggregate` and metrics row (another area), and stages 0, 2, 3 and 6.
- The out-of-tree modules; whether one of them uses JavaScript extensions, calculation runs or snapshots.
- `reports/schedules/settling.rs`, `sending.rs`, `reading.rs` in full; kn-notify's `ports.rs` changes.
- Whether the Rust `core-views` crate runs every case `corpus.test.ts` runs.
- Whether the UI conformance vectors or `kn-protocol/generated/` can leave git.
- Byte-identical copies (the evidence's 30,243 lines) were not re-measured.
- A trial deletion of anything. Staging use.
