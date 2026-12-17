# P10.05 — Lookups over dated reference data, and decision tables

> **Status:** 🟢 Built (2026-12-16): LOOKUP/LOOKUPREQUIRED (catalog, SQL host, dedupe, per-request cap, statement timeout, `LOOKUP_AMBIGUOUS`, `IN_USE` graph edges for delete), DECIDE on every server surface (formula fields, validation rules, approval conditions, derive; read side too), the decision-tables config type with tests on save and on a config plan, the evaluation route and the flow tools `decision.evaluate` and `lookup.evaluate`, and `kn config test decision-tables`. Closed in the second pass: R11's `LOOKUP_NOT_READABLE` (core-authz `lookup_reads`: a validator of `fields` and `validation-rules` that refuses, `400 FORMULA_INVALID` with a `LOOKUP_NOT_READABLE` diagnostic, a lookup whose table or result field the writing user cannot read; packages and platform writers are trusted; it runs on every write path, plan and bundle applies included, against the apply's admitted caller); R12's rename and range-key-change guards (core-metadata `lookup_refs`: a rename of a field a lookup names as result or key, or a `rangeKeys` change that leaves a dated lookup without a matching key set, is `409 IN_USE`; collection and field names are immutable since p1/07, so the rename guard is a second line) and the plan-time edges (`core_metadata::formulas::reference_edges` draws the table, result, key fields and decision table of each host call, `core_config::plan::tests::lookup_refs_are_graph_edges`). **Remains:** the black-box cases of §6 for R11 (`rls_is_not_elevated` and the plan and bundle apply variants) are not written beyond `authz_it::menus::a_lookup_over_an_unreadable_table_is_not_saved`; `acceptance/api` has no run on a stack in this pass. The DECIDE question (Q7) stands as recommended: server-only, a client refuses `DECIDE_UNAVAILABLE`. A MONEY or codec result field is refused `LOOKUP_FIELD_TYPE` (a follow-up). wasm and TS refuse DECIDE and LOOKUP with `DECIDE_UNAVAILABLE` and `LOOKUP_UNAVAILABLE` (R26, Q7 below). Draft of 2026-12-15. Security slice: a formula function reads another collection while
> a caller reads or writes (tenant isolation, read grants, `core-metadata/src/pipeline.rs`,
> `core-metadata/src/derive.rs`, `core-query` are on `.github/security-paths.yaml`), and a new route is
> added to `kn-core/src/routes.rs`. Craig reviews the spec; the reviewer bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-formula`, `core-formula-wasm`, `core-metadata`, `core-model`,
> `core-storage`, `core-approvals`, `core-flows`, `core-flow-runs`, `core-config`), kn-sdk-web
> (`@kn/formula`, setup page), kn-dev (acceptance, inventory) · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature. Today's Kelta formulas are record-local with no cross-record
> read, and it has no decision table. This spec reads Kelta Next's own formula engine, approvals,
> flows and range-key spec at `origin/main` `2112f4cbd`. Gap G07 of the customer plan names the need.

"Spec pN/NN" names another slice and its terms are used as defined there: p2/16 (formulas), p2/26
(validation rules), p2/47 (seal rules, `PRIORVALUE`), p2/48 (range keys: the only index this spec
needs), p3/02 (flow definitions and `flow-tools`), p3/11 (approvals), p9/03 (tree scope), p10/03
(MONEY, whose conversion is the first user of the lookup).

## 1. Scope

Inventory rows: new `core.formula.lookup`, `core.config.decision-tables`.

**The jobs.** Many figures are not computed from the record in front of you; they are *looked up* in
reference data that changes over time and that someone other than a developer maintains: a tax rate by
region and date, a price from a price list valid in a period, an exchange rate for a day, a
statutory threshold, a mapping from a code to an account. Other figures are *decided* by a small table
of rules a business owner can read: "if the region is X and the amount is over Y then the approver
level is 2, the rate is 7%". Today a formula sees only its own record (`core-metadata/src/formulas.rs`
builds its schema from one collection; p2/16: "no dotted navigation, network/database access"), so
every lookup is module code or a hand-copied constant in a formula, and a rule table is a nest of `IF`s
nobody can test.

**What exists.** A formula is a pure function of one record, the clock and the time zone
(`core-formula/src/env.rs`); 21 builtins (`builtins.rs`); no host call. A `derive` field reads a named
one-hop field of the record a reference points to (p8/16, `core-metadata/src/derive.rs`), which is
navigation through an id the record already holds, not a search by key and date. Approval conditions,
validation rules and field applicability are formulas (p3/11 C1, p2/26). A flow `choice` state
compares values of its run state (`core-flows/src/definition.rs` `OPERATORS`). Range keys (p2/48,
draft) will give a collection one record per key per date by an exclusion constraint.

**What this slice makes work.**

1. **`LOOKUP`**, a formula function that returns a field of the one record of a dated reference
   collection that is valid on a date, found by key (R1–R16).
2. **`decision-tables`**, a config type: rows of conditions to outputs with a hit policy, evaluated by
   formulas (`DECIDE`), by flows (a tool), and so by rules and approval conditions; tested from the
   config tree (R17–R38).

The two parts are separable. They share the bounds, the determinism rule and the authorization rule.

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/lookups.spec.ts` and
`acceptance/automation/tests/decision-tables.spec.ts` (new).

## 2. Behavior

### Lookups

| # | Rule |
|---|---|
| R1 | **Signature.** `LOOKUP(table, field, asOf, keyName1, keyValue1, ...)` and `LOOKUPREQUIRED(...)` (same arguments). `table`, `field` and every `keyName` are **string literals** (no expression: they are config references, R12). `asOf` is an expression of type DATE or DATETIME, or the literal `NULL` (R4). Each `keyValue` is an expression. At least one key pair, at most `formulas.lookup.max-key-fields` (setting, seeded 4). `LOOKUP` returns the value of `field` of the matching record, or null when none matches. `LOOKUPREQUIRED` returns the same, and on no match is the evaluation error `LOOKUP_NOT_FOUND` (null plus `meta.formulaErrors[field]`, p2/16; its message names the table and field and **no key value**). |
| R2 | **The table.** `table` is a collection of the tenant (user or system) with `treeScope: tenant` or `root-write` (every binding reads it, p9/03 R13, R25): the same rows for every caller, so a result does not depend on who evaluates. A `node` collection is refused (`FORMULA_INVALID`, diagnostic `LOOKUP_TABLE_SCOPE`; §5 Q2 asks about node-scoped tables). The table must have a range key (p2/48) whose `key` field set equals the set of the named `keyName`s (`LOOKUP_KEY_MISMATCH`: the diagnostic lists the collection's range keys), or, when `asOf` is the literal `NULL`, a unique constraint (p2/05) on exactly that set (`LOOKUP_NO_UNIQUE_KEY`). The key names may be written in any order. |
| R3 | **The field.** `field` names a stored, active, single-valued field of the table that is not protected or encrypted, server-only, computed, a rollup, `JSON` or `many` (`LOOKUP_FIELD_TYPE`). The function's static type is the field's logical type (text, number, boolean, date, datetime, or `MONEY`, p10/03), and the result is nullable. A `PICKLIST` reads as its text, a `LOOKUP` as its id text. |
| R4 | **`asOf`** is judged exactly as p2/48 R5: for a `DATE` range, closed `[from, to]`; for a `DATETIME` range, half-open `[from, to)`. The type of `asOf` must be the range's type (`LOOKUP_ASOF_TYPE`). A null `asOf` at run time is "no date known": `LOOKUP` returns null, `LOOKUPREQUIRED` is `LOOKUP_NOT_FOUND`. The literal `NULL` selects the undated form (R2). `TODAY()` and `NOW()` are allowed as `asOf` on surfaces that allow the clock (R8). |
| R5 | **Key values.** A key value is compared by equality with the key field's stored value; its type must match the key field's logical type (`LOOKUP_KEY_TYPE`). A null key value matches nothing, as a null never conflicts in a range key (p2/48 R4): `LOOKUP` is null, `LOOKUPREQUIRED` is `LOOKUP_NOT_FOUND`. A text key is compared exactly (case and whitespace as stored), the same as the key's own constraint does. |
| R6 | **At most one record matches, and the answer does not depend on order.** The range key's exclusion constraint (p2/48 R7) makes two records of one key valid on one date impossible; a unique constraint does the same for the undated form. The lookup reads with no `ORDER BY` and a `LIMIT 2`; two rows is a defect (`LOOKUP_AMBIGUOUS`, 500, logged with the table), not a guess. This is what makes the function **deterministic**: for the same table rows and the same arguments the result is the same on every pod, for every caller, at any time. |
| R7 | **Cost: one indexed point read.** The statement is `SELECT <field> FROM <table> WHERE <tenant predicate> AND <key columns> = $… AND <range expression> @> $asOf LIMIT 2`, with the range expression the one the constraint was built with (p2/48 R7), so the constraint's gist index serves it. A lookup never scans. |
| R8 | **Where it is valid.** Server surfaces only: a validation rule's formula (p2/26), a formula field, a `derive` expression, an approval process `condition` or step `condition` (p3/11), a decision table's row `when` is **not** one (R19). Refused on every client-evaluated surface, with `FORMULA_INVALID`, diagnostic `LOOKUP_UNAVAILABLE`: `applicableWhen`, view and block conditions, the client rules evaluator (`clientRules`, which already skips rules it cannot evaluate, p2/47 R20), `POST /api/formula-checks` **without** a server context (with one, the check evaluates it for the caller), and **seal rule conditions** (p2/47: a seal is a fact about the stored record's own fields, §4 of that spec). The engine sees a host capability `lookup`; `core-formula-wasm` and `@kn/formula` declare none, so a client cannot compile it. Shared parity vectors (p2/47 R21) test the diagnostic in all three runtimes; the evaluation is tested in Rust against a stub host. |
| R9 | **Bounds.** At most `formulas.lookup.max-per-expression` call sites in one expression (seeded 10; `LOOKUP_LIMIT` at save); at most `formulas.lookup.max-per-request` distinct (table, field, keys, asOf) tuples evaluated in one request or one flow step (seeded 500; past it, each further lookup is the evaluation error `LOOKUP_LIMIT`: null plus `meta.formulaErrors`, so a list of 1000 rows is partly answered and says so, never refused whole and never unbounded). Identical tuples cost one read per request. Arguments of a lookup may not contain another `LOOKUP`, `LOOKUPREQUIRED`, `DECIDE`, `CONVERT` or `FXRATE` (`LOOKUP_NESTED`), so every key is known before any read and the reads can be batched. Settings are platform and tenant scope with the rule 1 seeded defaults above. |
| R10 | **Timeout (CLAUDE.md rule 8).** A lookup read runs inside the request's transaction under a statement timeout `formulas.lookup.timeout-ms` (seeded 2000); a timeout is the evaluation error `LOOKUP_TIMEOUT` for that lookup (null plus `formulaErrors`), never a hung request. The caller's own `api.request-timeout-seconds` still bounds the whole. |
| R11 | **Authorization.** A lookup reads the table inside the evaluating transaction, **under the evaluating binding's tenant and reach policies** (row-level security is never elevated): for a `tenant` or `root-write` table every binding reads every row. (a) *Where the formula runs for a reader* (a formula field or `derive` shown to a caller), the caller must be able to read the table and the result field under its profile and field security: when it cannot, the formula attribute is suppressed exactly as a formula over an unreadable source is (p2/16, "derived data must never reveal a source the caller cannot read"), and the table's rows are never revealed by the error text. (b) *Where the formula runs as the platform's engine* (a validation rule or approval condition judging a write, a flow step), the engine reads regardless of the caller's table grants: the formula's author chose to expose the result to the decision, and the result only decides pass or fail and static text. (c) **At save**, the *writer* of the formula must be able to read the table and the result field as themselves (`400 FORMULA_INVALID`, `LOOKUP_NOT_READABLE`; checked on every write path including a plan apply and a bundle apply, as p3/11 C12 checks a process's writer), so no one can read a table they may not see by writing a formula over it. |
| R12 | **Config references.** The table, the result field and the key fields are `x-kn-ref`s of the formula's owner (a `fields` formula, a `validation-rules` row, an `approval-processes` condition): `onDelete: restrict` (`409 IN_USE`, p2/08 G2), published as p2/08 graph edges from the compile output `lookupRefs`. A rename of a collection or field follows the rename rule for by-key references (`IN_USE`). A table whose range key is removed or changed so the key set no longer matches is `409 IN_USE` for the dependants. |
| R13 | **Freshness.** A formula field reads the table when read; a `derive` stores the value when written; a validation rule judges at write time. A change to a table's rows therefore changes live formula fields at once, and **never** touches a stored value, a derived value or an approved decision: to *freeze* a rate on a record, store it with `derive` or a flow (p10/03 R23). No registry or cache of table rows exists (CLAUDE.md rule 3 does not apply: nothing is cached across requests). |
| R14 | **Snapshots.** A lookup reads the request's snapshot (a read transaction is `REPEATABLE READ`, a write's reads are statement-level `READ COMMITTED`, `p2/27`). A calculation that must replay an earlier day exactly pins the table as it was (p10/07 owns pinning); this slice returns, from the flow tool and from evaluation (R37), the matched record's id and version so a caller can keep a trace. |
| R15 | **Not a join.** `LOOKUP` returns one field. It is not navigation, a relationship include or an aggregate; there is no `LOOKUPALL`. A need to read several fields of one row is several calls, deduplicated by the row cache of R9 (the same table, keys and date read once). The cost and the plan stay obvious from the expression. |
| R16 | **MONEY and conversion.** `CONVERT` and `FXRATE` of p10/03 are lookups of `fx-rates` with this section's limits, determinism and authorization (b). Nothing here is specific to money. |

### Decision tables

| # | Rule |
|---|---|
| R17 | `decision-tables` is a config type: natural key `name` (`^[a-z][a-z0-9-]{0,99}$`), `moduleWrite: user`, in the config tree and bundles, versioned with history, diff and revert like `flows`. Read with `VIEW_SETUP`, written with `CUSTOMIZE_APPLICATION`. A package ships none (it has no author to bound it by, as p3/11 C1). Attributes: `displayName`, `description`, `active` (default `true`), `inputs`, `outputs`, `hitPolicy`, `noMatch`, `rows`, `tests`. |
| R18 | **Inputs and outputs.** `inputs` is 1 to `decisions.max-inputs` items (seeded 20) `{name, type, required?}` and `outputs` 1 to `decisions.max-outputs` (seeded 20) `{name, type}`; `name` matches `^[a-zA-Z][a-zA-Z0-9]{0,49}$` (a formula identifier), unique across inputs and outputs together (`400 duplicate`); `type` is one of `TEXT`, `NUMBER`, `BOOLEAN`, `DATE`, `DATETIME`, `MONEY` (the formula logical types, p2/16, p10/03). An input marked `required` that is null at evaluation is `Decision.InputInvalid` (R30); otherwise a null input is passed to the conditions as null. |
| R19 | **Rows.** `rows` is 1 to `decisions.max-rows` items (seeded 500; `400 maxItems`) in order. A row is `{name?, description?, when, then}`. `when` is a BOOLEAN formula whose identifiers are the **inputs** (compiled with the inputs as the schema, `core_formula::compile` with a `FieldSchema` built from them; an unknown identifier is `400 FORMULA_INVALID` at `/data/attributes/rows/<i>/when`, `meta.diagnostics`). `when` may use the whole language **except** `TODAY`, `NOW`, `LOOKUP`, `LOOKUPREQUIRED`, `DECIDE`, `CONVERT`, `FXRATE` and `PRIORVALUE`: a table decides from its inputs alone (`DECISION_PURE`). A date a condition needs is an input. `then` is an object with a literal for every output, of the output's type: `NUMBER` as a JSON number or, when a double cannot hold it, the exact decimal text; `MONEY` as `{amount, currency}` checked by p10/03 R6; `DATE`, `DATETIME` in ISO form; `TEXT` as written. A missing or extra output is `400 type` at its pointer. A row with `when` literally `true` is a default row. |
| R20 | **Hit policy.** `hitPolicy` is `first` (the first row, in order, whose `when` is true), `unique` (exactly one row may be true; two or more true at evaluation is `Decision.Ambiguous`, naming the row indexes and no input values), or `collect` (every true row, in row order). `first` stops at the first match; `unique` and `collect` evaluate every row. Anything else is `400 enum`. |
| R21 | **No match.** `noMatch` is `empty` (default: the result says `matched: false` and its outputs are null) or `error` (the evaluation is `Decision.NoMatch`). With `first`/`unique` and `noMatch: empty`, a table with a default row never has an empty result. |
| R22 | **Result.** For `first` and `unique`: `{matched, row, outputs}` (`row` the zero-based index and the row's `name`, `outputs` an object of the output values, or all null when unmatched). For `collect`: `{matched, results: [{row, outputs}, ...]}`. Both carry `meta`: `table`, `version` (the table definition's version, from its history), so a caller can keep it. Money outputs are in the wire form (p10/03 R4). |
| R23 | **Static checks at save** (all `400` at the pointer, with `meta.diagnostics` for formulas): every `when` compiles to BOOLEAN; every `then` value fits its output type; row names unique; for `unique`, a pairwise check that is **sound but incomplete**: two rows whose `when` are literally identical expressions are `400 decisionOverlap` (the engine does not prove disjointness in general; ambiguity is caught at evaluation and by the table's own tests). A table over the limits is refused whole; a save is atomic with its tests (R33). |
| R24 | **Evaluation cost is bounded.** Each row's `when` runs under the formula limits (`Limits`, p2/16: nesting, expression bytes) and the table shares one step budget `decisions.max-eval-steps` (seeded 100 000, the formula engine's `max_evaluation_steps` for the whole table): exhausting it is `Decision.Limit`. A table with the maxima (500 rows, 20 inputs) evaluates in a bounded number of steps and never reads the database, so the cost of a decision is CPU only. A flow step's `timeoutSeconds` and a request's timeout still apply. |
| R25 | **Determinism.** A table is a pure function of its input values and its definition version: no clock, no read, no randomness (R19). The same inputs on any pod give the same result, and the result's `meta.version` says which definition produced it. |
| R26 | **The formula function.** `DECIDE(table, output, inputName1, inputValue1, ...)` returns the named output of a `first` or `unique` table's single matching row. `table` and `output` are string literals, the input names must be exactly the table's inputs (all of them, any order, each once: `DECIDE_INPUTS`), each value's type must match the input's type (`DECIDE_INPUT_TYPE`). The static type is the output's type. A `collect` table is refused (`DECIDE_COLLECT`). No match is null with `noMatch: empty`; with `error` the evaluation error `DECISION_NO_MATCH`; an ambiguity is `DECISION_AMBIGUOUS`; the limit `DECISION_LIMIT` (all null plus `meta.formulaErrors`). `DECIDE` is valid on every server surface a table could be called from (R8's list) **and** on client surfaces: the table's compiled form is part of the served config, so a client can evaluate it (the shell holds the same published tables, refreshed on `ConfigChanged`); a surface that cannot (the host passes none) refuses it (`DECIDE_UNAVAILABLE`). **As built:** the wasm and TypeScript clients pass no host, so `DECIDE` on a client surface is `DECIDE_UNAVAILABLE`; `DECIDE` is a server-surface function (Q7 as recommended, restated below). `DECIDE` inside the arguments of a `LOOKUP` is `LOOKUP_NESTED` (R9). |
| R27 | **Where tables are used.** A *flow* calls the tool `decision.evaluate` (R28). A *validation rule*, a *formula or derive field*, an *approval condition* and a *step condition* call `DECIDE`, so "which level of approval does this need" is a table whose result is compared in the condition: `DECIDE("approval-level", "level", "amount", amount, "region", region) >= 2`. An approval process's *approver* entries are unchanged (p3/11 C2): a table that decides who approves is a flow that evaluates it and then submits (`approval.submit`). There is no new surface in approvals. |
| R28 | **The flow tool** `decision.evaluate` (`flow-tools` record, kind `core`, owner `core`, `idempotent: true`, no side effects, `timeoutSeconds` 10): input `{table, inputs}` where `table` is a literal reference (`x-kn-ref` to `decision-tables` by key, `onDelete: restrict`) or a dynamic `table.$`, and `inputs` an object keyed by input name (each value may be a `.$` path); output the R22 result. Errors: `Decision.NotFound`, `Decision.InputInvalid`, `Decision.NoMatch`, `Decision.Ambiguous`, `Decision.Limit`. The save of a flow checks a literal `table` and the input names and types statically (`422 FLOW_PARAMETERS_INVALID`, p3/02). A flow `choice` state then branches on the result with its ordinary operators. |
| R29 | **Authorization.** `decision.evaluate` and `DECIDE` need no data permission: a table reads no record. Whoever may *run* the flow or *read the formula's result* sees the table's outputs for their inputs, which is the table author's intent. `GET /api/decision-tables` (the definitions) is `VIEW_SETUP`, so a table's rules are not exposed to ordinary users except through their outputs. |
| R30 | **Inputs checked.** An input value of the wrong type (a string where `NUMBER` is declared) is `Decision.InputInvalid` (`422 DECISION_INPUT_INVALID` over HTTP, naming the input and no value). A `NUMBER` input accepts a number or exact decimal text; a `MONEY` input the wire object; a `DATE`/`DATETIME` ISO text. Unknown inputs are refused (`additionalProperties: false`). |
| R31 | **A dry run over HTTP.** `POST /api/decision-table-evaluations`, resource `decision-table-evaluations`, attributes `table` (name) and `inputs`, answers `201` with the R22 result in `attributes.result` and **stores nothing** (the pattern of `POST /api/formula-checks`, `x-kn-no-location`, `Cache-Control: no-store`). It needs `VIEW_SETUP`. A table of a different tenant or an unknown name is `404`. Evaluation errors answer `201` with `attributes.error` (`{code, rows?}`) so a tester sees why, like `formula-checks` does for a runtime sample error. |
| R32 | **Limits are settings with seeded defaults** (platform and tenant scope): `decisions.max-inputs` 20, `decisions.max-outputs` 20, `decisions.max-rows` 500, `decisions.max-tests` 100, `decisions.max-eval-steps` 100 000; plus R9's and R10's. A tenant tier may lower them (p2/06). |

### Testing from the config tree

| # | Rule |
|---|---|
| R33 | **Tests are part of the table.** `tests` is 0 to `decisions.max-tests` items `{name, inputs, expect}`, `name` unique. `expect` is `{matched, outputs}` for `first`/`unique` (or `{error: "NoMatch" | "Ambiguous"}`), `{matched, results}` for `collect` (outputs per row, in order). **A save runs every test** against the table as being saved, with the evaluator of R20–R25 (no database), and refuses on failure: `422 DECISION_TEST_FAILED` at `/data/attributes/tests/<i>`, `meta.test` (the name), `meta.expected` and `meta.actual` (outputs only, no inputs echoed beyond the test's own). The save of the table and its tests is one write: a table cannot be stored with a failing test. |
| R34 | **A config plan and a git apply run the tests too.** The tests are part of the item in the config tree (p2/20), so a pull request that changes a row without changing a test that depends on it fails its plan check (`core-config` plan, `422 DECISION_TEST_FAILED` listed as the step's check, p2/31) before merge. A table with no tests is allowed and listed in the plan as `untested` (informational). A **coverage report** is not part of this slice (§5 Q6). |
| R35 | `kn config` gains `kn config test decision-tables [name]`: runs the tests of the working tree's tables locally, with the same Rust evaluator linked into `kn` (no server needed), printing `name: expected / actual` for a failure and exiting non-zero. CI runs it on the config repository. |
| R36 | **A table's tests are its documentation:** the setup page for a table (generated, p2/19, a `decision-table.v1` JSON Schema editor plus a grid for rows) shows the tests beside the rows and a "run" button calling R31. No new block is added: the grid is the config-type editor with a `x-kn-widget: decision-rows` that renders `rows` as a table (to confirm in the implementation whether an existing array widget suffices). |
| R37 | **Evidence.** A result carries `meta.table` and `meta.version`; a lookup in the flow tool `lookup.evaluate` (below) carries `meta.record` (the matched row's id) and `meta.version` (the row's version). A flow can write them to a record or a run result so a decision is traceable to the exact definition and row (p10/06 and p10/07 own replay and pinning; this slice only exposes the facts). |
| R38 | **Lookup tool.** The flow tool `lookup.evaluate` takes `{table, field, asOf?, keys}` and returns `{found, value, record, version}` using R1–R11 exactly (same limits, same authorization (b)), so a flow reads reference data with the same determinism as a formula and keeps the evidence of R37. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The formula engine gains a **host capability** `lookup` (and `decide`): a function that needs data outside the record. Today the engine is pure by contract (`env.rs`: "inputs, never ambient"). The purity is kept for every client surface and for the engine itself: a host that supplies no lookup cannot compile `LOOKUP`. | no | R8. The server implements the capability. |
| C2 | New formula functions `LOOKUP`, `LOOKUPREQUIRED`, `DECIDE`; new diagnostics `LOOKUP_*`, `DECIDE_*`, `DECISION_PURE`; new runtime errors `LOOKUP_NOT_FOUND`, `LOOKUP_LIMIT`, `LOOKUP_TIMEOUT`, `DECISION_NO_MATCH`, `DECISION_AMBIGUOUS`, `DECISION_LIMIT`. | yes | One code per refusal a client can act on. |
| C3 | A config type `decision-tables`, a flow tool `decision.evaluate`, a flow tool `lookup.evaluate`, a route `POST /api/decision-table-evaluations`. | yes | The jobs. |
| C4 | New error codes `DECISION_TEST_FAILED` (422), `DECISION_INPUT_INVALID` (422), `decisionOverlap` (400). New settings (R9, R10, R32): `formulas.lookup.max-key-fields`, `formulas.lookup.max-per-expression`, `formulas.lookup.max-per-request`, `formulas.lookup.timeout-ms`, `decisions.max-inputs`, `decisions.max-outputs`, `decisions.max-rows`, `decisions.max-tests`, `decisions.max-eval-steps`. | yes | Rule 1: every bound is a setting with a seeded default. |
| C5 | A formula reference to another collection is a **graph edge** with restrict delete (R12): today a formula's only edges are to its own collection's fields. | yes (`IN_USE` on a delete) | A table cannot be deleted from under a formula. |
| C6 | `kn config test decision-tables`. | no | R35. |

## 4. Not ported

Nothing. Out of scope: a lookup across a `node`-scoped table with nearest-ancestor precedence (§5 Q2);
a lookup by *threshold* ("the band whose lower bound is the greatest not above the amount": use a decision
table with numeric conditions, or one band per row and compare); a lookup that returns several rows;
range keys on numbers; table versioning beyond the config history; a visual table designer beyond the
generated editor; a rules engine with chaining (a table is one decision, a flow chains them).

## 5. Open questions

For Craig. Each has my recommendation.

1. **One function with a `NULL` as-of for undated tables, or two functions?** R1, R4 use the literal
   `NULL`. *Recommend one function*: the undated form is the same lookup with no date, and the diagnostic
   says which key constraint is missing.
2. **Node-scoped reference tables.** R2 allows only `tenant` and `root-write` collections, so the table
   is the same for every caller. A tenant that keeps a price list per legal entity (a node) could want
   "the nearest ancestor's row wins". *Recommend deferring*: that needs a precedence rule and makes the
   result depend on the binding; a tenant keeps a `tenant` table with the node as a key field for now,
   and passes the node id as a key value.
3. **Does a lookup read as the caller or as the engine?** R11 splits it: as the caller's grants for
   a value shown to a reader (consistent with p2/16 and p2/27), as the engine for a decision at write
   time. *Recommend as written*; the alternative (always the caller) makes a validation rule pass or
   fail by who saves.
4. **Hit policies.** R20 has `first`, `unique`, `collect`. DMN also has `priority`, `any`, `rule order`,
   `output order` and aggregations (`sum`, `min`). *Recommend only the three now*; a priority is a row
   order, a sum is a formula over `collect` in a flow.
5. **Pairwise overlap proof for `unique` (R23).** The save refuses only identical conditions; a real
   disjointness proof over arbitrary formulas is undecidable here. *Recommend as written*, with the tests
   as the safety net and `Decision.Ambiguous` at run time.
6. **Test coverage.** Reporting which rows no test hits is useful and cheap (the evaluator knows). *Recommend
   a follow-up* (a `rowsUntested` list in the plan output), not this slice.
7. **`DECIDE` on client surfaces** (R26). A client that holds the published tables can evaluate a table
   locally (a form that shows the level an approval needs). *Recommend allowing it*, since the table is
   pure and the outputs are the author's intent; a table that must not leave the server is not used in a
   client surface and `DECIDE_UNAVAILABLE` says so if a surface is refused. Confirm that exposing the
   definitions to clients (not only outputs) is acceptable: the compiled form lets a client read the
   rows. If not, `DECIDE` becomes server-only like `LOOKUP`, and no client behavior changes.
   **Decision for this slice:** server-only. Client surfaces refuse `DECIDE` with `DECIDE_UNAVAILABLE` and
   serve no table definition; exposing definitions to clients is a follow-up that needs a product call.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3, R5 | `lookups.spec.ts › LOOKUP and LOOKUPREQUIRED return the field, null or LOOKUP_NOT_FOUND; a null key matches nothing`; `core_formula::tests::lookup_arity_and_literals` | `acceptance/api` (black-box); kn-core unit |
| R2 | `lookups.spec.ts › the table needs a matching range key or unique key, and a tenant or root-write scope` (each diagnostic) | black-box |
| R4 | `lookups.spec.ts › DATE ranges are closed, DATETIME half-open; a null as-of is no date; NULL selects the undated form` | black-box |
| R6 | `records_it::lookups::two_rows_is_ambiguous_defect`; `› the answer is independent of row order` | kn-core DB test |
| R7 | `records_it::lookups::lookup_uses_the_range_index` (`EXPLAIN` shows the gist index) | kn-core DB test |
| R8 | `core-formula shared vectors lookup_unavailable_in_clients` (Rust, wasm, TypeScript); `lookups.spec.ts › refused in applicableWhen, view conditions and seal conditions` | unit, three runtimes; black-box |
| R9 | `lookups.spec.ts › limits: call sites, nested lookups, per-request tuples with formulaErrors`; `core_metadata::lookups::tests::identical_tuples_read_once` | black-box; kn-core unit |
| R10 | `records_it::lookups::statement_timeout_is_lookup_timeout` | kn-core DB test |
| R11 | `lookups.spec.ts › a reader without read on the table has the formula suppressed; a rule still evaluates; saving a formula over an unreadable table is LOOKUP_NOT_READABLE (plan apply and bundle apply too)`; `records_it::lookups::rls_is_not_elevated` | black-box; kn-core DB test |
| R12 | `lookups.spec.ts › a table, a field or a key a formula uses cannot be deleted or renamed (IN_USE)`; `core_config::plan::tests::lookup_refs_are_graph_edges` | black-box; kn-core unit |
| R13 | `lookups.spec.ts › a derive freezes, a formula field is live` | black-box |
| R14, R37, R38 | `automation › lookup.evaluate returns record and version`; `decision-tables.spec.ts › result meta carries table and version` | black-box |
| R15 | `lookups.spec.ts › there is no multi-row lookup` (diagnostic) | black-box |
| R16 | `money.spec.ts › CONVERT and FXRATE obey the lookup limits` (p10/03) | black-box |
| R17, R18 | `decision-tables.spec.ts › the config type, natural key, permissions, inputs and outputs` | black-box |
| R19 | `decision-tables.spec.ts › a row's when sees inputs only; clock, lookup and DECIDE are refused; then values are typed`; `core_formula::tests::decision_schema_from_inputs` | black-box; kn-core unit |
| R20, R21 | `core_decisions::tests::first_unique_collect_and_nomatch`; `decision-tables.spec.ts › hit policies and noMatch` | kn-core unit; black-box |
| R22 | `decision-tables.spec.ts › result shapes` | black-box |
| R23 | `decision-tables.spec.ts › identical unique conditions are decisionOverlap; limits are maxItems` | black-box |
| R24 | `core_decisions::tests::step_budget_is_shared`; `decision-tables.spec.ts › a maximal table evaluates under the limit` | kn-core unit; black-box |
| R25 | `core_decisions::tests::same_inputs_same_result_on_two_pods` (shared vectors `decisions.vectors.json`) | unit |
| R26, R27 | `formulas.spec.ts › DECIDE in a rule, a derive and an approval condition`; `› DECIDE_INPUTS and DECIDE_INPUT_TYPE`; `approvals.spec.ts › the condition uses a table` | black-box |
| R28 | `decision-tables.spec.ts › the flow tool evaluates and the flow save checks a literal table`; `flow-tools catalog check` | black-box |
| R29, R30 | `decision-tables.spec.ts › no data permission is needed, definitions are VIEW_SETUP; wrong input types are DECISION_INPUT_INVALID` | black-box |
| R31 | `decision-tables.spec.ts › the dry run stores nothing and reports an evaluation error with a 201` | black-box |
| R32 | `core_settings::seed::tests::decision_and_lookup_settings_have_seeded_defaults` | kn-core unit |
| R33, R34 | `decision-tables.spec.ts › a save with a failing test is DECISION_TEST_FAILED and stores nothing`; `acceptance/config › a plan that breaks a test fails its check` | black-box |
| R35 | `kn::config::tests::test_decision_tables_command_exit_code` | kn unit |
| R36 | `acceptance/ui › the decision table page lists rows and tests, and runs a dry run` | black-box (UI) |
| C1, C2 | `core_formula::tests::host_capabilities_gate_functions` | kn-core unit |
| C5 | `core_config::plan::tests::lookup_refs_are_graph_edges` | kn-core unit |

Every rule in §2 and every change in §3 has a test above before the slice is built.

## 7. Contracts touched

kn-protocol: `schemas/config/types/decision-tables.v1.schema.json` (new); `schemas/metadata/formula-diagnostic.v1`
(the new codes); `openapi/core/decisions.yaml` (new: `POST /api/decision-table-evaluations`, with
`x-kn-no-location`, `x-kn-tree`, `x-kn-agent`) and `schemas/core/decision-table-evaluation.v1.schema.json`;
`errors.yaml` (§3 C4); the `flow-tools` records `decision.evaluate`, `lookup.evaluate`; the
`collections` and `fields` config types' graph edges (R12); `setting-definitions.json` (nine
settings); the generated types and agent tools (`pnpm generate`). kn-core: a migration for the
`decision_table` table and the `decision-tables` system collection (`kn-core/metadata/system/collections/decision-tables.json`),
the kernel declaration, `core-formula` (the host capability, the three functions, the vectors), a new
`core-decisions` crate (evaluator, no database) linked by `core-flows`, `core-approvals` and `kn`,
`core-metadata` (the lookup host, `lookups.rs`, the read statement), `core-config` (graph edges, plan
test step), `kn-core/src/routes.rs` and its route-table snapshot, `kn` (`kn config test`). kn-sdk-web:
`@kn/formula` (the diagnostics and `DECIDE` evaluation), the generated types, the setup page widget.

## 8. Docs to update

`kn-core/docs/config-types.md`, `system-collections.md`, `errors.md`, `flows.md`, `query.md`;
`kn-core/CLAUDE.md` package map and test list; `kn-sdk-web` formula docs; `kn-protocol/README.md`;
`docs/config-repo.md` (the test command, R35); `kn/.claude/docs/kn-binary.md` (`kn config test`);
`inventory/features.yaml` (two rows); `specs/p2/16-formulas.md` (a status note: the pure-engine rule
now has a host capability); the specs index; this status line. A **security PR** (formula function that
reads another collection under a caller's binding; `pipeline.rs`, `derive.rs`, `routes.rs`), so it
waits for Craig's review.
