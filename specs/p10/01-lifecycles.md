# P10.01 — Lifecycles: declarative state machines on a collection, transitions as records

> **Status:** 🟢 Built (2026-12-16), in the combined p10 PR, except the UI parts named below. Built in kn-core: R1-R28, R30-R32 (R10 in-use counts, R2 `IN_USE` refs on the field's delete and on a picklist option's removal, R13 and R22-R23 approvals `outcomeTransitions`, R19 `meta.transitions` with `?withTransitions=true`, R27 retention job `core.lifecycles.retention`, R28 read scope of `record-transitions`), the unit tests `check_order`, `guard_judged_on_stored_values`, `guard_error_fails_closed`, and the integration tests of §6. `@kn/blocks` has the pure model of `meta.transitions` (`transitionSets`, `firableTransitions`). **Not built:** the kn-shell record-page action (a button per `firableTransitions` entry, a dialog for `reason`, `effectiveDate` and `inputs`) and the acceptance cases of §6 that run on the stack (listed there). The dedicated setup list and forms are built. Spec notes from the build: the subject of a transition record is the `record` polymorphic lookup (`filter[record][eq]`, not `recordId`); `record.transitioned` is not `triggerable` (that catalog flag is audit-only), so a flow reacts through a record trigger on `record.updated` `changedFields`; PRIORVALUE and ISCHANGED are valid in a guard (amends p2/47 R16: a guard is a rule condition); a create row has a null `recordVersion`; an `approvalOnly` transition fired directly answers `409 TRANSITION_NOT_ALLOWED`; R10 narrowing `createStates` is allowed (only a state a record holds blocks), and binding a field whose stored value is null or not a state is `409 IN_USE` (a null record could never leave its state); `approvalOnly` transitions are listed in `meta.transitions` whatever the permission (flagged `approvalOnly`); a retention window of `0` keeps every row (`Log::keeps`); R28's read scope needs the access stage to refuse the collection (`readPermission` `VIEW_ALL_DATA`), as flow runs' does, so a refused caller reads by the pair or by id and the filter-less list stays `403`, and a record-only filter is `400 required` for an admitted caller. (Drafted 2026-12-15.) Security slice: it decides who may move a record between
> states, adds a pipeline stage that refuses direct writes to a field, and reads the held-permission
> fact that p2/47 adds. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-metadata`, `core-authz`, `core-api`, `core-flows`,
> `core-approvals`, `core-events`), kn-sdk-web (`@kn/blocks` transition actions), kn-shell (setup
> page, record-page action), kn-cli (`kn config` knows the type), kn-dev (acceptance, inventory) ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta has a picklist `status` field that any writer
> sets, validation rules that cannot read the stored value, and approvals (p3/11). This spec reads
> Kelta Next at `origin/main` `2112f4cbd`: the write pipeline's stage list
> (`kn-core/crates/core-metadata/src/pipeline.rs`, header), the approval lock (`lock.rs`) and
> pinned process (`core-approvals/src/pinned.rs`), the system-maintained refusal (`errors.yaml`
> `systemMaintained`), record history (`history/data.rs`), and the record entry's callers
> (`core-api/src/records.rs`: `tool_call`, `bulk_call`, `composed_call`).

"Spec pN/NN" names another slice and its terms are used as defined there: p2/15 (picklists), p2/16
(formulas), p2/26 (validation rules), p2/30 (record history), p2/47 (seal rules and prior-value
functions, a draft this spec builds on), p3/06 (record tools), p3/07 (record triggers), p3/11
(approvals), p9/03 (tree scope). Slice 02 (atomic writes) is spec p10/02, slice 07 (data
snapshots) is spec p10/07.

## 1. Scope

Inventory rows: new `core.metadata.lifecycles`, `core.api.record-transitions`,
`core.flows.record-transition`.

**The jobs.** Many business records move through a fixed set of stages: a quote (draft, sent,
accepted, expired), an invoice (draft, issued, paid, void), a leave request, a multi-stage run.
Each stage has rules: which stages may follow which, who may make the move, what must be true
first, what must be said (a reason, an effective date), and what happens next (a flow, an
approval). Today a tenant gets a picklist field that every writer can set to anything, validation
rules that cannot tell which stage the record came from (until p2/47), and a flow per resource to
imitate a machine. That is one hand-built workflow per collection, and nothing stops a flow, a
bulk job or an API caller from writing the stage field directly.

**What this slice makes work.** Four parts, designed together.

1. **A `lifecycles` config type.** One item binds a collection's picklist field to a graph of
   states and named transitions. Each transition has the states it leaves, the state it enters,
   an optional guard formula, an optional permission, whether it needs a reason or an effective
   date, fixed field changes and approval gating. It is data: no code per collection.
2. **Transition-managed fields.** Once a lifecycle binds a field, the write pipeline refuses every
   write that changes that field except a transition. A direct `PATCH`, a flow's `record.update`,
   a bulk row and a cascade clear are refused; the one writer is the transition engine.
3. **Firing.** `POST /api/record-transitions` fires one named transition on one record: it checks
   the state, the permission and the guard, writes the record through the normal pipeline, and
   writes a **transition record** (who, when, from, to, reason, effective date) in the same
   transaction, with one event.
4. **Reads.** A record read can list the transitions the caller may fire now, and a read of the
   transition records is the record's stage history.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/lifecycles.spec.ts` and
`acceptance/automation/tests/record-transition.spec.ts`, every case `forSlice('p10/01')`.

## 2. Behavior

There is nothing to keep from the reference. The rules are new.

### The config type

| # | Rule |
|---|---|
| R1 | `lifecycles` is a config type with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`), `moduleWrite: user`, writable with `CUSTOMIZE_APPLICATION`. Attributes: `name`, `displayName`, `description`, `active` (default `true`), `collection` (`x-kn-ref` to `collections` by name, `onDelete: restrict`, immutable after create: `400 immutable`), `field` (a field name of the collection, immutable), `initialState`, `createStates` (states a record may be created in; default `[initialState]`), `states`, `transitions`. A collection takes at most `lifecycles.max-per-collection` active lifecycles (a setting, seeded 5), one per `field`; a system collection takes none (`400 systemCollection`). |
| R2 | `field` must be a single-valued `PICKLIST` field with a **restricted** option source (spec p2/15 R2), not `systemMaintained`, not computed, not encrypted, not `immutable`, and not the owner field (`400 lifecycleField` at `/data/attributes/field`). A field another active lifecycle binds is `409 unique`. The field's name and picklist are `x-kn-ref` targets: the field cannot be deleted while bound (`409 IN_USE`), and a picklist option a state names cannot be removed (retiring one is allowed: spec p2/15 R3). |
| R3 | `states` is a list of `{name, final, description}` (at most `lifecycles.max-states`, seeded 50). Every `name` is an option of the field's picklist, and every active option of the picklist is a state (`400 lifecycleState` at `/data/attributes/states/<i>/name`, or at `/data/attributes/states` for a missing one). `initialState` and every `createStates` entry are states. `final: true` means no transition leaves the state; a non-final state with no transition out is allowed (a tenant adds the way out later) and is flagged in `meta.warnings` on save. |
| R4 | `transitions` is a list of `{name, displayName, from, to, guard, guardMessage, permission, reason, effectiveDate, inputs, set, approvalOnly}` (at most `lifecycles.max-transitions`, seeded 200). `name` is unique in the lifecycle (the key grammar of R1). `from` is a non-empty list of states, `to` one state, and `to` is not in `from` (a self-transition is not a stage change: `400 lifecycleTransition`). Two transitions with the same name are `409 unique`. A final state is never in a `from`. |
| R5 | `guard` is a boolean formula (spec p2/16) over the record **as it would be after the transition's field changes** (`inputs` and `set` applied), compiled on save as a validation rule's condition is (spec p2/26; `400 FORMULA_INVALID` at `/data/attributes/transitions/<i>/guard`, `meta.diagnostics`), and it may not read a protected field (`PROTECTED_FIELD`). `PRIORVALUE(field)` and `ISCHANGED(field)` are valid in a guard (spec p2/47 R16 gains this surface; §5 Q3), so a guard can say "the amount is unchanged since the last stage". A null result is false. `guardMessage` (1–1000 characters) is served as written when the guard is false. |
| R6 | `permission` (optional) names an entry of the `permissions` catalog (`x-kn-ref`, `400 reference` otherwise). The caller must hold it to fire this transition (R16). Absent, the caller needs only the record's `edit` access. The permission is data: a tenant makes "approve" a permission its finance profile holds and its sales profile does not. |
| R7 | `reason` and `effectiveDate` are each `none` (default), `optional` or `required`. `inputs` is a list of field names of the collection (never the bound field, an audit field, a system-maintained, computed, protected or server-only field) that the request may set in the same write; each is still written under the caller's field security (spec p2/24). `set` is a list of `{field, value}` fixed changes applied on every firing, validated as approval field updates are (spec p3/11 C12: the field exists, is writable by the author, is none of the forbidden kinds; `400 unknownAttribute`, `400 fieldUpdateNotAllowed` at `/data/attributes/transitions/<i>/set/<n>/field`). |
| R8 | `approvalOnly: true` means no caller fires the transition directly: only an approval outcome does (R22). The transition still appears in the list of R19 with `approvalOnly: true`, so a client offers "submit for approval" instead of "do it". |
| R9 | **Saving is whole-graph.** A lifecycle is one config item, so the graph is checked as one: every state reachable from `initialState` or a `createStates` entry (an unreachable state is `400 lifecycleState` in `meta.unreachable`), no transition names a state outside `states`, `from` lists hold no duplicates. A rule failure leaves the stored lifecycle unchanged. Deactivating a lifecycle (`active: false`) lifts R11's refusal: the field is an ordinary picklist again (R12). |
| R10 | **Changing a lifecycle that records already use.** Removing a state that some record holds is `409 IN_USE` (narrowing `createStates` is allowed) with `meta.state` and `meta.count` (a bounded count: `meta.countCapped` true past `lifecycles.in-use-count-cap`, seeded 10 000). Adding or removing transitions, changing a guard, a permission or `set` is allowed at any time and applies to the next firing; it never rewrites a stored transition record. Binding a lifecycle to a field that already holds records is allowed when every stored value is a state (`409 IN_USE` with `meta.state`, the blank state for a null, otherwise), and writes no transition records for them (the first firing's `fromState` is the stored value). |

### The bound field

| # | Rule |
|---|---|
| R11 | **Transition-managed.** While an active lifecycle binds `field`, the pipeline refuses a write that **changes** it, from any actor, with `400 transitionManaged` at `/data/attributes/<field>` (`Field '<f>' is managed by lifecycle '<l>' and changes only through a transition`). A write that supplies the stored value is a no-op for the field and is not refused. The refusal is a new stage 4b, directly after the system-maintained stage (4) and before identity and coerce (5, 6), and it runs on API callers, flows, bulk rows, approval field updates, imports and cascade clears. The one writers it admits are the transition engine (R14) and `Actor::Platform` writers (migrations and package installs), which do not meet lifecycles. |
| R12 | **Create.** A create with the field absent takes `initialState` (the field's default is set by the pipeline, spec p2/15 R7). A create that supplies a state in `createStates` is accepted; any other value is `400 transitionManaged` at the field. This is how an import lands records in later states: the tenant lists the states a record may be created in (data, rule 1). A create writes the first transition record (R17, `transition` null). |
| R13 | **Approval field updates may not write the bound field.** A process's `fieldUpdates` entry naming a bound field is refused on save (`400 transitionManaged` at the entry's `field`, the check of spec p3/11 C12 gains this case) and, for a lifecycle bound later, at the next write of the process. The way an approval moves a record is `outcomeTransitions` (R22). |

### Firing a transition

| # | Rule |
|---|---|
| R14 | **`POST /api/record-transitions`** (`application/vnd.api+json`) fires one transition. Body: `type` `record-transitions`; `attributes`: `transition` (required, a transition name), `lifecycle` (optional: required only when the collection has several active lifecycles and the name is ambiguous across them: `400 required` at `/data/attributes/lifecycle`), `reason` (string ≤ 2000), `effectiveDate` (an RFC 3339 date), `fields` (an object of the transition's `inputs`); `relationships.record` (polymorphic, `{"type": "<collection>", "id": "<id>"}`, as spec p3/11 C3's submit). It answers `201` with the transition record as a resource object, `meta.record` holding the record's new `ETag`, and no `Location` (`x-kn-no-location`). The route is one explicit route of kn-core's router (rule 7) and an `x-kn-tree` tag of the record writes. An `If-Match` precondition on the record is honoured (`412` as for `PATCH`). |
| R15 | **Check order.** First failure answers; nothing is written. (1) The body (`400` at its pointer); the lifecycle and transition exist and are active (`400 reference` at `/data/attributes/transition`). (2) The record is readable by the caller (`404` otherwise: owner scope, tree scope and row predicates, as `GET`). (3) The record is read under its row lock inside the transaction (the pipeline's `update_admission`). (4) Admission refusals the write meets in order: the seal rule (`409 RECORD_SEALED`, spec p2/47 R13), the pending-approval lock (`409 RECORD_LOCKED`, p3/11 C11; the approval outcome of R22 is exempt as a platform writer is), then `412`. (5) The record's current state is in `from` (`409 TRANSITION_NOT_ALLOWED`, R18). (6) The permission (R16). (7) `reason`, `effectiveDate` and `fields` against R7 (`400 required` or `400 unknownAttribute` at the pointer). (8) The write, with the guard at the rule stage (R16). A guard that is false is `422 TRANSITION_GUARD_FAILED`. |
| R16 | **Who may fire.** The caller needs (a) `edit` on the record through the usual gate, (b) the transition's `permission` when it has one (held-permission fact, spec p2/47 C3; no `MODIFY_ALL_DATA` shortcut: a permission that is named is held explicitly, as p2/47 Q2), and (c) nothing on the bound field itself: a profile whose field security makes the status read-only may still fire transitions, since the transition is the authorization. Fields in `inputs` and `set` are written under the caller's own field security; a caller who may not write an `inputs` field is `403 FORBIDDEN` at its pointer. A caller who lacks (b) gets `403 FORBIDDEN` and the refusal never says which permission would pass. A caller who cannot see a record gets `404` first (R15 step 2). A guard runs as a validation rule: after validation stages 7 and 8, with `RuleHook::check` fed the stored record as the before image (spec p2/47 R18), so a guard is evaluated once per firing. |
| R17 | **One transaction.** The firing writes, in one `TenantTx` and through the record pipeline (every stage, history, the record event): the bound field (and `set`, and `inputs`), the record's version, and **one transition record** (§ Transition records), then enqueues the outbox events of R20. A failure at any step writes none of them. There is no no-op firing: `to` is never in `from` (R4). |
| R18 | **`409 TRANSITION_NOT_ALLOWED`** answers a firing whose record is not in a `from` state of the named transition. `meta.state` is the record's state, `meta.transition` the requested name and `meta.allowedTransitions` the list R19 would serve to this caller for the stored record (names only, no guard reasons). It is not a field error, so no pointer. A concurrent firing that wins the row lock first makes the second one see the new state and answer this `409`. |
| R19 | **Listing legal next transitions.** Every resource object of a collection with an active lifecycle served by `GET /{collection}/{id}` carries `meta.transitions`: for each bound field an entry `{lifecycle, field, state, available: [{name, displayName, to, reason, effectiveDate, inputs, approvalOnly}]}`. `available` holds the transitions whose `from` holds the state, whose permission the caller holds, and whose guard is true on the stored record with no inputs (a guard that errors counts false). A list route serves it only with the query parameter `withTransitions=true` (a name with a character outside `a-z`, spec p2/40 G3), at most `lifecycles.max-list-transitions` rows per page (seeded 100, `400 pageTooLarge` past it). The entry is advisory: firing re-checks everything. A collection with no lifecycle serves no `meta.transitions`. |
| R20 | **Events.** A firing enqueues, in the write's transaction: the record's own `record.updated` event (spec p1/05, with `changedFields` naming the bound field), and one **`record.transitioned`** event (new catalog entry, §7). Its data holds `collection`, `recordId`, `lifecycle`, `transition`, `fromState`, `toState`, `transitionId`, `effectiveDate`, `actor`, `changeSource` and no free text (`reason` is not in the event: it can hold personal data). A flow starts on it as any catalogued event does (spec p3/09), with a `condition` over the event's data. A tenant does not need code to react to a transition. |

### Approvals and flows

| # | Rule |
|---|---|
| R21 | **A flow fires a transition with `record.transition`**, a core `flow-tools` entry (`kind: core`, `category: records`, flow access `write`, spec p3/06 C12) with input `{collection, id, transition, lifecycle?, reason?, effectiveDate?, fields?}` and output the transition record as a resource object. It is the run's actor through the same record entry (`tool_call`, spec p3/06 C3) in the step's transaction, with `changeSource` `WORKFLOW` and the run on the transition record (`flowRun`). Its errors are the route's: `Record.Forbidden`, `Record.Conflict` (`TRANSITION_NOT_ALLOWED`, `RECORD_SEALED`, `RECORD_LOCKED`), `Record.Invalid` (the guard, the inputs). A `record.update` that changes a bound field is `Record.Invalid` with R11's code. A literal transition name is checked on save (`400 reference` at its pointer: the lifecycle config's `x-kn-ref`), a dynamic one when the step runs. |
| R22 | **An approval moves a record by naming a transition.** `approval-processes` gain `outcomeTransitions` (`{submit?, approve?, reject?, recall?}`, each a `{lifecycle, transition}`), the counterpart of `fieldUpdates` (p3/11 C2, C9) and applied in the same transaction as the outcome. The transition is fired as `Request::approval_outcome(...)` (change source `APPROVAL`, the acting user attributed, the request on the transition record as `approvalRequest`): the transition's `permission` is **not** required (the approver's decision is the authority), its `from` and guard **are** checked, `reason` is the decision's comment, and a transition marked `approvalOnly` is admitted only here. A failing check fails the decision's `PATCH` with the transition's status and code and writes nothing (the request stays pending). A `submit` outcome transition fires **before** the lock starts, so a "submit" move (draft to in-review) is one write with the request's creation. Saving a process checks every named transition against the process's own collection (`400 reference` at its pointer); the record's state is judged at the decision, not at the save. |
| R23 | **A pending approval and a lifecycle never fight over a record.** While the request is pending the record is locked (p3/11 C11): a firing is `409 RECORD_LOCKED`, except the approval outcome (R22). A process that would apply `outcomeTransitions.approve` to a record that is no longer in a `from` state fails the decision as R22 says; the approver sees `409 TRANSITION_NOT_ALLOWED` and the request stays pending for an admin to cancel. |
| R24 | **Seals compose, and do not merge.** A seal rule (spec p2/47) is judged on the stored record at admission before the transition's checks. A tenant that seals an issued invoice and still wants it voided adds the bound field and the transition's `set` and `inputs` fields to the seal's `allowedFields`, or names an `overrideBy` permission the voiding profile holds. The lifecycle never relaxes a seal and a seal rule is not generated from a state (§5 Q4). A `RECORD_SEALED` answer from a firing carries R8's `meta` of p2/47 and no lifecycle detail. |

### Transition records

| # | Rule |
|---|---|
| R25 | **`record-transitions` is a system data collection** (kind `data`, tenant-scoped, carrying the subject record's org node as every node-scoped record does, spec p9/03; to confirm the column name). Attributes: `collection` (name), `recordId` (uuid), `lifecycle`, `transition` (null for the create row of R12), `fromState` (null on create), `toState`, `reason`, `effectiveDate`, `recordVersion` (the version number the write made when the collection tracks history, else null), `createdAt`. Relationships: `actor` (to `users`, the acting user; null for a platform write), `flowRun`, `approvalRequest`. `changeSource` mirrors the history values (`API`, `WORKFLOW`, `APPROVAL`, `IMPORT`). The row is written once and never changes. |
| R26 | **Append-only.** `PATCH` and `DELETE` of a transition record by any caller is `403 FORBIDDEN` (`immutable`); a bulk job, a flow and a cascade cannot write the collection. The only deleter is retention (R27). A deleted subject record keeps its transitions, as it keeps its versions (spec p2/30 R8), readable by a caller with an all-row read scope on the collection (spec p2/30 C9). |
| R27 | **Retention.** A setting `lifecycles.transition-retention-days` (seeded `0`: keep) names the age after which transition records go; the retention job type `core.lifecycles.retention` joins p3/04's catalog, bounded and uncounted as C4–C7 there, and writes no event. Legal-hold and erasure interplay is spec p10/08's. |
| R28 | **Reads.** `GET /api/record-transitions` and `/api/record-transitions/{id}` follow the subject record's own authorization (p2/30 C2): read on the subject collection, owner scope, tree scope and row predicates; a row whose record the caller cannot read is absent (a `404` for one id). A list without `filter[recordId][eq]` needs an all-row read scope for the collection named by `filter[collection][eq]` (both required together, `400 required` for either alone), else `403`. Filters: `lifecycle`, `transition`, `fromState`, `toState`, `effectiveDate`, `createdAt`; newest first; JSON:API paging. `reason` is shown as a field of the transition record readable by anyone who may read it: a tenant whose reasons are sensitive makes the statement `required: none`. |
| R29 | **Fields in a transition record's own read are as the record's.** The bound field's name appears as written at the time (a field rename keeps history, since the stored key is the field id, spec p2/30 C3); a field the collection no longer has is dropped from the served attributes. |

### Limits and failure

| # | Rule |
|---|---|
| R30 | **Guards and `set` run on the record's own fields only.** Cross-record conditions (a parent's state, a count of children) are out of scope (§4). A guard evaluates with the formula limits of rules (spec p2/26) and the stored record's values as the pipeline holds them, **not** as the caller sees them (the guard is a fact about the record, as p2/47 R14); an evaluation error is `409 TRANSITION_GUARD_ERROR` naming the lifecycle and transition (fail closed). `meta` never carries a field value. |
| R31 | **Every config change broadcasts** (CLAUDE.md rule 3): the lifecycle registry mutates only in a `ConfigChanged` handler, and a firing reads the lifecycle from the pipeline's definition snapshot taken with the collection (a stale-definition retry is the route's own, spec p1/08 C21). |
| R32 | **A lifecycle is a security-grade config change.** Writing, relaxing (removing a `permission`, a guard or `approvalOnly`), deactivating or deleting one needs `CUSTOMIZE_APPLICATION`, is classed as an access attribute for config plans (spec p2/31 R21, R49), so a git apply of such a step needs the signed approval (spec p2/37 R10), and emits the audit event `lifecycle.changed` (category `config`). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The stage field is **not writable directly** by any caller once a lifecycle binds it: `400 transitionManaged`. Today's picklist `status` takes any value. | Yes | One writer per stage change is what makes the stage trustworthy; a flow or bulk job that wrote it would defeat the machine. |
| C2 | A transition is **a resource**: `POST /api/record-transitions`, not `POST /{collection}/{id}/status-transitions`. | Yes | Rule 2 and rule 7: one explicit route, JSON:API's create of a command resource (as `org-node-provisions`, p9/12, and approval requests, p3/11 C3), no per-collection route. |
| C3 | Stage history is a **collection of records**, not a log: readable, filterable, authorised by the subject record, retained by a setting. | Yes | The reference's only audit of a stage is a version of the whole record (p2/30), which cannot answer "who approved it and why". |
| C4 | Approvals move records by `outcomeTransitions`, and `fieldUpdates` may not write a bound field. | Yes | Two writers of one field is the failure mode this slice exists to close. |
| C5 | Two new codes: `TRANSITION_NOT_ALLOWED` (409) and `TRANSITION_GUARD_FAILED` (422), plus `TRANSITION_GUARD_ERROR` (409) and the field code `transitionManaged` (400). | Yes | One code per refusal a client can act on. |
| C6 | `PRIORVALUE` and `ISCHANGED` are valid in a transition guard (an addition to p2/47 R16's surfaces). | no | A guard is a rule with a name; §5 Q3. |
| C7 | New settings: `lifecycles.max-per-collection`, `lifecycles.max-states`, `lifecycles.max-transitions`, `lifecycles.in-use-count-cap`, `lifecycles.max-list-transitions`, `lifecycles.transition-retention-days` (spec p2/40's setting grammar; namespace `lifecycles` added to core's `settingNamespaces`). | no | Rule 1: no limit is a code constant. |
| C8 | One new flow tool `record.transition`, one new event type `record.transitioned`, one new system collection `record-transitions`, one new config type `lifecycles`, one new retention job type. | Yes | Catalog entries, seeded in core's package; no per-tenant code. |

## 4. Not ported

Nothing. These are not in this slice, and each has a stated route:

- **Cross-record guards** (a child may close only when its parent is open; an invoice may issue only
  when every line is priced). A module's before-save hook remains the way (spec p4/11), or a later
  slice adds a related-field read to a guard.
- **Timed transitions** (an offer expires after 14 days). A scheduled job (p3/01) that queries and
  fires `record.transition` is the way; the transition record names the flow run.
- **Parallel or hierarchical states.** One field is one machine; two independent dimensions are two
  fields with two lifecycles (R1).
- **Undo.** There is no "revert a transition"; a tenant models a reverse move as a transition
  (`void`, `reopen`), which keeps the history honest.

## 5. Open questions

For Craig. Each has my recommendation.

1. **One config item or child items?** A lifecycle is one item holding `states` and
   `transitions` (R1, R9), or `lifecycle-states` and `lifecycle-transitions` children as
   `validation-rules` and `seal-rules` are. *Recommend one item*: the graph is valid or invalid as a
   whole, a half-applied plan would strand records, and a git diff of one file shows a whole stage
   change; the per-rule diffs of p2/47 do not apply to a machine.
2. **Must the field be a picklist?** R2 requires a restricted `PICKLIST`. A free string cannot be
   checked against states without a second source of truth. *Recommend the picklist*: labels,
   colors and retirement already work (p2/15), and the states are the options.
3. **Prior-value functions in guards** (C6). They are the only way a guard sees "the amount did not
   change since the last stage". p2/47 R16 allows them in validation rules only. *Recommend
   allowing them in guards* and adding the surface to that spec when it is built.
4. **Should a state generate a seal?** A state could declare `lock: {allowedFields}` and the engine
   would act as a seal rule. *Recommend not now* (R24): two mechanisms for one refusal confuses which
   `409` a caller gets, and a seal rule on the status field already reads as "while issued".
5. **Does the transition permission default to "none"?** R6: absent, any caller with `edit` fires.
   The alternative is a mandatory permission. *Recommend optional*: a simple tenant's "submit" needs
   no permission, a sensitive one names it.
6. **Reason as personal data.** R28 serves `reason` to every reader of the transition. If a tenant
   needs the statement private, it should be a field on the record under field security instead.
   *Recommend keeping R28*, with the sentence in the docs; confirm no sensitive-by-default is wanted.
7. **Create rows.** R12 writes a transition record for every create. For very large imports that
   doubles writes. *Recommend writing them* (a complete stage trail is the job) and relying on the
   bulk job's batching; revisit on measurement.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `lifecycles.spec.ts › the config type, its limits and the field it may bind` | `acceptance/api` (black-box) |
| R3, R4, R9 | `lifecycles.spec.ts › a bad graph is refused whole, an unreachable state is named` | black-box |
| R5 | `lifecycles.spec.ts › a guard is compiled on save; a protected field is refused; PRIORVALUE is accepted` | black-box |
| R6, R7 | `lifecycles.spec.ts › permission, reason, effective date, inputs and set are checked on save` | black-box |
| R2, R10 | `authz_it::lifecycles::a_lifecycle_keeps_what_records_use` (kn-core); `lifecycles.spec.ts › a state in use cannot be removed; binding to a field with stored values` (black-box, to run on the stack) | kn-core integration, black-box |
| R11, R12, R13 | `lifecycles.spec.ts › a direct write, a flow update, a bulk row and an approval field update are refused; create states` | black-box |
| R14, R15, R17 | `record-transitions.spec.ts › a firing writes the record, its version and one transition record together` | black-box |
| R15 (order) | `core_metadata::lifecycles::tests::check_order` (404, seal, lock, 412, state, permission, inputs, guard) | kn-core unit |
| R16 | `record-transitions.spec.ts › a named permission is held explicitly; a read-only status field still fires` | black-box |
| R18 | `record-transitions.spec.ts › a record in another state is 409 with the allowed list; two concurrent firings commit exactly one transition` | black-box |
| R19 | `authz_it::lifecycles::meta_transitions_is_per_caller_and_per_state` (kn-core); `record-transitions.spec.ts › available transitions reflect the guard and state, and lists opt in` (includes the list cap; caller-specific assertions are in the integration test) | kn-core integration, black-box |
| R20 | `record-transitions.spec.ts › one record.transitioned event with no reason; a flow starts on it` | black-box |
| R21 | `record-transition-tool.spec.ts › a flow fires as its actor; its errors are the route's` | `acceptance/automation` |
| R13, R22, R23 | `authz_it::lifecycles::an_approval_moves_a_record_by_a_transition`, `…::a_failed_outcome_keeps_the_request_pending` (kn-core); `record-transitions.spec.ts › an approval's outcome fires a transition, an approvalOnly one fires only there, a failed check keeps the request pending` | black-box |
| R24 | `record-transitions.spec.ts › a sealed record is refused unless the status field is allowed` | black-box |
| R28 | `authz_it::lifecycles::the_trail_is_read_as_the_record_is` | kn-core integration |
| R25, R26 | `record-transitions.spec.ts › the stage history is append-only and follows the record's read scope` | black-box |
| R27 | `records_it::retention::transition_records_are_kept_until_a_window_is_set` (and the type's rows in `each_predicate_uses_its_index`, `no_count_star`, `every_tenant_gets_each_retention_row`) | kn-core integration |
| R30 | `core_metadata::lifecycles::tests::guard_judged_on_stored_values`, `…::guard_error_fails_closed` | kn-core unit |
| R31 | `kn_core::wiring::tests::lifecycle_registry_mutates_only_in_config_changed` | kn-core |
| R32 | `lifecycles.spec.ts › relaxing a lifecycle is a destructive plan step` | black-box |
| C5 | `errors.yaml` check; `core_api::tests::route_table_snapshot` | kn-protocol, kn-core |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/lifecycles.v1.schema.json` (new), the `collections` config
type's children list, `approval-processes` (`outcomeTransitions`), `errors.yaml`
(`TRANSITION_NOT_ALLOWED`, `TRANSITION_GUARD_FAILED`, `TRANSITION_GUARD_ERROR`, field code
`transitionManaged`, `lifecycleField`, `lifecycleState`, `lifecycleTransition`),
`schemas/events/event-types.v1.yaml` (`record.transitioned`, `lifecycle.changed`, with
`examples/`), `openapi/core/record-transitions.yaml` (new, with its `x-kn-tree` tag), the
record resources' `meta.transitions`, `metadata/system/collections/record-transitions.json`,
`metadata/system/records/flow-tools.json` (`record.transition`), the retention job type, the
`lifecycles` setting definitions, and the generated types (`pnpm generate`). A migration for the
`record_transition` table (tenant-scoped, indexed by tenant, collection and record). kn-core's
`core-formula` vectors when p2/47's prior-value surface gains guards.

## 8. Docs to update

`kn-core/CLAUDE.md` package map and test list, `kn-core/docs/config-types.md`, `errors.md`,
`system-collections.md`, `kn-sdk-web` docs (transition actions), the inventory rows above, the
specs index in `specs/p10/README.md` and this status line. A **security PR**: it adds a pipeline
stage and reads the held-permission fact of `core-authz` (listed in `.github/security-paths.yaml`),
so it waits for Craig's review.
