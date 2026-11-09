# P2.26 — Validation rules

> **Status:** 🟡 Built in kn-core, kn-sdk-web and kn-shell (§9). All 14 API cases and the 3 UI cases passed on a local all-in-one stack. No gate run is implied.
> **Repos:** kn-core, kn-protocol, kn-sdk-web, kn-shell · **Extractor session:** Phase 2 extraction, 2026-11-06 · **Implementer session:** p2/26 session of 2026-11-07; not the extractor.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` — trust the code at that SHA over any doc.

## 1. Scope

Inventory row: `core.metadata.validation-rules`. Depends on p2/16 (engine, check API, WASM
reader), p2/08 (config types, graph), p2/19 (generated editors).

A tenant admin attaches rules to a collection. A rule is a boolean formula that describes the
error: when it is true for the record about to be stored, the write is refused with the rule's
message. Rules run in the write pipeline, on every write path, and optionally in the browser
through `@kn/formula` so a form reports the error before it submits. The server is always the
authority.

Reference prefixes: RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`;
UI = `kelta-ui/app/src`; WEB = `kelta-web/packages`;
DOC = `kelta-marketing/src/content/docs/data-model/validation-rules.md`.

### What exists in Kelta Next today

Checked against kn-core `c30839a`, kn-sdk-web `a69fa3e`, kn-protocol `16ebb01`:

- No `validation-rules` collection, table, hook or route. `natural_key.rs` already knows the
  `<collection>:<name>` form, and spec p1/03 reserves system collection 28 for it.
- `core-formula` compiles and evaluates; `CollectionFormulas` compiles a collection's formulas
  against its full field schema and evaluates computed sources lazily
  (`core-metadata/src/formulas/evaluate.rs`). `preview` already evaluates one anonymous expression
  over a record, with computed fields available.
- `POST /api/formula-checks` checks an expression against a collection with a `returnType`.
- `Pipeline::check` runs stages 7 and 8 and maps every error to `WriteError::Validation`, which
  answers `400`. Validator hooks are bound per collection name. Only access hooks have an
  every-collection list (`Hooks::every_access`).
- Stored formula definitions publish graph edges through `formulas::reference_edges`, with
  restrict delete. Rules use the same function.
- `@kn/blocks` `RecordForm` has client checks from the field definition and maps server errors to
  fields. `@kn/formula` is the packaged WASM reader.

### The rule

`validation-rules` is a tenant `config` collection on table `validation_rule`, master-detail to
`collections`, so it is versioned, emits `ConfigChanged`, appears in `/api/admin/config/**`, is
exported by p2/20 and gets a generated editor from p2/19. Natural key `<collection>:<name>`.

| Attribute | Type | Rule |
|---|---|---|
| `collectionId` | master-detail to `collections` | required, immutable; a user collection (Q2) |
| `name` | string, max 100 | required, unique in the collection |
| `description` | string, max 500 | optional |
| `active` | boolean, default true | inactive rules are skipped everywhere |
| `errorConditionFormula` | text | required; compiled with the collection's schema, return type BOOLEAN |
| `errorMessage` | string, max 1000 | required; served as written, no interpolation |
| `errorField` | string, max 100 | optional; an active, served field of the collection |
| `evaluateOn` | `CREATE`, `UPDATE`, `CREATE_AND_UPDATE`; default the last | which writes run the rule |
| `severity` | `ERROR`, `WARNING`; default `ERROR` | `ERROR` refuses; `WARNING` reports and stores |
| `enforceOnClient` | boolean, default false | the rule reaches forms (R13) |

`errorConditionFormula` keeps the words "error condition" on purpose: a rule states what is wrong,
and the opposite reading is the common authoring mistake (DOC). Attribute names are kept because
they are accurate, not for compatibility.

A save compiles the expression exactly as a formula field does (`FORMULA_INVALID` at
`/data/attributes/errorConditionFormula`, `meta.diagnostics` from p2/16), with the schema of the
prospective collection. The editor uses `POST /api/formula-checks` with `returnType: BOOLEAN`; no
new check route. A rule may read formula fields, rollup fields (stored, p2/27) and any other active
field. It reads the final merged record only: the language has no prior-value function.

### Where it runs

Stage **8a**, after the validator hooks and before quota (8b):

1. Stage 7 and 8 errors answer first (`400`). Rules never run on a record that failed them.
2. On create the record is the body after defaults. On update it is the stored record with the
   body merged over it, the same `after` validator hooks see.
3. The rules of the collection whose `evaluateOn` matches run in `name` order. Each is evaluated
   through the `CollectionFormulas` plan, so computed sources are available and bounded by the
   `formula.*` limits. One request uses one `{now, tz}`, as reads do (p2/16).
4. A rule whose result is `true` fails. `false` and null pass (a blank result is not an error
   condition).
5. `ERROR` failures are all collected, then answered together. If none, `WARNING` failures
   go to the answer (R8) and the write continues.

Stage 8a binds as an every-collection hook list, added beside `every_access`, so a new write path
cannot miss it. It runs for every actor but the import and migration purposes of `Actor::Platform` (migrate,
package install, the Phase 7 converter), as quota does; `PlatformWriter::APPROVALS` runs it (spec
p3/11 C9): imported history
must not be refused by a rule written later. The delete cascade's lookup clear also skips it:
clearing a reference is the platform keeping integrity, and the reference does that in a database
`ON DELETE SET NULL`, which runs no rule.

An error body:

```json
{"jsonapi": {"version": "1.1"}, "errors": [{
  "status": "422", "code": "VALIDATION_RULE_FAILED", "title": "Unprocessable Content",
  "detail": "The due date cannot be before the issue date",
  "source": {"pointer": "/data/attributes/dueDate"},
  "meta": {"rule": "Due date after issue date", "requestId": "…"}}]}
```

A rule without `errorField` uses `/data/attributes/_record`, today's record-level pointer
(`errors.yaml › VALIDATION_FAILED`). `WriteError` gains a rule-failure variant so the code and the
`422` are not forced through the field-error path. Nothing is stored and nothing is emitted.

### Consistency across pods

A rule belongs to the collection's definition. `Resolved` user collections carry their compiled
active rules, loaded by `UserCollections`, which changes only in a `ConfigChanged` handler
(`validation-rules` joins `collections` and `fields` there; critical rule 3). A rule write bumps the
collection's `current_version` through `definition::bump_version`, so spec p1/08 C21 applies: a
write on a pod that has not caught up finds a different version after its operation, is stale, and
retries once from the database. A rule that committed is therefore in force on every pod for any
write that starts after that commit. The reference waits for a NATS refresh and has no such
guarantee.

Compiled plans are held with the definition, so a write compiles nothing. A stored rule that no
longer compiles is a defect (`500`), not a skipped rule, because R5 keeps stored rules valid.

### Client evaluation

`GET /{slug}/api/collection-definitions/{name}` gains `validationRules`: the active rules with
`enforceOnClient`, each `{name, errorConditionFormula, errorMessage, errorField, evaluateOn,
severity}`. It also gains `formulaTimeZone`, the tenant's `formula.time-zone`. A rule that reads a
field the caller cannot read is left out, transitively through formula sources, by the existing
`is_readable` walk (p2/16: derived data must not reveal a source). The server still enforces it.
The full `validation-rules` collection stays admin-only (`CUSTOMIZE_APPLICATION`), so end users see
only client rules on collections they can already read.

`RecordForm` loads `@kn/formula` only when the definition lists rules. On submit it compiles each
rule with the field schema and evaluates it over the form values, with the browser's clock and the
tenant zone. An `ERROR` failure is shown at `errorField`, or at the form level, and the request is
not sent. A `WARNING` is shown and the request is sent. A compile or evaluation failure, or a
`@kn/formula` load failure, skips that rule: the server decides. An update evaluates over the
loaded record merged with the form values, matching stage 8a.

No new browser route: the definition document is already what a form reads.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A rule is a formula that is true when the record is invalid. A true `ERROR` rule refuses the write with the rule's message; nothing is stored. | RC/validation/ValidationRuleEvaluator.java:33; RC/validation/CustomValidationRuleEngine.java:129-163 |
| R2 | The refusal is `422 VALIDATION_RULE_FAILED`, one error per failed rule, with `source.pointer` at `errorField` when set. | RC/router/GlobalExceptionHandler.java:107-127 |
| R3 | Every failing `ERROR` rule is reported in one answer, not only the first. | CustomValidationRuleEngine.java:140-163 |
| R4 | Rules run after field-level validation and before storage. A field error answers first, and no rule runs. | RC/query/DefaultQueryEngine.java:296-309 |
| R5 | A rule's formula is checked on save. Syntax, unknown fields, non-boolean results and arity errors are refused. | ValidationRuleEvaluator.java:47; deliberately stronger, see C4 |
| R6 | An update evaluates the final merged record, so a rule sees attributes the body omits. | DefaultQueryEngine.java:425-429 |
| R7 | `evaluateOn` selects `CREATE`, `UPDATE` or both; `active: false` skips a rule. | ValidationRuleDefinition.java:52-55; CustomValidationRuleEngine.java:141 |
| R8 | A `WARNING` rule never blocks the write. | CustomValidationRuleEngine.java:147-156 |
| R9 | A rule may read a rollup field, and a value for it in the body cannot bypass the rule. | DefaultQueryEngine.java:993-1014; DOC "Rules over related records" |
| R10 | Rules are tenant-scoped: a write is checked only against its own tenant's rules, also for same-named collections. | `.claude/changelog.d/validation-rule-registry-tenant-scope.md` |
| R11 | Rules are unique by name in a collection and deleted with their collection. | RecordTypeValidationSystemCollections.java:43-72; `kelta-worker/src/main/java/io/kelta/worker/listener/CollectionDeletionGuardHook.java:92` |
| R12 | Every write path runs rules: API, flows, CLI, MCP. | DOC first paragraph |
| R13 | With `enforceOnClient`, a form reports the failure before it submits. The server evaluates regardless. | UI/components/record/form/useRecordFormModel.ts:263-271; WEB/components/src/LayoutRenderer/clientRules/RuleEngine.ts:125-128 |
| R14 | Rules are managed per collection in the admin UI, and by API with the formula editor's checks. | DOC; e2e `journeys/validation-rules-journey.spec.ts` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A `WARNING` failure is returned in top-level `meta.validationWarnings` (`[{rule, message, field?}]`) on the successful write, and shown by forms. Today it is only logged, though the docs say it reaches the UI. | yes | Makes the documented job real; JSON:API allows top-level `meta`. |
| C2 | A rule without `errorField` points at `/data/attributes/_record` with `meta.rule`. Today the pointer uses the rule's name as if it were an attribute. | yes | A pointer must not name an attribute that does not exist. |
| C3 | A rule's evaluation failure at run time refuses the write with `422 VALIDATION_RULE_ERROR` (Q1). Today it is logged and the write passes. | yes | A rule that cannot decide must not silently let the record through. |
| C4 | Save checks are typed against the collection, not syntax only: unknown fields, cycles through formulas and non-boolean results are refused. Deleting, or changing the type of, a field a rule reads is refused or fails atomically, through the p2/08 graph. Today such a rule breaks silently and stops enforcing anything. | yes | Spec p2/16's checks, reused. |
| C5 | A committed rule is in force on every pod through the definition version (C21). Today it waits for a NATS refresh. | no | Critical rule 3, plus an exact guarantee at no extra read. |
| C6 | Platform writes (migrate, package install, converter) and the delete cascade's lookup clear skip rules. | no | Imported history must load; integrity clears are not user edits. |
| C7 | Forms receive client rules in the collection definition, filtered by what the caller can read. Today forms read `/api/validation-rules` directly. | yes | End users need no read grant on an admin collection, and no rule reveals an unreadable field. |
| C8 | Runtime setting `metadata.validation-rules.max-per-collection`, default 100 (1–1000), tenant scope. Past it, `409 VALIDATION_RULE_LIMIT`. | yes | Every write runs every rule; the bound belongs in data (critical rule 1). |
| C9 | The evaluation language is p2/16's, not today's evaluator. Null comparisons follow its vectors. | yes | One engine; the p2/16 baseline already decides this. The converter flags rules that fail to compile. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Rules on system collections | Q2. | RC/validation/ValidationRuleRegistry.java keeps a per-tenant map for them; usage not measured |
| `RulesUnavailableException` and the registry's load-failure states | The definition carries rules; a missing definition is already `404` or `503`. | ValidationRuleRegistry.java |
| The field-reference cache and on-demand rollup computation for rules | Compiled plans are held with the definition, and rollups are stored (p2/27). | CustomValidationRuleEngine.java:42-103; DefaultQueryEngine.java:993-1014 |
| `400 VALIDATION_FAILED` for rule failures, as the docs state | The code answers `422`; the docs are wrong. | DOC "Rules over related records" against GlobalExceptionHandler.java:118 |

## 5. Resolved decisions

Craig accepted every recommendation on 2026-11-06. Design calls are made above.

**Q1. A rule that fails at run time (division by zero, `LIMIT`): refuse the write, or let it
through?** *Decision (Craig, 2026-11-06):* refuse, `422 VALIDATION_RULE_ERROR` with the rule's name
and the formula diagnostic, no record values. Today the write passes, on purpose ("Don't block
saves for broken formulas"). Static errors can no longer reach run time (C4), so what remains is
data the rule's author did not foresee, such as `amount / quantity` with quantity 0. An invariant
that silently stops holding is worse than a visible error an admin can fix, and the user can often
fix it by correcting the value.

**Q2. Keep rules on system collections such as `users`?** *Decision (Craig, 2026-11-06):* user
collections only in Phase 2. A rule on `users` can stop invitations and provisioning, system
collections have no definition version, and their writes have their own guards. Add the job when a
tenant needs it. The Phase 7 converter reports any such rule, so nothing is dropped silently. The
reference allows these rules, and today's data was not measured here (needs a production aggregate;
the extractor has no credentials). To measure:

```sql
SELECT c.system_collection, count(*), count(DISTINCT vr.tenant_id)
FROM validation_rule vr JOIN collection c ON c.id = vr.collection_id GROUP BY 1;
```

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `acceptance/api/tests/validation-rules.spec.ts › a true rule refuses the write with its message` | Kelta Next suite |
| R3, C2 | `› every failing rule is reported, and a record-level rule points at _record` | Kelta Next suite |
| R4 | `› a field error answers before any rule` | Kelta Next suite |
| R5, C4 | `› a rule that does not check is refused on save` | Kelta Next suite |
| C4 | `› a field a rule reads cannot be deleted` | Kelta Next suite |
| R6 | `› an update evaluates the merged record` | Kelta Next suite |
| R7 | `› evaluateOn and active select the rules that run` | Kelta Next suite |
| R8, C1 | `› a warning stores the record and reports the rule` | Kelta Next suite |
| R9 | `acceptance/api/tests/rollups.spec.ts › a rule reads the current rollup, and the body cannot bypass it` (p2/27); `› a rule reads a formula field` | Kelta Next suite |
| R10 | `› rules of another tenant never apply` | Kelta Next suite |
| R11 | `› a rule name is unique in its collection, and rules go with the collection` | Kelta Next suite |
| R12, C6 | `core-metadata::rules::every_pipeline_path_runs_rules`, `::platform_actor_skips_rules`, `kn-core::records_it::rules::lookup_clear_skips_rules` | `kn-core` unit tests |
| R13, C7 | `› the definition lists client rules and hides rules over unreadable fields` | Kelta Next suite |
| R13 | `acceptance/ui/tests/end-user/validation-rules.spec.ts › a form reports a client rule before it submits`, `› a rule that is not client-enforced is reported from the server` | Kelta Next suite |
| R14 | `acceptance/ui/tests/admin/validation-rules.spec.ts › an admin adds a rule and a record write obeys it` | Kelta Next suite |
| C3, Q1 | `› a rule that fails at run time refuses the write` | Kelta Next suite |
| C5 | `kn-core::records_it::rules::a_rule_write_makes_a_stale_pod_retry`, `::a_deleted_rule_refuses_nothing_on_a_stale_pod` | `kn-core` unit tests |
| C8 | `› a collection cannot pass its rule limit` | Kelta Next suite |
| C9 | `core-metadata::rules::null_result_passes`, plus p2/16's frozen vectors | `kn-core` unit tests |
| Stage order | `core-metadata::pipeline::rules_run_between_validators_and_quota` | `kn-core` unit test |
| Browser skip | `blocks::RecordForm › a rule that does not compile leaves the decision to the server` | `kn-sdk-web` unit test |

## 7. Contracts touched

kn-protocol:

- `schemas/config/types/validation-rules.v1.schema.json` (new) and the `collection-definitions`
  schema (`validationRules`, `formulaTimeZone`);
- `errors.yaml`: `VALIDATION_RULE_FAILED`, `VALIDATION_RULE_ERROR` (422),
  `VALIDATION_RULE_LIMIT` (409); meta keys `rule`, `validationWarnings`;
- OpenAPI: the `validation-rules` resource, `meta.validationWarnings` on record write answers.

kn-core: migration for `validation_rule`; `metadata/system/collections/validation-rules.json`;
setting `metadata.validation-rules.max-per-collection`.

kn-sdk-web: `RecordForm` client rules; the generated SDK types.

The generated editor covers the admin screen (p2/19), with the `FormulaEditor` block on
`errorConditionFormula` and `returnType` fixed to BOOLEAN. If p2/19's schema vocabulary cannot name
that control, the implementer extends its renderer hint rather than hand-writing a page.

## 8. Docs to update

kn-core `CLAUDE.md` package map, `docs/errors.md`, `docs/system-collections.md`,
`docs/config-types.md`; kn-sdk-web `README` for `RecordForm`; `acceptance/api/README.md` and
`acceptance/ui/README.md`; `inventory/features.yaml` row `core.metadata.validation-rules`; this
status line and the `specs/p2/README.md` row. Spec p1/08 `§4` already defers
`VALIDATION_RULE_FAILED` to this slice.

## 9. As built (2026-11-07)

Calls the spec left open, or changed by the build:

- A duplicate rule name answers `409`, the platform's unique-constraint code, not `400`.
- Compiled rules are memoized by collection id and definition version, compiled under hard limits, evaluated under live limits. `now` is read at stage 8a; a retry takes a new instant.
- A `WARNING` that fails at run time does not block: it reports "The rule could not run: …".
- A rule reading a hidden field closes that caller's write by `evaluateOn` (`403`). The client definition drops rules that read or point at hidden fields. A warning's `field` is stripped when hidden, and a restricted rule error becomes a uniform `403`.
- `validation-rules` is an authz compiler input. Rule writes take the DDL lock; the limit counts inactive rules; the setting has tenant scope only.
- A field change that breaks a rule answers `FORMULA_INVALID` at `fieldType` or `active`, with fixed diagnostics and no read of the rule's text.
- A system-collection target answers `VALIDATION_FAILED` at `collectionId`. A rule's `name` is mutable.
- `formulaTimeZone` is served only on `GET /api/collection-definitions/{name}`.
- A stale pod's `400` or `422` re-checks and retries.
- The browser shows WARNINGs as toasts, deduped by rule name. A `422` with a pointer classifies as field errors.
- The widget is `formula.boolean`: `FormulaEditor` with the return type locked, in kn-shell's Validation rules tab through `JsonSchemaForm`. The UI case labels its condition input `Expression`, the editor's label.
- Accepted risk: a client rule reading a formula or rollup evaluates a loaded value, which may be stale; the server still decides.
