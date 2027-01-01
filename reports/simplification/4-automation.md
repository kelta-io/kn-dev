# 4. Automation: "when X, if Y, do Z"

Read-only review of a checkout of `origin/main` at `9f2b65e48` (2026-12-31). Nothing was built or run, so every behaviour claim comes from reading code.

Paths are relative to that directory. `core/` means `kn-core/crates/`, and `kn-core/src/` means `kn-core/crates/kn-core/src/`. Sizes are non-blank, non-comment-only lines without inline tests, unless marked "raw" (`wc -l`). All "removed/added" numbers are my estimates from the measured spans; none comes from a trial refactor.

## Short answer

The automation core is in better shape than its feature list suggests:

- There is one durable queue (`kn-jobs`), one scheduler on top of it (`core-jobs`), one outbox crate and one yes/no formula language.
- An API-backed connector already sends through the API-operation code.
- The redundancy is at the edges: kn-notify's delivery, a third spelling of conditions, the inbound receivers, small per-tenant limits, and retention handlers that skipped the shared engine.

The cheapest large win is the unbuilt report-delivery spec (p11/06). It plans a second schedule table, a second run log and a new condition language.

| Rank | Finding | Verdict | Est. net lines | Effort / risk | Security path |
|---|---|---|---|---|---|
| 1 | p11/06: schedules, runs, condition and stop reuse what exists | CHANGE UNBUILT SPEC | avoids 900–1,300 | M / med | yes |
| 2 | kn-notify: one delivery table, one worker | MERGE | −500 to −800 | L / med | yes |
| 3 | Conditions: two languages, one JSON shape for row filters and value rules | MERGE | −300 to −600 | L / med | yes |
| 4 | Inbound signed receivers and their secrets | MERGE | −200 to −300 | M / med | yes |
| 5 | Retention handlers outside the shared engine (two have a backlog defect) | EXTEND EXISTING | −100 to −200 | S–M / low | yes |
| 6 | Six per-minute budget tables, one pattern | MERGE | −150 to −200 | S / low | yes |
| 7 | Five copies of the compiled-formula cache | MERGE | −60 to −80 | S / low | yes |

**Every finding touches a listed security path**, checked against `.github/security-paths.yaml`. That list covers `core-jobs`, `core-documents`, `documents-render`, `core-authz`, `core-modules`, and the connector, API-call, LLM, calculation and report code. So each PR waits for Craig's review, even the small ones. Group them to limit the number of reviews.

---

## Inventory

### Languages

| # | Language | Where it is evaluated | Used for | Same job as another? |
|---|---|---|---|---|
| 1 | Formula (`core-formula`, 6,694) | One Rust engine: server, `kn-ui-core`, WASM for TS | Validation, `applicableWhen`, lifecycle guards, approval conditions, decision rows, retention conditions, record-trigger filters, `visibleWhen`, report calculations | This is the yes/no language. Keep. |
| 2 | List filter `filter[f][op]` (`core-query/src/grammar.rs`, `sql.rs`, `eval.rs`; operators in `core-catalogs/src/filter.rs`) | SQL, and in memory for realtime | Lists, views, metrics, flow record tools, reports | This is the row-selection language. Keep. |
| 3 | Document condition `{all\|any\|not \| path,op,value}`, with `ne`, `isNull`, `isNotNull` | `core/documents-render/src/condition.rs` | Document template blocks and table filters | **Yes, 2** |
| 4 | Form rule `when`: same JSON as 3 | `core/core-documents/src/forms/values.rs:516` (check), `:559` (`holds`) | Form-template rules | **Yes, 3** |
| 5 | Flow choice `{and\|or\|not \| variable,operator,value\|valuePath}`, with `ne,le,ge,matches,isPresent` | `core/core-flows/src/interpret.rs:502-625` | Flow branches | **Partly, 2** |
| 6 | Report condition `{dataset,value,of,is,amount}` | Unbuilt: p11/06 R7 | "Tell me when" | **Yes, 1** |
| 7 | JSONPath subset (`core-flows/src/paths.rs`, 502) | Flow engine | Selecting data, no logic | No. Keep. |
| 8 | MiniJinja (`kn-template`, 299) | Notify, channel providers | Message text | No. Keep. |
| 9 | `{{name.path}}` (`core-llm/src/template.rs`, 150 raw) | LLM prompts | Substitution only, recorded as deliberate | No. Keep. |
| 10 | Cedar | Authorization | Access | Not this area. |

The list grammar also has several stored JSON forms:

- `{field:{op:value}}`: views, metrics, flow record tools.
- `[{field,op,value}]`: saved list filters, rollups.
- `{all|any:[…]}`: reports. `core/core-reporting/src/filter.rs` binds these and reuses the core-query grammar.

### Queues and delivery

| Mechanism | Same job? |
|---|---|
| `kn-jobs` (1,578) | The queue. |
| `core-jobs` (3,329) | Schedules, run log and retention **on** `kn-jobs`; not a second queue. |
| `kn-outbox` (2,192) | One crate, several schemas. Right. |
| kn-notify: JetStream stream plus three leased tables | **Redundant: finding 2** |
| `core/core-search/src/jobs.rs` (1,023 raw) | Own leased, polled queue, older than `kn-jobs`. See "smaller items". |
| `module_fanout.rs` (380), `module_deliveries.rs` (867) | Event copies to a remote module, one ordered consumer per install. Keep. |
| kn-identity `delivery_work` | Hands sign-in mail to notify. Probably keep (not read in depth). |

### Outbound HTTP with a credential

They share `kn-egress` for the network policy. API operations and API-backed connectors also share request building and credential injection (`kn-core/src/connectors/sender.rs:3-7`). Module egress, notify transports, git, KMS and OIDC federation call `kn-egress` with their own protocols. I found no second HTTP policy layer, and did not read every caller.

---

## Findings

### 1. p11/06 should reuse schedules, runs, formulas and preferences

**Verdict: CHANGE UNBUILT SPEC.** Confidence: LIKELY (spec 06 read in full; the existing mechanisms read, not prototyped).

| p11/06 rule | Plans | Already exists | Recommendation |
|---|---|---|---|
| R1, R5 | `report_schedule` table; slot arithmetic moved to a trait over two tables; second calendar rescan | `scheduled-jobs`: cron, zone, calendar, `nextRunAt`, overlap, run now, `runAs` (`core/core-jobs/src/hooks.rs:1-19`) | Job type `report.deliver` on `scheduled-jobs`, with personal rows |
| R12 | `report-schedule-runs` log | `job-runs`: status, reason, output, duration, requester | Use `job-runs`; counts go in its output |
| R7 | New `core_reporting::condition` | Formula; report calculations already use it over value keys | Store a formula. The screen keeps its above / below / rises-by picker and writes the formula |
| R19 | `stop:{kind,id}`, plus notify calling back into core | `notification-preferences` (per user, event, channel) | One preference row per schedule; notify then needs no callback. Today `event` is a category or template key, so it must also accept a schedule key. kn-notify may already write `enabled` |
| R11 | `report-deliveries` | Nothing equivalent | **Keep.** One private row per recipient is the real new data |
| R8, R9, R10, R20 | Chain, run as recipient, never twice, own budget | `kn-jobs`, notify idempotency key | Keep as job-handler behaviour |

**The spec's reason, judged.** Line 30 rejects `scheduled-jobs` because it "is configuration, needs `MANAGE_WORKFLOWS`, and is in the config tree". The platform has since solved that: a *personal row* of a config type is outside the config tree, exports and audit trail, and is reached through `/api/me/<type>` with no extra permission (`specs/p2/22-menus.md:150-166`, `core/core-metadata/src/personal.rs`). Line 127 shows `report.deliver` on `scheduled-jobs` was the original plan. The reason does not hold on its own.

**What the change must add** (the real cost):

- **A closed list of job types a person may schedule.** Without it, a personal job could start a flow without `MANAGE_WORKFLOWS`. Force `runAs` to the owner.
- **Runs of a personal job hidden from the generic `job-runs` route** (R13).
- **An administrator's list and stop** (R24). Personal rows are hidden from everyone by P1, so this needs one explicit `MANAGE_REPORTS` route. It is needed in either design.
- **"Sent to me"** (R30), which reads `report-deliveries`, not the schedule.

**Fallback if personal jobs look too invasive:** keep `report-schedules` for content only and let each own one platform-managed `scheduled-jobs` row. That still removes the clock trait, the second rescan and the run log.

**At risk:** R13's secrecy when a condition is set, and `repeat: onChange`. Keep both: the delivery handler stores the per-person "was true" state.

**Estimate:** avoids 900–1,300 lines. Basis: the matching existing parts are `scheduler.rs` 482, `run.rs` 495 and `calendar_rescan.rs` 141, of which I assume about half would be repeated, plus a collection pair, routes, a condition module and the stop route. Adds about 250. Effort M, risk medium. Security path: **yes** (`core-jobs`, `kn-core/src/reports/`, kn-notify); the stop change also avoids a new internal route.

#### The other unbuilt pieces: flow, job, or neither?

| Piece | Should be |
|---|---|
| p11/06 personal schedule | A scheduled job (above), **not a flow**: the author may not hold `MANAGE_WORKFLOWS`, and a flow's run history would expose figures R13 hides |
| p11/06 one delivery | A `kn-jobs` handler |
| p11/07 R17 `report.send` | A flow tool, as specified. It must call the **same** `report.deliver` handler, with no second sender |
| p11/07 R15 `report.run` | A flow tool, as specified. Right |
| "An operations report every Monday" set up by an administrator | Already possible: a scheduled `flow.run` that uses `report.send`. Build nothing extra |
| p11/07 R25 setup page | A screen over existing rows, as specified. Right |
| p11/05 `report-files` | A `kn-jobs` handler. Check it against documents' stored-file expiry before adding a table (not compared here) |

### 2. kn-notify: three copies of one delivery worker

**Verdict: MERGE.** Confidence: VERIFIED for the workers and stores.

**Evidence**

- Run loops: `kn-notify/crates/kn-notify/src/worker.rs:163-232`, `push/worker.rs:169-229`, `channels/worker.rs:186-246`. The push and channel loops differ in **one line**, the consumer they open. Mail differs from either by 21 diff lines. `broker_down`, `finish`, `nak`, `task()` and the error enum are copied three times.
- Tables: `notify.email_message`, `notify.push_message`, `notify.channel_message`. Each has status, attempts, next attempt, lease, last error, and content cleared at the end.
- Claim / sent / failed / release: `store.rs:358,460,473`; `push/store.rs:463,583,605`; `channels/store.rs:43,100-182`.
- A view, `notify.delivery_v`, puts the three back together.
- Sizes: mail worker 463 and store 508; push worker 708 and store 637; channel worker 465 and store 199.

**Recorded reason.** p10/13 C4: one log "without rewriting a working mail path". Its open question 2 recommends keeping both for now, and calls the merge "a clean-up for when a second consumer needs it". That was sound while a live path had to stay untouched. There are now three consumers, and nothing is in production.

**Single mechanism.** One `notify.delivery` table and one worker, with `channel_message` as the base because it is the newest and already provider-neutral. SMTP, APNs, FCM, web push and connectors become providers behind one "send this, classify the answer" function. Email-only state (Message-ID, relay, unsubscribe) goes in a small side table or a JSON column. The view disappears.

**Optional second step.** Replace the `KN_NOTIFY` stream with `kn-jobs` in the notify schema (`JobQueue::in_schema`, `kn-sdk-rust/crates/kn-jobs/src/queue.rs:36`). The row already holds lease, attempts and next attempt, so today there are two queues in series. I found no recorded reason against it: p2/07 predates `kn-jobs` (p3/01). Measure mail latency first.

**At risk, and how kept**

- *Push must not wait behind mail:* keep per-channel concurrency limits.
- *Secrets in bodies:* keep "content cleared at the end" in the one `finish` function.
- *The public `email-messages` and `push-messages` routes:* keep them as filtered reads at first, or drop them in favour of `deliveries` and `notifications`.

**Estimate:** 800–1,100 removed, 300 added (loops and helpers about 2 × 120, store functions about 2 × 150, the view, two retention paths, two table definitions). Effort L, risk medium. Security path: **yes**, the whole directory.

### 3. Two condition languages, not five

**Verdict: MERGE.** Confidence: VERIFIED (all evaluators read).

**Rule to adopt**

1. A yes/no about one record or one result is a **formula**.
2. Anything that selects rows, or compares named values in a builder, uses the **list operators**, in one JSON shape: the report's `{all|any:[{field,op,value}]}` plus `not`.

**Evidence of duplication**

- Documents and forms evaluate identical JSON with two evaluators: `core/documents-render/src/condition.rs:16-199`, which also carries its own decimal comparison and calendar arithmetic, and `core/core-documents/src/forms/values.rs:510-612` (95 lines). Each also has its own walker: `core-documents/src/templates.rs:361` and `forms.rs:1080`.
- They spell operators differently from the rest of the platform: `ne`, `isNull` and `isNotNull`, not `neq` and `isnull`.
- Flow choice adds a third spelling, `le`, `ge` and `isPresent` (`core/core-flows/src/interpret.rs:502-625`, 115 lines including the glob matcher).
- "Does this operator fit this field and value" is checked separately in `core-authz/src/list_views.rs:203`, `core-authz/src/metrics.rs:255`, `core-metadata/src/rollups.rs:507`, `core-documents/src/templates.rs:832`, `core-documents/src/forms/values.rs:516` and `kn-core/src/record_tools/literals.rs:230`.
- Editors: `kn-sdk-web/packages/blocks/src/list/FilterBuilder.tsx` (509 raw), `kn-shell/mfe/setup/src/blocks/form-templates/Rules.tsx` (299 raw), and a condition editor inside `documents/editors.tsx` (570 raw in all). The report builder (p11/04, unbuilt) would be another.

**Recorded reason.** p6/12 C32 *intended* to reuse the list filter builder with "any" and "not" added. The build note says "Its own condition builder". That is drift from the spec, not a design decision. Flow choice's own operator list (p3/02 C8) fixed a vocabulary problem in the old product, not in this one.

**A visible inconsistency.** Flow choice compares numbers as 64-bit floats (`interpret.rs`, `same` and `order`), while forms and documents compare exact decimals. Large amounts or long decimals can therefore branch differently in a flow.

**Single mechanism, in order of value**

1. One schema and one operator spelling for documents, forms, reports and saved filters.
2. One small evaluator over typed values, used by the document renderer, form review and flow choice. It must stay dependency-light, because the renderer is a separate WASM guest.
3. One `FilterBuilder`, extended with groups and "not". The report builder uses it from the start.
4. One "operator fits" check beside `Operator` in `core-catalogs`.

**At risk, and how kept.** Flow choice's path-to-path comparison, glob `matches` and "missing is not null" have no list equivalent. Keep them as flow-only additions, and change only the spelling and the comparison function.

**Leave alone:** rollup SQL (`core-metadata/src/rollups.rs:96-165`, 66 lines). It repeats `core-query`'s SQL for the same operators, but `core-query` depends on `core-metadata`, so sharing means moving the compiler down a crate. Add a test that both agree.

**Estimate:** 600–900 removed (Rust about 350, TypeScript 300–500), 300 added. Effort L, but each of the four steps lands alone. Risk medium. Security path: **yes** for documents, forms and the `core-authz` checks; not for the flow evaluator or the editors.

### 4. Two public receivers for signed webhooks

**Verdict: MERGE the pipeline; keep the two addresses and what each starts.** Confidence: VERIFIED (both handlers read in full).

**Evidence**

- `kn-core/src/webhooks.rs:533-617` (flow) and `kn-core/src/connectors/receiver.rs:196-308` (connector) do the same steps: tenant from the edge assertion, size cap, media type, in-memory registry, verify-only vault capability, JSON object check, one identical `401`.
- The connector file already imports the flow file's `problem`, `media_type` and `input`, and copies `values`, `declared_length`, `accepted` and `retry_after`.
- Two vault capabilities and two secret types: `vault/webhook.rs` (626; `webhook-secret`) and `vault/connector_inbound.rs` (231; `connector-webhook-secret`).

**The copies have drifted, and the newer one is weaker.** The flow receiver checks the headers and takes a per-tenant verification slot *before* reading the body (`webhooks.rs:558-584`). The connector receiver reads the whole body first and has no such cap (`receiver.rs:217-226`). Edge admission may still limit the traffic; I did not check that. Merging closes the gap.

In the other direction, flow webhooks accept only Standard Webhooks signatures, while connectors accept three schemes. Merging gives flows the other two.

**Recorded reason.** p10/16 R8 and R24 keep a separate secret type because the connector's is bound to a connector and has more properties. Binding matters; a second type does not. One type can bind to "flow X" or "connector Y".

**Single mechanism.** One `receive(target)` based on `webhooks.rs` (the stricter order) and one `webhook-secret` type carrying the scheme, based on the connector's. What follows verification stays separate: start a run, or match a request.

**Estimate:** 400–500 removed, 200 added. Effort M, risk medium. Security path: **yes**.

### 5. Retention handlers that skipped the shared engine

**Verdict: EXTEND EXISTING** (`core/core-jobs/src/retention/mod.rs`, 500 lines; about 60 per log type). Confidence: VERIFIED.

**Reuse it today:** the eight core logs and bulk jobs.

**Write their own:** `kn-core/src/llm/retention.rs` (89 raw), `calculations/retention.rs` (69) with `store.rs:887-929`, `reports/retention.rs` (97), `connectors/jobs.rs:384-450`, `data_snapshots/retention.rs` (110), `documents/retention.rs` (244).

**This one is also a defect.** The shared engine loops over many batches per run. Two of the copies do not:

- **LLM calls:** one batch of 500 per run (`llm/retention.rs:15,46-58`), and the seeded schedule is daily (`46 4 * * *`). A tenant that makes more than 500 calls a day never catches up, so records outlive `llm.calls.keep-days`.
- **Calculations:** one batch of 200 a day. Runs that wrote results are skipped but stay first in the ordering, so 200 of them block everything behind them.

`remaining: true` is reported, but I found nothing that acts on it.

**Also inconsistent:** most types use a dry-run setting, connectors use an `armed` parameter, and LLM, calculations and reports have no dry run.

**Recommendation.** Move LLM, calculations, reports and connectors now. Move data snapshots and documents only if the engine's `finish` hook can carry their audit events and file deletion. Leave audit-chain retention alone: it deletes through a guarded database function. kn-notify and kn-identity run outside `core-jobs`, so leave those too.

**Estimate:** 300–400 removed, 200 added. Effort S–M, risk low. Security path: **yes** (`core-jobs` and all four handlers). **The LLM batch limit is worth fixing even if nothing else is done.**

### 6. Six per-minute budget tables, one pattern

**Verdict: MERGE.** Confidence: VERIFIED.

**Evidence.** The same insert / lock / reset / add-one sequence in:

- `kn-core/src/api_calls/caller.rs:162-196` (`api_call_budget`)
- `kn-core/src/connectors/store.rs:512-551` (`connector_call_budget`)
- `kn-core/src/llm/client.rs:281-313` (`llm_call_budget`)
- `kn-core/src/vault/store.rs:233-246` (tenant and platform credential tests)
- `core/core-modules/src/store.rs:758-764` (`module_fetch_budget`)

The first three tables have the same columns. Migration 0107's comment says it follows "the pattern of the credential-test budget": the pattern was copied, not shared.

**Single mechanism.** One table `call_budget (tenant_id, key, calls, window_started_at)` and one `take(tx, key, max)`. An unbuilt report-send budget would become one more key. Leave the platform-wide credential-test row and the per-install, per-caller module budgets: they have different keys.

**At risk.** Lock contention does not change, since there is still one row per tenant and kind.

**Estimate:** 220–270 removed including SQL, 70 added. Effort S, risk low. Security path: **yes** (connectors, API calls, LLM, `core-modules`, vault).

### 7. Five copies of the compiled-formula cache, two of "compile as yes/no"

**Verdict: MERGE** into `rules.rs`, which already owns the general version. Confidence: VERIFIED.

- **Cache.** The same version-keyed plan cache, each with its own `MAX_PLANS = 4096`, is in `core/core-metadata/src/rules.rs:283`, `conditions.rs:382`, `derive.rs:805`, `lifecycles.rs:766` and `seal.rs:128`. In conditions, lifecycles and seal the `plan()` body is the same code. Rules and derive use a longer key.
- **Compile.** `conditions.rs:63` repeats `rules.rs:72`, which is public and documented as serving "every boolean condition but a validation rule's". Only the error wording differs. `diagnostic` is written out in four files.

**Single mechanism.** One small `PlanCache<Key, Plan>` and the existing `rules::compile`.

**Estimate:** 90–110 removed, 30 added. Effort S, risk low. Security path: **yes** for `derive.rs`, `lifecycles.rs` and `seal.rs`.

---

## Right to keep apart

| Pair | Why |
|---|---|
| `kn-jobs` and `core-jobs` | Layers, not rivals: queue, and schedule on the queue. |
| API operations and connectors | They already share the sender. A connector adds a request log, inbound matching, retries and limits. Logging every plain API call would cost more than it saves. p10/16 R28 already stops an API from being called both ways. |
| `connectors.kind = module` and module actions | The vendor credential stays in the module; core never sees it. |
| Validation rules, conditional fields, lifecycle guards, approval conditions | Different moments and consequences, **one** formula engine. Merging the config types would make each harder to read. |
| Lifecycles, approvals and flows | A lifecycle says which moves are legal, an approval collects decisions, a flow does work. They connect by naming a transition (p10/01 R21, R22), so the state rules exist once. Judged mostly from the specs. |
| Decision tables and flow choice | A table is versioned data that business users edit. Its row conditions are formulas already. |
| Event-triggered flows and module event delivery | They read the same streams, but one starts a local run in a transaction and the other makes signed remote calls with per-install ordering. |
| Calculation runs, bulk jobs, report runs, exports | Separate tables with their own status. They share the queue. A generic "background work" table would mostly hold optional columns. |
| Flow JSONPath, MiniJinja, LLM substitution | Selection, text and strict substitution. The LLM one is deliberately not a program. |
| `kn-outbox` in several schemas | One crate; separate schemas are the isolation. |

## Smaller items, not worth a project alone

- **`core-search/src/jobs.rs`** (1,023 raw) has its own lease, retry and polling, and is older than `kn-jobs`. Moving the leasing might save 200–300 lines, but the cursor walks are specific to search. Do it when that file next changes. LIKELY.
- **Backoff arithmetic** exists in `kn-jobs`, kn-notify, `core-connectors/src/retry.rs`, `core-modules`, `certificates.rs` and flow retry. A few lines each, with different policies. Leave it.
- **The metric filter's `in`** takes only a comma-separated string, so an option value that contains a comma cannot be expressed. Finding 3's shared shape fixes it.

## Suggested order

1. Amend p11/06, before anyone builds it. In the same pass, tell p11/04 to use the shared filter builder.
2. Retention (5) and budgets (6): small and low risk, and 5 fixes a real defect.
3. Conditions (3), one step at a time, starting with the shared schema and spelling.
4. Receivers (4), then kn-notify (2). These two carry the most security weight.
5. The formula cache (7), with any other change in `core-metadata`.

## What I did not look at

- **Out-of-tree modules:** alerting watches (p6/01, 02, 13), SLA and auto-reply (p6/07) and campaigns (p6/08) live in other repositories. They may hold their own schedulers, conditions or senders. This is the largest gap.
- **Not read in depth:** `llm/client.rs` beyond its budget, so whether it should use the API-operation sender is open; kn-identity's `delivery_work`; `core-calendars`; `core-wasm` and `kn-js-engine`; the approvals code beyond sizes; each `kn-egress` caller.
- **Specs:** p11/05 and p11/07 rule tables only; older specs searched for their reasons, not read in full.
- **UI:** I measured the editors' file sizes but did not compare their code. The flow designer's choice editor was not isolated. TypeScript formula evaluation is the UI reviewer's area.
- **Idempotency stores** were listed, not compared.
- **No runtime evidence:** no tests, builds or load measurements.
