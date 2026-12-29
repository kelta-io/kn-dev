# P2.16 — One formula engine and computed fields

> **Status:** ✅ Built (Phase 2; gated: `reports/p2-parity.md` records the gate as passed on both topologies, 2026-11-11, and the inventory row `core.formula.formula-fields` is `complete`). Spec approved by Craig, 2026-11-02. The engine, WASM reader, packaged SDK facade, computed-field runtime and editor/check integration are merged and covered by the gate's deployed acceptance.
> **Repos:** kn-core, kn-sdk-web, kn-protocol · **Extractor session:** Phase 2 orchestration, 2026-11-02 · **Implementer session:** separate session required
> **Reference:** `kelta-io/kelta` at `2b75fbd47d12b0c1af6034276c5d2af3f2c1f505`; spike d vectors record their original `ef881096` sources.
> **Note (kn-dev spec p10/05):** the engine stays synchronous and pure by default. A host may pass `Capabilities`, so `LOOKUP`, `LOOKUPREQUIRED` and `DECIDE` compile on server surfaces and evaluate by a pending-pass loop; without them they are `LOOKUP_UNAVAILABLE` / `DECIDE_UNAVAILABLE`, as in wasm and TS.

> **Amended by p8/40 (§2 H):** a formula field, a validation rule and a derivation may read a field through to-one references (`account.region`). The engine still reads nothing: its host reads the related records first, with the caller's own access, and passes them in. "No dotted navigation" and "record-local" below hold for every other surface (`RELATED_UNAVAILABLE`).

## 1. Scope

Inventory rows: `core.formula.formula-fields` and the FORMULA portion of
`core.metadata.extended-field-types`. Depends on p2/05; uses built p2/08 graph/schema,
p2/10 SDK and p2/14 access pipeline. One native Rust engine `core-formula`, the same engine
built as `@kn/formula` WASM, computed field metadata/read values, and an editor check API.
No stored computed column. Filtering/sorting/grouping/aggregation on formulas is refused
until Phase 8's optional pgrx extension. Validation rules, flow consumers and rollups remain
owned by p2/26, later flow slices and p2/27, but consume this engine rather than another parser.

Reference prefixes: RC = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime`;
W = `kelta-worker/src/main/java/io/kelta/worker`; WEB = `kelta-web/packages/formula/src`;
DOC = `kelta-marketing/src/content/docs/data-model/formula-fields.md`.
Spike paths are relative to `spikes/d-formula/`. The spike is conformance evidence and a possible
implementation starting point, not an automatic approval of its entire public API.

### Field definition and evaluation

Seed field-types entry FORMULA, computed true, no storageType, alias/renderer `formula`, search
none. A field gains `formula: {expression, returnType}` rather than generic fieldTypeConfig;
returnType is TEXT, NUMBER or BOOLEAN, immutable after create. Expression must be nonblank.
Defaults, required, unique/index, companions and user-provided record values are disallowed on
formula fields. A submitted formula value fails 400 `computed` at its attribute pointer,
even when equal to the computed value. Source writes and formula-definition edits do not
materialize a column or rewrite existing records.

Save-time checking compiles, resolves exact-case field names in this collection, infers result
type, rejects unknown references, function/arity errors, impossible operand types and return
mismatch, and rejects direct/transitive cycles. Nullable results are allowed for all return
types. A formula referencing another formula reads that formula's computed value; dependency
order is independent of fieldOrder. Changing a source field's type/name/deleting it must leave
all dependants valid or fail atomically. Inactive source fields are invalid references.

Use a single typed context builder: STRING/TEXT/picklist → text; integer/float/decimal and
currency/percent → exact decimal from decimal text, not an intermediate f64; DATE → civil date;
DATETIME → instant; BOOLEAN → bool; JSON/many values → opaque JSON; missing nullable value →
null. Reference IDs are UUID text, never an implicit related-record fetch. No dotted navigation,
network/database access, global variables, eval or user code. Formula field dependencies are
record-local and published as p2/08 graph edges with restrict delete.

Evaluate requested formulas and their dependency closure after row authorization and before
sparse projection; omitted source attributes still contribute. Internal consumers can compute
on final merged write values, but computed outputs never enter persisted attributes, history
diffs or source record-change payloads. All top-level/included record reads and write responses
use the same computation path. Evaluate only what the response needs. Source read denial
suppresses the formula attribute and its diagnostics too, transitively; derived data must never
reveal a source the caller cannot read. Row predicates still apply before evaluation. This is
mandatory when p2/24 adds finer FLS, not an option for a formula creator to disable.

Runtime data errors (division by zero, overflow, invalid regex/date) yield null for that
formula and resource-level `meta.formulaErrors[field] = {code,message,position?}`; successful
nullable results have no diagnostic. A dependant of an errored formula is null with code
DEPENDENCY_ERROR. Other records/fields in the response remain readable. Diagnostics contain
no source values. Blank/invalid definitions fail on save instead of becoming stored poison.
No `#ERROR` sentinel in a typed numeric/boolean/text value. The API's data and errors top-level
members are never mixed. Renderers show a clear computed-error state from resource meta.

### Language, numbers and clock

Adopt spike d RESULT.md §3 D-01–D-23 and all `vectors/*.vectors.json` as the language baseline,
with the deliberate field/check boundaries below. The baseline is a Kelta Next decision, not a
requirement for compatibility with either reference. These semantics run identically natively
and in WASM:

- Literals: decimal, single/double quoted strings, true/false/null; ASCII field identifiers.
  Precedence: unary, multiply/divide, add/subtract, one nonassociative comparison, AND, OR.
  Operators and aliases follow shared-parity vectors. String escaping takes the next character;
  string length/positions/order use UTF-16 units. No implicit JavaScript inherited properties.
- IF, AND, OR, BLANKVALUE, && and || evaluate lazily. Both branches are statically checked;
  unevaluated branches produce no runtime errors. Builtin names are case insensitive, field
  names case sensitive. Bool→number is a type error. VALUE accepts strict decimal strings with
  surrounding ECMAScript whitespace; no hex, NaN, Infinity or Java numeric suffixes.
- Decimal arithmetic uses rust_decimal's 96-bit coefficient, scale 0–28; division retains up to
  28 fractional places with half-away-from-zero rounding when precision is exhausted. ROUND
  uses half-away-from-zero. Overflow is an error, never infinity. Normalized text has no
  exponent or trailing fractional zeros. Negative zero is zero. 0.1+0.2=0.3 is true.
- Decimal JSON boundary matches p2/05: JSON number up to 15 significant digits, otherwise exact
  normalized decimal string. Context schema identifies numeric strings as numeric; generic
  strings remain text. Native and WASM expose the same value contract.
- Preserve the explicit baseline null agreements: TEXT(null) and concatenation use `null`;
  null arithmetic/comparison follows spike vectors (including null >= 0 true); ISBLANK and
  BLANKVALUE are the explicit tools for blank logic. This is documented, tested behavior.
- REGEX is full match with a linear-time Unicode engine, no backreferences/lookaround.
  Invalid patterns are errors; all targets build the same feature profile. No regex provider
  setting that changes the language on only one target.

The engine takes explicit `{now,tz}`; there is no ambient clock/zone. Seed tenant-only runtime
setting `formula.time-zone`, string, default UTC, accepting UTC, fixed ±HH:MM or a valid IANA
zone. No user override for server business expressions. One request captures one instant,
used by every record/formula; NOW returns it, TODAY is its date in tenant zone. Clients preview
with the environment returned by the check API, not browser local time. Bundle the same tzdb
revision in native/WASM; expose engineVersion and tzdbVersion in check/WASM metadata. A tzdb
upgrade is a coordinated engine version change, tested on both targets.

### Functions and type checking

The 21 builtins are TODAY, NOW, ISBLANK, BLANKVALUE, IF, AND, OR, NOT, LEN, CONTAINS, UPPER,
LOWER, TRIM, TEXT, VALUE, ROUND, ABS, MAX, MIN, REGEX, DATEDIFF. Baseline function coercions
and minimum arity are vector-defined; extra arguments retain the baseline ignored behavior.
Static analysis validates every supplied argument's references/syntax even when ignored.
Numeric operators accept numeric or numeric-text values where baseline permits; dynamic text
parsing is runtime checked. + yields text if either operand is text, otherwise numeric.
IF and BLANKVALUE unify compatible branch types including null; incompatible known branches
fail. TEXT permits any value; opaque JSON can convert to canonical JSON text, but cannot be
ordered. Comparison returns boolean; ISBLANK accepts any type; Boolean operators use baseline
truthiness, while evaluateBoolean requires an actual boolean result. Nullability propagates
through the inferred type without silently claiming a nonnullable return.

No public AST schema or serialized bytecode contract. @kn/formula exposes async initialization,
compile(expression, fieldSchema?), check(...), extractFieldRefs(...), evaluate(compiled, values,
environment), evaluateBoolean and evaluateMany; compiled handles are opaque, process-local,
version-bound, disposable. Errors use {code,message,position?}, UTF-16 offset. Reads use own
properties only. WASM batch evaluation preserves input order and returns independent value/error
results per row. Node 24 and browser are supported; React is optional and separate. Host custom
functions are deferred until a generic module extension can ship the same semantics to both
targets; builtins cannot be overridden. Without fieldSchema, compile is the untyped expression-engine boundary used by generic
consumers and conformance vectors: missing own keys evaluate as null per the baseline. With a
schema, compile/check reject unknown fields and impossible types. Collection field saves and
formula-checks always supply a schema; they cannot select permissive mode. Internal cache
size and optimization flags are not a public compatibility contract.

### Limits and check API

Seed tenant runtime settings: formula.max-expression-bytes 65536 (1–1048576),
formula.max-nesting 512 (1–512), formula.max-evaluation-steps 1000000 (1–10000000),
formula.max-output-bytes 1048576 (1–16777216). Hard maxima are mechanism safety bounds;
default budgets and stricter tenant choices are data. Check before allocation where possible;
count VM steps and generated output, not just recursion. Engine uses supplied limits on both
targets. Regex compiled size hard maximum 1 MiB. Limit exhaustion is a typed LIMIT error,
never a panic or browser hang. Long flat chains do not recurse. No tenant-writable cache knobs.

`POST /api/formula-checks` is a nonpersisted JSON:API resource creation; requires
CUSTOMIZE_APPLICATION. Request type formula-checks, attributes expression, returnType,
optional values (sample attributes); relationship collectionId → collections, optional fieldId → fields for an edit. The field must
belong to the collection; the check substitutes this draft expression in its dependency graph
without saving it (cycles can therefore be reported in the editor). Server loads
only this tenant's collection definition; no record fetch. Response 201 with a fresh resource
id, attributes valid, inferredType, nullable, fieldRefs (unique first-appearance order),
diagnostics (ordered by position, then code), environment {now,tz} (now is RFC 3339 UTC with exactly millisecond precision), engineVersion, tzdbVersion,
limits {maxExpressionBytes,maxNesting,maxEvaluationSteps,maxOutputBytes} and optional preview {value,error?}. Invalid expression/type produces valid:false and
diagnostics, still 201; malformed envelope is 400, unauthorized 403, unknown/foreign collection
404. No Location/GET/list/persistence/history for checks; Cache-Control:no-store. Diagnostics
codes: SYNTAX, UNKNOWN_FIELD, UNKNOWN_FUNCTION, ARITY, TYPE, RETURN_TYPE, CYCLE, LIMIT;
runtime codes DIVISION_BY_ZERO, OVERFLOW, INVALID_REGEX, INVALID_DATE, DEPENDENCY_ERROR.
Saving a bad definition returns 400 FORMULA_INVALID at /data/attributes/formula, meta.diagnostics
in this same shape. Change returnType returns 400 FORMULA_RETURN_TYPE_IMMUTABLE.

Filter/sort/group/aggregate using formulas returns 400 INVALID_QUERY, source.parameter naming
the offending query. Formula metadata advertises computed/readOnly, result schema and no
query operators. A sparse read of only a formula still computes its hidden dependency closure.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Computed formulas have no stored columns and always reflect current source values, including merged PATCH; caller cannot override computed output. | DOC Formula fields; W/listener/FormulaComputeHook.java:28-47,117-160 |
| R2 | Arithmetic, text, logic, field references and all 21 functions obey the language baseline; native/WASM never diverge. | WEB/{parser,builtins,FormulaEvaluator}.ts; spike RESULT.md §2–3 and vectors |
| R3 | Formula dependencies evaluate in topological order; cycle/invalid reference definitions fail atomically. | W/listener/FormulaComputeHook.java:35-40; dependency extraction at :140-160 |
| R4 | TEXT/NUMBER/BOOLEAN return type stays immutable; formula filtering/sorting are unsupported. | DOC Formula fields; RC/query/DefaultQueryEngine.java:1053-1097 |
| R5 | Runtime expression failures are visible per field without failing the whole record/list. | RC/query/DefaultQueryEngine.java:1073-1097; W/listener/FormulaComputeHook.java:43-47 |
| R6 | The same engine supports validation/editor use, field extraction, boolean evaluation and batch evaluation. | WEB/index.ts; spike RESULT.md §1,5 |
| R7 | Field metadata/options remain tenant-scoped and use generic write permission, outbox/ConfigChanged and config history; edits affect all replicas. | Existing p1/03, p1/07, p2/08 contracts; W/listener/FieldConfigEventPublisher.java |
| R8 | Sparse fields, includes and write responses compute identically and preserve row authorization and denied-source confidentiality. | RC/query/DefaultQueryEngine.java:208,1053; p2/14 access pipeline; reference gap fixed C6 |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | One engine compiled native/WASM; adopt spike D-01–D-23 (decimal, lazy guards, explicit zone, linear regex, typed errors, bounded nesting, own-key context). | yes | Server/preview agree; reference differences and bugs are recorded in spike RESULT §3. |
| C2 | Save-time schema type/reference/cycle checks and immutable returnType, nonblank expression; invalid draft checked via formula-checks. | yes | Editors find mistakes before production reads fail. |
| C3 | Runtime null plus resource meta.formulaErrors replaces #ERROR sentinel and inconsistent numeric fallback. | yes | Preserve typed values and distinguish legitimate null from failure. |
| C4 | Formula config has a closed schema, graph dependencies and explicit readOnly/computed metadata; no recompute jobs or materialized outputs. | yes | Generic metadata tools see one truthful dependency graph. |
| C5 | Decimal output preserves exact values across JSON/WASM; tenant zone/environment and data-driven budgets supplied explicitly. | yes | No browser rounding or local-zone drift; bounded execution. |
| C6 | Derived field suppression follows denied source dependencies transitively; diagnostics never leak source values. | yes | Formulas cannot bypass field access. |
| C7 | Opaque compiled handles replace public reference AST/custom-function override APIs; formula-checks is JSON:API 1.1. | yes | Stable small API without duplicating evaluator implementation or Java DTOs. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| FormulaToSqlTranslator and expression filters/sorts | Dead reference translation; Phase 8 pgrx, not approximated SQL | spike RESULT.md §7 item 17; DOC filter/sort restriction |
| FormulaRecomputeService's discarded results | Nothing persisted; current-read computation suffices | spike RESULT.md §5; W/service/FormulaRecomputeService.java |
| Separate TS evaluator, #ERROR value sentinel, arbitrary built-in overrides | Replaced C1/C3/C7 | WEB/FormulaEvaluator.ts; spike RESULT.md §3 |
| Extra date/format/CASE functions, remote lookup expressions | Additive future language/version work, no current supported job removed | spike RESULT.md §7 item 16 |

## 5. Open questions

Craig review recommendations: adopt spike's exact-decimal/lazy/Unicode regex baseline and
explicit tenant zone; preserve its tested null conventions; use null plus structured per-field
errors rather than #ERROR; reject invalid/cyclic definitions at save; defer custom host
functions/public AST. These recommendations make the design concrete. The most visible product
choice is the error representation: recommend structured meta so numeric fields stay numeric.
No Java shape or implementation library decision needs product approval.

## 6. Test map

All new HTTP cases are acceptance/api/tests/formulas.spec.ts, forSlice('p2/16'). Engine vectors
must also run natively and in the shipped WASM package in implementation CI; merely testing the
old spike does not pass this slice. Vector harnesses supply explicit budgets where a vector
intentionally exceeds tenant defaults (the long-chain probe), and separately assert default
budgets reject oversized input. Field-specific save/check rules are tested at their typed
boundary rather than rewriting generic language-vector expectations.

| Rule/change | Test / required implementation check | Where |
|---|---|---|
| R1, R3, C4 | computed values and dependency order survive source PATCH; caller cannot inject computed values | black-box |
| R2, C1, C5 | lazy guards and decimal values; full four vector files plus Java ports | black-box; core-formula native and @kn/formula Node/browser CI |
| R3, C2 | invalid references/types/cycles fail before mutation | black-box |
| R4 | immutable return type and rejected formula queries | black-box |
| R5, C3 | runtime error is typed null with per-resource diagnostics | black-box |
| R6, C7 | editor checks return diagnostics and preview without storing records | black-box; WASM batch/opaque-handle/disposal unit tests |
| R7 | metadata edits affect existing records; isolation and permission checks | black-box; outbox rollback/ConfigChanged internal tests |
| R8, C6 | sparse formula reads resolve dependencies; denied-source transitive suppression | black-box sparse; kn-core access-pipeline unit tests, FLS suite when p2/24 lands |
| C5 | deterministic tenant-zone preview and exact decimal string | black-box; native/WASM timezone/DST/precision/budget vectors |
| C2, C4 | item schema and graph edges, reference/type-change guards | metadata-contract generic schema suite; kn-core graph validator unit tests |

## 7. Contracts touched

kn-protocol first: formula.v1.schema.json (field config), formula-diagnostic.v1.schema.json,
formula-checks JSON:API request/response OpenAPI, field-types entry schema (computed:true forbids storageType; physical entries require storageType), generated
result/readonly/operator metadata and resource meta.formulaErrors. Expression dependencies
are derived by the shared compiler into exact fields graph edges (not regex-scanned names).
Settings definitions enter core's formula namespace ownership; environment metadata is one
schema consumed by native/WASM. No new event type; config changes use existing ConfigChanged.
Typed SDK consumes generated schemas and resource meta. No handwritten admin/formula endpoint
client beyond generic records transport; @kn/formula is the compute package, not an HTTP client.

## 8. Docs to update

Implementer updates core metadata/query/formula docs, protocol schemas/OpenAPI, SDK/WASM build
and editor docs, native/WASM conformance CI, inventory completion after deployed checks, suite
README and this status. Native tests must not be called WASM proof. Larger completed milestones may be tagged/released after their integration tests pass,
per Craig’s updated 2026-11-03 decision. Craig reviews this spec before a different session implements it.

## 9. Merged implementation evidence — 2026-11-03

Native engine [Core #82](https://github.com/kelta-io/kn-core/pull/82), WASM bridge
[#83](https://github.com/kelta-io/kn-core/pull/83), lazy context reader
[#84](https://github.com/kelta-io/kn-core/pull/84), narrow WASM CSP contract
[protocol #69](https://github.com/kelta-io/kn-protocol/pull/69), and packaged facade
[SDK #30](https://github.com/kelta-io/kn-sdk-web/pull/30) are merged after clean applicable CI.

The merged [Dev #217](https://github.com/kelta-io/kn-dev/pull/217) external verifier passed
against SDK source `5f3d298c21559f9908118ee75e570a7de3cf184a` and Core source
`e2cbc5b9aab5fa5e4451c18304d67b11332e58ee`. It compared committed SDK Git blobs to
the trusted main-push [WASM run 41619596455](https://github.com/kelta-io/kn-core/actions/runs/41619596455),
artifact `13222628110`, and verified the successful exact-source
[native main CI 41619597048](https://github.com/kelta-io/kn-core/actions/runs/41619597048).
All six shipped files matched, including manifest and conformance report. The WASM binary
is 2,581,441 bytes; conformance covers 365 vectors with engine `1.0.0` and tzdb `2026e`.
SDK PR CI passed TypeScript, browser and aggregate checks; its image job was inapplicable.
SDK #30 merged as `ed65edf652488de477ea133feb72362911ab11f5`.

Computed metadata [Core #85](https://github.com/kelta-io/kn-core/pull/85) merged as
`73cfd373295bb6e1924469411b9485110449f496`; prospective AST schema and dependency
validation [Core #86](https://github.com/kelta-io/kn-core/pull/86) merged as
`29b3f66b0a90f5b3a4ebcc856ac2a7df641fc64b`. The strict check API contract merged in
[protocol #68](https://github.com/kelta-io/kn-protocol/pull/68). The blocks formula-peer
prerequisite [SDK #31](https://github.com/kelta-io/kn-sdk-web/pull/31) merged as
`16161f9a016c239bd3da98e658762ec98694584c` after clean applicable CI.

Runtime read/write/include/revert projection, setup check API and transactional graph validation
[Core #87](https://github.com/kelta-io/kn-core/pull/87) merged as
`82cd5ed9ab372cb87059d272d0b7a53455bce36c`, preserving reviewed head
`c7155fa7309477cfedd968774b904920d5d089df`, after every applicable check passed.
Native [CI41645687625](https://github.com/kelta-io/kn-core/actions/runs/41645687625)
passed774 tests (one existing skip); exact WASM conformance passed365 vectors. Actual
PostgreSQL tests cover sparse/includes and query refusal, no computed columns/overrides,
prospective definition rollback, current metadata revision binding, empty/runtime-error Check
previews, and successful write-only create/PATCH without computed disclosure. The two remaining
snapshot failures in the preceding run were repaired using actual generator output from the
merged diagnostic helper #88; the final required run passed.

Generated [protocol #71](https://github.com/kelta-io/kn-protocol/pull/71) merged as
`ff66c8e3135c8a9c995251c7d6c48c45bbadf609`. Its five schema copies match that actual
Core merge source. It also makes standalone compound-schema compilation register only embedded
local resources; strict validation and nested negative/unresolved-reference tests remain.

The shared controlled editor [SDK #32](https://github.com/kelta-io/kn-sdk-web/pull/32)
merged as `372b9fb13bc34cb07d8652456565335183c6d443` after
[CI 41639823143](https://github.com/kelta-io/kn-sdk-web/actions/runs/41639823143):
459 unit tests and 24 browser tests passed, plus types, lint, builds and the required aggregate.
Checks use the generated API contract. Explicit preview loads exact WASM under CSP/Trusted
Types, compares local results/diagnostics to Core, and refuses mismatched or missing authority.
Independent review findings on computed classification, disabled Retry and malformed responses
were fixed and re-reviewed before merge. These browser tests use a fixture API and actual WASM;
they do not prove the deployed Core endpoint or shell flow.

The dependency prerequisite [shell #30](https://github.com/kelta-io/kn-shell/pull/30)
merged as `bb4444a6843d3baf5369ca31c0d61cb2b1eb1a86`, pinning all four SDK packages to
that same source. Its TypeScript/image/aggregate CI passed. Local verification passed339 unit
tests,17 bundle/catalog checks, startup tests, frozen install and production builds; the checked
end-user graph is733295/750000 bytes. This adds shared wiring/catalog, not field setup.

Computed display/read-only/query affordances and draft-mode editing
[SDK #33](https://github.com/kelta-io/kn-sdk-web/pull/33) merged as
`87fcedca6204835629a93376805e1a70b2578e0c` after
[CI41645984971](https://github.com/kelta-io/kn-sdk-web/actions/runs/41645984971)
passed477 unit and26 browser tests plus types/lint/build/aggregate. Exact decimal strings are
not coerced through Number, nullable diagnostics remain distinct from legitimate null, computed
values do not enter writes, and computed filter/sort controls are absent. The version checker
now verifies unreleased descriptors' actual first-parent introduction/history, preserving1.0.0
introduction and required contract increments instead of weakening those checks.

The four-package [shell #31](https://github.com/kelta-io/kn-shell/pull/31) pin merged as
`d412a2c9ef019eb686c8f3cde2f1cbc3f1a93bf8`. Field authoring
[shell #32](https://github.com/kelta-io/kn-shell/pull/32) merged as
`d134022e6140487fca7af391847c6bddaf534865` after clean TypeScript/image/aggregate CI.
Its frozen-source local verification passed357 unit tests,17 bundle/catalog tests, startup,
types/lint and production builds. Bundle invariants pass at746708/750000 end-user bytes.
The wizard creates no hidden collection for checks; existing fields use actual IDs, immutable
return types and explicit samples with recursive numeric precision-loss rejection.

[SDK #34](https://github.com/kelta-io/kn-sdk-web/pull/34) merged as
`8baf111a13ada248ca4c11b1013670ed36190e84` after clean CI, including 486 unit tests,
generated contracts, typed resource metadata and decimal control/formatter precision fixes.
Its catalog is unchanged from SDK33; its older verified WASM remains explicitly intermediate.
[Protocol #72](https://github.com/kelta-io/kn-protocol/pull/72) merged the actual Shell32
component snapshot as `e3511a1eb69566307b9c6b769b6b923a4109d0bf`;
[Core #89](https://github.com/kelta-io/kn-core/pull/89) merged as
`c2822a14c2fd00a645e62150ee7d2a8de6f7f3f1` after clean CI.
[Protocol #73](https://github.com/kelta-io/kn-protocol/pull/73) copies back the generated
package example at `b479aebdc9a4fcfc8f4c3ed438ff7f51a89f9cbc`.
All 69 catalog entries agree across these selected sources.
Core main native run 41657705063 and exact-WASM run 41657704483 succeeded (774 native
passes plus one existing skip; 365 WASM vectors). The strict Core artifact reader verified
artifact 13240337819 against that exact main commit. This proves artifact origin, not final
SDK packaging: refresh and independently compare the six committed SDK files, align the
remaining consumer pins, then run real deployed API/UI acceptance. [Dev #225](https://github.com/kelta-io/kn-dev/pull/225) merged three real UI cases as
`90fbb89ba344504e88298734f20e75bf2183a8a9` after clean type/discovery CI,
including currency-companion precision preservation; typechecks/discovery do not prove runtime.
 The cumulative Phase 2
gate has not run. Final source candidates must be verified again at their selected commits;
this evidence does not authorize tags or releases.


## UI acceptance preparation (2026-11-03; no deployed result)

`acceptance/ui/tests/admin/formula-fields.spec.ts` adds three real Next jobs, tagged with
`forSlice('p2/16')`: prospective collection wizard formula plus forward scalar source saved in
one collection-definitions request, with Check/Preview disabled before a collection exists;
existing collection's shared FieldDialog/FormulaEditor including invalid syntax, diagnostic
focus, server-refused invalid save with draft retained, quoted exact NUMBER samples,201 check
and an actual lazily fetched WASM preview, immutable existing returnType and save/reload; and
record list/detail exact high-precision decimal (ordinary CURRENCY write is quoted text,
authoritative GET body and raw HTTP token both verify every source digit), typed null with DIVISION_BY_ZERO diagnostic,
no computed form/inline-edit/sort/filter controls and actual server query refusal. The same
record case changes only the real currency-code companion USD→EUR through RecordForm, saves
an actual PATCH and verifies raw/parsed source amount, computed total and formatted source
digits remain exact. This is the existing05/16 precision contract, not a new product semantic.

The UI fixture creates ordinary current-profile object grants for each owned custom collection
and waits for real admitted200 access. It does not assume implicit14 custom-collection READ.
DataFactory supports explicitly deferring its route wait until this authorization step; existing
callers keep their original behavior. The same common field input fixture now carries the
already approved formula definition, without a new product/write API.

| Existing16 rules | Added real UI case |
|---|---|
| R1,R3,R7,C2 | wizard formula+forward source; actual shared atomic definition, no hidden creates |
| R2,R4,R6,C1,C2,C5,C7 | existing field editor syntax/draft/focus, exact quoted decimalCheck and realWASMPreview, immutable returnType, save/reload |
| R1,R4,R5,R8,C3,C5 | computed decimal/null list/detail, denied query/edit controls and exact actual record/definition metadata |

Preparation evidence: strict full UI TypeScript check and raw Playwright discovery passed;
three new cases are discovered, not run. Raw suite count increases147→150; Phase1 selection
remains unchanged: actual discovery through the gate parser reports108 all-in-one/109 split
both before and after these three Phase2-tagged additions (raw147→150, later37→40). Final cohort-dependent
absence is a failing selected test, never a feature/fixture skip. These tests do not establish
backend/schema/WASM consumer alignment, live rendering or either-topology acceptance. Final
candidate still requires both topologies, genuine credentials/current14 authority, CSP-compatible
actual WASM, zero selected skips and the unchanged cumulative source-candidate gate39.
[SDK #35](https://github.com/kelta-io/kn-sdk-web/pull/35) merged as
`9b2d5117a33ff8c0eec5ce83dfdf8009ad6bf9ca` after clean CI (486 unit and 27 browser tests).
Root independently reran the strict artifact reader and six committed-file comparison against
Core c2822a1 / run 41657704483 / artifact 13240337819 before merge.
[Shell #33](https://github.com/kelta-io/kn-shell/pull/33) merged as
`6f1483689228c12dd72593058985de3a738beeef` after clean TypeScript, image and aggregate CI.
All four SDK packages pin that exact SDK merge commit. Frozen installed checks passed
357 unit tests and 17 script tests; bundle size was 748100/750000 bytes, with unchanged
69-component catalog. These source/package checks do not establish deployed acceptance.
