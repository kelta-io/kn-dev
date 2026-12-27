# P3.10 — The email step: kn-notify's `notify.email` tool and the module tool port

> **Status:** ✅ Built 2026-11-09. Merged and released: kelta-io/kn-protocol#171 (the contracts) and
> #176 (the generated `flow-tools.v1` and `package.v1`); kelta-io/kn-notify#45 (v0.4.0: `notify.email`,
> the module tool port, flow mail, the cap); kelta-io/kn-sdk-web#70 (v0.7.0: the two widgets);
> kelta-io/kn-core#193 (v0.47.0, the first kn-core release with this slice: the engine's port caller,
> the call id, `flow-tools.owner`, the literal template checks). Every internal test of §6 passes in
> its repo, and the 11 black-box cases passed twice with `KN_PHASE=3` on a local all-in-one test
> stack whose `kn` was built with the slice's kn-core branch and kn-notify v0.4.0. `kn`'s pin moves
> with the Phase 3 pin chain. Open: the split topology run and the Phase 3 gate (slice p3/16); no
> gate run is implied. Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted
> 2026-11-09. Not a security slice: it touches no CLAUDE.md rule 10 path (kn-notify's SMTP authentication and the
> vault are unchanged; the module tool port uses the internal token as spec p3/04 C15's job port
> does). Field errors follow the platform: `422 FLOW_PARAMETERS_INVALID` for checks inside a
> flow's `definition` (spec p3/02 D3, p3/06 C12).
> **Repos:** kn-notify (the `notify.email` entry in its package, the module tool port, the flow
> mail cap, the log's `flowRun`), kn-core (the engine's port caller and the call id, the
> `flow-tools` `owner` member, the save checks of a literal template), kn-sdk-web (the
> `template-key` and `template-variables` widgets of `JsonSchemaForm`), kn-protocol (the entry, the
> port contract, the resource change, as spec text until Craig approves), kn-dev
> (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-09 ·
> **Implementer session:** a p3/10 implementer, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `EAH` =
`kelta-platform/runtime/runtime-module-integration/src/main/java/io/kelta/runtime/module/integration/handlers/EmailAlertActionHandler.java`,
`ES` = `…/module/integration/spi/EmailService.java` (same module), `DES` =
`kelta-worker/src/main/java/io/kelta/worker/service/email/DefaultEmailService.java`, `ELC` =
`kelta-worker/src/main/java/io/kelta/worker/controller/EmailLogController.java`. Terms of specs
p2/07 (template, variant, variables, secret variable, message, caller), p3/02 (tool, task, dynamic
key), p3/03 (run, step, actor, error name, run state) and p3/04 (module job port) are used as
defined there; [`README.md`](README.md)'s design calls 4, 5 and 6 apply, and design call 5 is made
precise for tools outside the database (C3).

## 1. Scope

Inventory row: `notify.email-alert-action`

Today a flow sends mail with an `EMAIL_ALERT` task: a recipient, a subject and an HTML body with
`${$.path}` placeholders, queued in the worker's email log as source `WORKFLOW`. 29 steps in 8
tenants use it, 20 of them in active flows of 6 tenants; flows sent 89 mails in the last 30 days
(75 sent, 14 failed). This slice does that job on Kelta Next with what Phase 2 built: a flow sends
a stored `message-templates` template (spec p2/07) through kn-notify, the mail is logged with the
run that sent it and the record it is about, and so shows on that record's timeline (spec p2/30).

- **`notify.email`**, a `flow-tools` entry of kn-notify's package (`kind: port`): the recipient,
  the template key, the variables and the record, each a literal or a value from the run.
- **The module tool port**: kn-core's engine runs every `port` tool by calling the owning module's
  `POST /internal/flow-tools/calls`, as spec p3/04 C15 runs a module's job type. kn-notify is the
  first module with a tool; a new module tool needs no core code.
- **One send per visit**: the call carries an id kept across the state's retries, which kn-notify
  passes to `notify.send` as its idempotency key, so a retried step never mails twice.
- **Flow mail in the log**: `source` `flow`, the `flowRun` relationship, the run's actor as
  `sentBy`, a per-tenant hourly cap.
- **The designer** (spec p3/13) picks a template and fills its variables through two
  `JsonSchemaForm` widgets.

### Terms

| Term | Meaning |
|---|---|
| email step | A `task` state whose `tool` is `notify.email`. |
| flow mail | A message whose `source` is `flow`: queued by an email step. |
| port tool | A `flow-tools` entry of `kind: port`: run by its module through the module tool port. |
| module tool port | `POST /internal/flow-tools/calls` on a module's internal listener (C2). |
| call id | The id of one visit of a task state: made when the run enters the state, kept across that state's Retry attempts and a crash resume (C3). |

### Reference findings

1. **Inline mail.** `EMAIL_ALERT` takes `to`, `subject`, `body`, and optionally `templateId`,
   `transactional` and `replyTo` (`EAH:25-34`). With a `templateId` it uses the template's subject
   and body; a template that is not found falls back to the inline ones with a log warning
   (`EAH:113-124`).
2. **Placeholders** `${$.path}` are expanded once against the run state: HTML-escaped in the body,
   CR and LF stripped from the subject; `${raw:$.path}` inserts unescaped, and a field starting `=`
   is a JSONata expression (`EAH:40-51`, `:138-145`).
3. **One recipient**, a bare addr-spec, literal or a placeholder (`EAH:69-75`, `:129-131`). No list, no cc.
4. **The log row** is `source` `WORKFLOW` and `source_id` the flow's id (`EAH:156-166`). A record's
   mail list reads `source_id` as the record id (`ELC:89`), so flow mail never shows on the record
   it is about.
5. **Delivery is asynchronous** and its failure never reaches the run (`DES:39-40`); the step's
   result is `{emailLogId, to, subject, status}` with `status` `QUEUED` or `SUPPRESSED`
   (`EAH:168-177`).
6. **Delivery options**: `transactional: false` checks the tenant's suppression list and adds
   one-click `List-Unsubscribe`; `replyTo` sets `Reply-To`; flow mail carries
   `Auto-Submitted: auto-generated` (`DES:42-49`).
7. **No cap and no idempotency.** A flow sends as much mail as it runs, and a step repeated after
   a crash sends again.
8. **Usage** (`emf_control_plane`, 2026-11-09, aggregates). Of the 20 active steps: all set
   `to`, `subject` and `body`; none sets `templateId`, `transactional` or `replyTo`, and none uses
   `${raw:` or a JSONata `=`; `to` is a literal in 10 and a placeholder in 10; 12 are in
   record-triggered flows and 8 in scheduled ones; the longest body is 3,493 characters. The
   tenant suppression list has 3 rows in 1 tenant.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A flow step sends one mail to one recipient, taken from the step's config or from the run. | `EAH:69-75`, finding 3 |
| R2 | The mail's subject and body are filled from values of the run; values in the HTML body are HTML-escaped, and a subject cannot carry a line break. | `EAH:138-145` |
| R3 | The step succeeds once the mail is queued; delivery is asynchronous, and a delivery failure is recorded on the log entry, not on the run. | finding 5 |
| R4 | Flow mail is logged like any mail, marked as sent by a flow and naming what sent it. | finding 4 |
| R5 | Flow mail is automatic mail: `Auto-Submitted: auto-generated`. | `DES:42-44` |
| R6 | A recipient under `.invalid` is never mailed; its log entry fails. | spec p2/07 R8 |
| R7 | A step whose mail cannot be queued fails, with a reason the flow can see. | `EAH:129-152`, `:178-181` |

## 3. Deliberate changes

### The tool

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`notify.email`** is a `flow-tools` entry of kn-notify's package (`kind: port`, `owner: module:kn-notify`, `category: messaging`, usable from every trigger type). `inputSchema`: `to` (string, format `email`, ≤ 254), `templateKey` (spec p2/07's key grammar, widget `template-key`), `locale` (optional, spec p2/07's tag grammar), `variables` (optional object, default `{}`, widget `template-variables`, `x-kn-template-from: "templateKey"`), `record` (optional: a `{type, id}` resource identifier, `type` a collection name and `id` a typed wire id (p10/09 R37), or `null`); required `to` and `templateKey`; no other member. `outputSchema`: `{id, status, locale}` (the message's id, its status when the step ran, the variant's locale). `errors`: `Notify.UnknownTemplate`, `Notify.Invalid`, `Notify.LimitExceeded`, `Port.Unavailable`. `timeoutSeconds` 10, `maxTimeoutSeconds` 30, `retry` `[{errorEquals: ["Port.Unavailable", "States.Timeout"], maxRetries: 2}]`, `idempotent: true` (C3). Each member is a literal or a `.$` key at any depth (spec p3/02 C2, D14): `{"to.$": "$.record.attributes.email", "templateKey": "case.opened", "variables": {"number.$": "$.record.attributes.number"}}`. | yes | README design call 4; R1 |
| C2 | **The module tool port.** `flow-tools` gains `owner`, as `job-types` has (spec p3/04 C15): `core` for a `core` entry, `module:<id>` for a `port` entry (required with `kind: port`, refused with another kind; a tenant `flow` row has none). For a `port` entry, kn-core's engine calls the owner's `POST /internal/flow-tools/calls` (`schemas/internal/flow-tool-call.v1`) at the module's internal address (the one spec p3/04 C15's job port uses: kn-notify's loopback listener in `kn serve`, `KN_NOTIFY_INTERNAL_URL` in a split install), with `KN_INTERNAL_TOKEN`, outside the step's transaction like every tool (spec p3/03 C4), and a deadline of the task's remaining timeout, also sent as `timeoutMs` (rule 8). The request is `{callId, tenantId, tool, runId, flowId, actor, record, parameters, timeoutMs}`: `parameters` resolved and checked against the entry's `inputSchema`, `actor` the run's user id (spec p3/03 C14), `record` the run's `$.record` as `{type, id}` or `null`. The answer is `200` with `{"output": …}`, checked against the entry's `outputSchema`, or `200` with `{"error": {"name", "cause"}}`, a name the entry lists. The engine maps the rest: its deadline passed → `States.Timeout`; refused connection, `502`, `503` or `504` → `Port.Unavailable` (catchable, listed by every port entry); another status, a malformed answer, an output outside the schema or an unlisted name → `States.TaskFailed` with the status or name in `cause`. Amended by spec [p4/07](../p4/07-ports-notify.md) C20, C30: the tool is `kn-notify.email`, a `module` action of kn-notify called natively; the module tool port and the `port` kind go. | no | README design call 4 says a port tool calls a system module's port; one route keeps "a new module tool" data plus module code, never core code, as the job port did for job types |
| C3 | **One send per visit.** The engine gives each task visit a **call id** (UUIDv7): made when the run moves to the state (spec p3/03 C4), kept across that state's Retry attempts and a crash resume, new when the run enters the state again (a loop) and per map item and branch (their own child contexts). A port tool receives it as `callId`; `notify.email` passes `flow:<callId>` to `notify.send` as its `idempotencyKey`, so a second call with it answers the first message (spec p2/07 C13) and mails nothing. A core tool keeps the step id: its effect commits in the step's transaction. Amended by spec [p4/07](../p4/07-ports-notify.md) C20: the action call carries this call id as `visitId`, kn-notify's idempotency key `flow:<visitId>`. | no | spec p3/03 C4 gives a tool "the step's id", but a Retry is a new step: a send whose answer was lost (a timeout) would mail twice on its retry |
| C4 | **Templates, never inline content.** The step names a `message-templates` key; the variant, the locale choice, the escaping (values HTML-escaped in the HTML part only), the strict variables and the CR/LF refusal in the subject are spec p2/07's. Today's inline `subject` and `body` (all 20 active steps) go: Phase 7's converter makes each step a tenant template, key `flow.<flow name>.<state name>` (lower case, `-` → `_`), its variables the step's `${…}` placeholders and its `subject` and `html` the step's with `{{ name }}`, and writes the step's `variables` with one `.$` key per placeholder. Amended by spec [p4/07](../p4/07-ports-notify.md) C20: the key is `kn-notify.email`. | yes | spec p2/07 C5 ("every send goes through a template", rule 1); a template gives flow mail locale variants, one place to edit wording, history and the editor; finding 8: nothing uses raw HTML or JSONata |
| C5 | **Variables** are an object, literal or from the run. kn-notify checks them against the chosen variant's `variables` schema (spec p2/07 → Public API step 7) and refuses the reserved `tenant` and `recipient`. A failure is `Notify.Invalid`, its `cause` the constraint codes and pointers (`required at /variables/number`), never a value. | yes | R2; spec p3/03 C5 (a cause holds no record value) |
| C6 | **Locale**: the step's `locale`, else the tenant's `users.locale.default`, then spec p2/07's fallbacks. A `locale.$` reads the recipient's language from the run (`$.record.attributes.language`). | yes (new) | spec p2/07 C3 |
| C7 | **No secret variables in flow mail.** A key with a secret variable (spec p2/07's union over its variants) is refused for a flow: on save for a literal key (C8), and by kn-notify for a dynamic one (`Notify.Invalid`, cause `secretVariable at /templateKey`). kn-notify sees only the variants core's template read returns for the send's locale candidates, and refuses when any of them has a secret; a packaged key such as `user.invite` declares its secret in every variant, so it is always refused. The save check reads every variant of the key. | yes | a run's state and step snapshots keep every value (spec p3/03 R5), so a secret could not stay one; secret variables carry claim and reset links only their system senders mint, and a flow could otherwise mail `user.invite` with a link of its choosing |
| C8 | **Literal templates are checked on save** (spec p3/02 C3) by kn-core, which owns `message-templates`, in the save's `TenantTx`. With a literal `templateKey`: no variant has the key; the key has a secret variable (C7); a literal variable name the variant chosen by the tenant's default locale (spec p2/07's locale choice without a send locale) does not declare; a required variable of that variant that `variables` gives neither as a literal nor as a `.$` key; a literal value its schema refuses. Each is `422 FLOW_PARAMETERS_INVALID` at its pointer (`/data/attributes/definition/states/<state>/parameters/templateKey`, `…/variables/<name>`, `…/variables` for a missing one), detail naming the key or the variable. A dynamic key, a `variables.$` and dynamic values are checked when the step runs, and so are the variables of a key that has no variant in the default lookup (a key with only a `fr` variant in an `en` tenant, sent with `locale: fr`). The constraint codes are `templateUnknown` and `secretVariable` at `…/templateKey`, `undeclaredVariable` at `…/variables/<name>`, `required` at `…/variables`, and the schema's own code at a refused value. The tool members are found by spec p2/08's widgets (`x-kn-widget: template-key`, and `template-variables` with `x-kn-template-from`), so the check names no tool. The save's read of `message-templates` is a declared stored read (spec p2/24 §1): a profile that cannot read the collection (`VIEW_SETUP`) writes no flow, as with `users` (spec p3/02 C7). The key is not a graph edge (D2): deleting a template is not refused, and a run that names a deleted key fails `Notify.UnknownTemplate`. | yes | a flow fails on save, not at 3 a.m. (spec p3/06 C12) |
| C9 | **The record the mail is about.** `record` absent: the run's record (`$.record`'s `type` and `id`; spec p3/07 C6 and C9), or none; `null`: none; an object: that record, stored as given and not read (spec p2/07 D7). The message's `record` relationship puts flow mail on that record's timeline through kn-notify's `email-messages` activity source (spec p2/30), with no shell change. | yes | the job the inventory row names; finding 4: today it never shows there |
| C10 | **The step succeeds when the mail is queued.** Its output is `{id, status, locale}`; delivery runs as for every message (spec p2/07 → Delivery), and its outcome is on the log, never on the run: a `.invalid` recipient's message ends `FAILED` `RESERVED_RECIPIENT` while the step succeeded. | yes | R3, R6 |
| C11 | **Answers to tool errors.** kn-notify maps its send checks: `UNKNOWN_TEMPLATE` → `Notify.UnknownTemplate`; a field error (a variable, the recipient, a reserved name, a secret variable) or `TEMPLATE_RENDER_FAILED` → `Notify.Invalid`; the cap (C13) → `Notify.LimitExceeded`; core's template read failing or timing out → `503`, so `Port.Unavailable`. A tenant that is not `ACTIVE` is `States.TaskFailed`. | yes | R7; named errors reach Retry and Catch (spec p3/03 C6) |

### Flow mail

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **Flow mail in the log.** kn-notify queues it through the same send as `notify.send` (spec p2/07 → The `notify.send` port) with `source` `flow`, and stores the run: `notify.email_message` gains `flow_run_id`, the `email-messages` resource the relationship `flowRun` (`flow-runs`, the run that sent it, or `null`) and the log `filter[flowRun]`. `sentBy` is the run's actor. The run's `flow-runs` row keeps the flow and its version, so the log no longer names the flow itself. | yes | R4; finding 4 |
| C13 | **A per-tenant hourly cap on flow mail**: `notify.flows.max-sends-per-hour` (kn-notify's package; integer 0–100000, default 1000, scopes P T N, a tenant at most the inherited value, exposure admin). A send that would make the tenant's flow mail created in the last hour exceed it queues nothing and is `Notify.LimitExceeded`, `cause` the seconds until the oldest counted send leaves the hour. A replayed call (C3) is not counted. The API cap (`notify.api.max-sends-per-hour`) counts `source` `api` only; system mail stays uncapped. | yes (new) | finding 7: a flow that triggers itself would mail without end; rule 1 |
| C14 | **No send permission on the run.** An email step needs no `SEND_EMAIL` of the run's actor: the flow's author, who holds the admin-grade `MANAGE_WORKFLOWS` (spec p3/06 Q1), chose the template and the recipients. `SEND_EMAIL` stays the gate of the public send, where the caller chooses both. | no | a member's record write must be able to start a flow that mails the customer (12 of the 20 active steps are in record-triggered flows) |

### The designer

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **`JsonSchemaForm` gains two widgets** in spec p2/08's vocabulary, which spec p3/13's task form renders (13 C8): `template-key`, a select of the tenant's template keys (one option per key, labelled with the `name` of the variant the tenant's default locale chooses), with a "New template" link that opens the generic editor of `message-templates` (spec p2/19; spec p2/41's route `core.config.new`) in a new tab and reloads the keys when the form is focused again; and `template-variables`, an object with one generated field per variable of that variant of the key named by the sibling member `x-kn-template-from` (its schema, its `required`), each with 13 C8's value or "from the run" toggle. With a dynamic key the variables are a JSON object editor. | yes | the author fills a template's variables by name instead of writing JSON; finding 8: today every author writes the body in the step |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Inline `subject` and `body` | C4: every send is a template; Phase 7's converter writes one per step | finding 8 |
| `templateId`, and its silent fallback to inline content | the key is `templateKey`; a missing template fails the step (C8, C11) | 0 of 20 active steps; finding 1 |
| `transactional: false`, the suppression check, `List-Unsubscribe`, the `SUPPRESSED` status | Phase 5 (`notify.suppression-unsubscribe`), with the unsubscribe routes | 0 of 20 active steps; 3 suppression rows in 1 tenant |
| `replyTo` | when a tenant needs it: an optional `replyTo` input or a template attribute; the input schema is additive | 0 of 20 |
| `${raw:…}` and `=` JSONata | kn-template has no unescaped output and no expressions (spec p2/07); a choice state or a pass state computes a value first | 0 of 20 |
| `to`, `subject` and `emailLogId` in the step's output | the output is the message's `id`, `status` and `locale`; the subject is on the log | — |
| Several recipients, cc, bcc, attachments | not supported today either; a map state sends one mail per item (each its own message) | finding 3 |
| `source_id` = the flow's id | the `flowRun` relationship (C12) | finding 4 |

## 5. Open questions

None for Craig: the slice keeps every job of today's email action (finding 8) and the changes are
design calls.

### Design calls (recommended; the reviewer may overturn)

- **D1. A generic module tool port**, not a kn-core handler that calls `notify.send`. A handler in
  core would need core code for every module tool (Phase 4's protocol v2 replaces the internal
  token, not the shape). The port's answer separates a tool error (`200` with `error`) from a
  transport failure (a status), so the engine needs no module's error names.
- **D2. The template key is not a reference.** A key names every variant of a template (spec
  p2/07: natural key `key` + `locale`); spec p2/08's `x-kn-ref` names one item, so a `restrict`
  edge would refuse deleting any one locale. The flow rules check the key on save (C8), like
  `runAs` (spec p3/02 D13), and a run of a deleted key fails with a named error.
- **D3. The call id belongs to the engine**, not to kn-notify: the engine alone knows that two
  steps are attempts of one visit. kn-notify's existing idempotency key does the rest.
- **D4. The step does not wait for delivery.** Today it does not either (R3); a flow that must
  react to a failed delivery is a later feature (an `email-messages` event, Phase 5's providers).
- **D5. Flow mail has its own cap** rather than the API's: a busy tenant's flows would otherwise
  use up the budget of users sending from the UI, and an author can lower it per tenant.

## 6. Test map

### Black-box (`acceptance/automation/tests/email-step.spec.ts`, `forSlice('p3/10')`)

Each case makes its own template (`support/mail.ts`) and recipient (`@example.com`, unique per
case) and reads the mail from the stack's Mailpit (`MAILPIT_URL`, as `acceptance/platform`; a
case fails without it, never skips). The record-trigger case is nested under `forSlice('p3/07')`
too, so it waits for both slices.

| Rule | Test |
|---|---|
| C1, C2 | `email-step.spec.ts › the email step is a port tool of kn-notify` |
| R1, R2, R5, C1, C4, C5, C10 | `email-step.spec.ts › an email step sends its template to the recipient from the run` |
| R4, C12 | `email-step.spec.ts › flow mail is logged with its run and its actor` |
| C9 | `email-step.spec.ts › an explicit record links the mail and null links none` |
| C9 | `email-step.spec.ts › a record-triggered step links the mail to its record` (also `forSlice('p3/07')`) |
| C6 | `email-step.spec.ts › the step's locale picks the template's variant` |
| R7, C11 | `email-step.spec.ts › an unknown template fails the step with Notify.UnknownTemplate` |
| C5, C11 | `email-step.spec.ts › variables the template refuses fail the step with Notify.Invalid` |
| C8 | `email-step.spec.ts › a literal template is checked on save` |
| C7 | `email-step.spec.ts › a template with a secret variable is refused for a flow` |
| R6, C10 | `email-step.spec.ts › an .invalid recipient fails delivery, not the step` |
| C13 | `email-step.spec.ts › flow mail over the tenant's hourly cap fails with Notify.LimitExceeded` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C2 | `core_flow_runs::ports::a_port_tool_calls_its_owner_with_the_call`, `…::a_tool_error_is_its_name`, `…::an_unlisted_name_is_task_failed`, `…::an_output_outside_the_schema_is_task_failed`, `…::refused_and_503_are_port_unavailable`, `…::the_deadline_is_the_tasks_remaining_timeout` | kn-core |
| C2 | `core_metadata::flows::owner_is_required_with_port_and_refused_otherwise` | kn-core |
| C3 | `kn_core::records_it::flow_runs::a_retry_keeps_the_call_id`, `…::a_resume_after_a_crash_keeps_the_call_id`, `…::reentering_a_state_makes_a_new_call_id`, `…::map_items_have_their_own_call_ids` (on PostgreSQL, beside spec p3/03's engine tests) | kn-core |
| C3 | `kn_notify::tools::it::a_repeated_call_answers_the_first_message_and_mails_once` | kn-notify |
| C8 | `core_flows::templates::unknown_key_is_refused_at_its_pointer`, `…::undeclared_and_missing_variables_are_refused`, `…::a_dynamic_key_is_not_checked`, `…::the_default_locale_variant_is_the_one_checked` (the module is named for the widgets it reads, not for kn-notify) | kn-core |
| C7 | `kn_notify::tools::it::a_secret_variable_is_refused_for_a_flow` (a dynamic `user.invite`) | kn-notify |
| C9 | `kn_notify::tools::it::the_runs_record_is_the_default_and_null_clears_it` | kn-notify |
| C11 | `kn_notify::tools::it::send_errors_map_to_tool_errors` (each row), `…::a_core_read_timeout_answers_503` | kn-notify |
| C12 | `kn_notify::tools::it::a_member_actor_sends_without_send_email` (the run and the actor on the message), `kn_notify::tools::it::filter_flow_run_lists_the_runs_mail` | kn-notify |
| C13 | `kn_notify::tools::it::the_flow_cap_counts_flow_mail_only`, `…::a_replay_is_not_counted`; the setting's `at-most-inherited` check is spec p1/04's | kn-notify |
| C14 | `kn_notify::tools::it::a_member_actor_sends_without_send_email` | kn-notify |
| C15 | `JsonSchemaForm.test.tsx › template-key lists each key once with its default-locale name`, `› template-variables follows the sibling key`, `› a dynamic key gives a JSON editor` | kn-sdk-web |
| Wiring | the `route_table` snapshot of `kn_notify::api::tests::owned_prefix_fallback_is_audited_and_does_not_shadow_core` (the new internal route); `kn/tests/notify.rs › a_flow_email_step_reaches_the_smtp_sink_through_the_loopback_listener` | kn-notify; kn |

## 7. Contracts touched

kn-protocol, as spec text until Craig approves:

- `schemas/catalogs/flow-tools.v1.schema.json`: `owner` (`core`, `module:<id>`), required with
  `kind: port` and `core`, refused with `flow` (C2).
- `packages/system-modules/kn-notify/records/flow-tools.json` (new): the `notify.email` entry (C1);
  its input and output are also `schemas/flows/tools/notify.email.v1.schema.json`.
- `schemas/internal/flow-tool-call.v1.schema.json` (new): the request and both answers (C2);
  `openapi/internal/notify.yaml`: `POST /internal/flow-tools/calls`, caller kn-core.
- `schemas/notify/email-message.v1.schema.json` and `openapi/notify/email-messages.yaml`: the
  `flowRun` relationship and `filter[flowRun]` (C12); `source` documents `flow`.
- kn-notify's `platform/setting-definitions.json`: `notify.flows.max-sends-per-hour` (C13).
- `schemas/metadata/x-kn-annotations` (spec p2/08's vocabulary): the widgets `template-key` and
  `template-variables` and the keyword `x-kn-template-from` (C15).
- `errors.yaml`: the constraints `templateUnknown` and `toolOwnerInvalid`, and the flow uses of
  `secretVariable` and `undeclaredVariable`. The tool error names `Notify.UnknownTemplate`,
  `Notify.Invalid`, `Notify.LimitExceeded` and the engine's `Port.Unavailable` are
  `schemas/flows/flow-run-error.v1.schema.json`'s (spec p3/03's error-name list), not
  `errors.yaml`'s, which holds API codes.
- `schemas/config/types/flow-tools.v1.schema.json` and `schemas/metadata/package.v1.schema.json`
  gain `owner` from kn-core's build (`KN_UPDATE_DOCS=1`), copied in a regeneration PR, as for
  earlier slices.

## 8. Docs to update

- kn-notify `CLAUDE.md` (kn-notify has no `.claude/docs/`): the module tool port, `notify.email`,
  flow mail, the cap.
- kn-core `CLAUDE.md` and `docs/flows.md`: port tools, the call id, `flow-tools.owner`, the
  template save checks.
- kn-sdk-web `CLAUDE.md`: the two widgets.
- This status line; [`README.md`](README.md) row 10; `acceptance/automation/README.md` (done
  here); `inventory/features.yaml` `notify.email-alert-action` (test ids done here, `status` when
  built).
