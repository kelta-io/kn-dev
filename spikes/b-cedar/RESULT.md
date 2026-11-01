# Spike (b): embedded Cedar replaces the Cerbos PDP (synthetic half)

**Verdict for the synthetic half: PASS, with documented deviations.**

- **Decision table.** 49,430 rows built from the `CerbosGeneratedPolicyIT` goldens and from every
  rule shape the generator can emit. A real Cerbos 0.40.0 PDP decided every row. Cedar agrees on
  49,176 rows. All 254 differences are explained; none is unexplained. Every difference is one of
  three things:
  - a reference bug that Cedar deliberately does not reproduce (232 rows),
  - the closed action vocabulary (17 rows),
  - typed attribute values that a typed column cannot produce (30 rows, but see §8).
- **Golden IT assertions.** The 96 IT rows agree under both engines.
- **CEL rules.** Every custom-rule shape in the corpus is handled, in one of two ways:
  - 38 of the 50 generator shapes translate to Cedar.
  - 8 shapes run in the `cel` crate as a host-side pre-check. On those rows the crate matches the
    PDP exactly.
- **Partial evaluation** turns a list query under owner scope and sharing into a SQL `WHERE`
  clause. The clause returns exactly the reference's rows on Postgres 15: 18 of 18 queries and
  4,320 of 4,320 per-row decisions.
- **Speed.** One decision takes 53 µs p50 and 71 µs p99 on one thread. That covers building the
  entities and the request, then evaluating. Today a check takes ~27 ms; a local Cerbos 0.40 HTTP
  check measured 4.5 ms p50 here.

Partial evaluation and policy analysis are **experimental** in Cedar (§4, §6). The prod-profile
half (§9) is still open. Spike (b) as a whole stays undecided until that half has run.

> **Read §7 first.** The spike found security-relevant behaviour in the reference generator:
> custom deny rules cannot take effect, and a custom rule can apply outside its collection.
> These are reference fixes. Handle them as security PRs, never auto-merged.

Stack:
- rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`.
- Libraries:
  - `cedar-policy` 4.14.0 with features `tpe` and `partial-eval`
  - `cel` 0.15.0
  - `sea-query` 1.0.2 (postgres backend)
  - `cedar-policy-symcc` 0.8.0
- Containers:
  - `ghcr.io/cerbos/cerbos:0.40.0` (the reference version), with 0.42.0 as a cross-check
  - `postgres:15-alpine`
- Solver: cvc5 1.3.1, the static release binary. It was downloaded into the session scratchpad
  and not installed system-wide.
- Oracle: Java 25 runs the reference `CerbosPolicyGenerator` copied verbatim from snapshot
  `ef8810964`. It reproduces the five golden policy files of `CerbosPolicyGeneratorTest`
  exactly, compared as JSON trees (5/5 MATCH).

## Re-run

Every script starts its own containers and removes them on any exit: `kn-spike-b-cerbos` and
`kn-spike-b-pg`, on random localhost ports.

```bash
cd ~/GitHub/kn-dev/spikes/b-cedar
CARGO_BUILD_JOBS=6 ~/.cargo/bin/cargo build --release
# fixtures + Java oracle (reference policies). Add the golden check with:
#   KN_GOLDEN_DIR=<reference>/kelta-worker/src/test/resources/cerbos/golden
./target/release/spike-b prepare
scripts/cerbos-table.sh 0.40.0            # real PDP decides every row -> out/table.jsonl
scripts/cerbos-table.sh 0.42.0            # optional cross-check -> out/table-0.42.0.jsonl
./target/release/spike-b compare          # Cedar vs PDP, both modes -> out/summary.json, mismatches-*.json
scripts/owner-share.sh                    # owner scope + shares, TPE -> SQL on Postgres -> out/owner-share.json
./target/release/spike-b bench            # Cedar numbers -> out/bench.json
scripts/cerbos-table.sh 0.40.0 bench      # same, plus the PDP single-check baseline
CVC5=<path to cvc5 1.3.1> ./target/release/symcc-demo [perf]   # §6 -> out/symcc*.json
```

To read the generated Cedar, look in `out/cedar/<tenant>/{schema.cedarschema, policies.cedar,
rules.json}`. `compare` regenerates it, and git ignores it.

## 1. What was built

| Piece | Shape |
|---|---|
| `crates/kn-authz-cedar` | The compiler. It takes the same inputs as `CerbosPolicyGenerator` (collections, fields, profiles with system/object/field permissions, custom rules) and emits a Cedar schema and a policy set per tenant. Both pass **strict validation** with 0 errors on all 54 tenants. |
| `cel_derive.rs` | Ports the rule-to-CEL derivation: the visual-to-CEL conversion and the legacy `principal.id` rewrite. It keeps the reference's bugs on purpose, so the CEL each rule sees is the reference's. Its output matches the Java oracle on every rule (0 differences). |
| `cel_translate.rs` | CEL to Cedar. Every expression becomes a pair (true when, false when) guarded by `has`. This reproduces CEL's error semantics: a missing attribute or a type error means "no match". Constants fold, including `C.perms[P.attr.profileId]`. If a construct has no Cedar equivalent, the translator reports it and does not guess. |
| `cel_fallback.rs` | The `cel` crate host, with the strings extension plus `now()` and `hasIntersection()`. It runs untranslatable rules before evaluation and passes the ids of matching rules in `context.celTrue`. Numbers are passed as doubles, as Cerbos's protobuf `Value` does. |
| `request.rs` | Builds entities and requests from a check: principal, record, field, collection or feature. Record attributes are **typed** from the field type. A value the type cannot hold is left out and logged as a coercion. |
| `slice.rs` | Request slices (§5). |
| `residual_sql.rs` | Partial evaluation to a SQL predicate (§4). |
| `crates/spike-b` | The harness. It builds the decision table, pushes the oracle's policies to the PDP, compares the two engines, runs the owner-share check on Postgres, and benchmarks. |
| `crates/symcc-demo` | Access-change analysis (§6). |

**Cedar model.**

Entities:
- `User in [Profile]`, with attributes `tenantId`, `profileId`, `userId`, `email` and the
  optional `userType`, `groups`, `memberOf` and `geoCountry`.
- `Collection`, `Field` and `Feature`.
- One entity type per collection, `Rec_<name>`, plus `AnyRecord`.

Record attributes:
- the typed fields
- the system fields
- a `"<field>@ts"` datetime shadow for each DATETIME field
- the share sets `shareRead/EditUsers/Groups`

Actions are the platform vocabulary: `feature:<PERM>`, `collection:*`, `field:{read,write,unmask}`
and `record:{create,read,edit,delete}`.

Each piece of today's policy becomes a named Cedar policy:
- per profile and collection: a CRUD permit
- VIEW_ALL and MODIFY_ALL permits
- field forbids: HIDDEN forbids read and write; READ_ONLY forbids write; MASKED forbids unmask and write
- the default field permit
- share permits
- owner-scope forbids for read, write and create
- custom-rule permits and forbids

Every policy carries a tenant guard. A custom rule's collection guard is the policy scope
(`resource is Rec_X`), not a string `&&` (§7.2).

## 2. Decision table and mismatch list

**Rows.** There are 49,430 rows over 54 tenants:
- 45,230 record checks
- 2,066 collection checks
- 1,616 field checks
- 518 system-feature checks

The tenants are:
- `tenant-golden`: the IT fixture, with its own 96 assertions
- `tenant-ext`: extended shapes, for example the UI's `deny`, `*` actions and name-keyed collections
- `tenant-os`: owner scope and sharing
- `tenant-perf`: 22 collections, 17 profiles and 10 rules
- `tenant-r01` … `tenant-r50`: one tenant per custom-rule shape the generator and UI can emit

Each tenant gets the cross product of profiles, actions and resources. Record checks use 12
record variants per rule collection, chosen so that each rule condition is both true and false
at least once, and each attribute is missing at least once.

**PDP versions.** Cerbos 0.40.0 and 0.42.0 decide all 49,430 rows identically.

| Mode | Agree | Differ | Unexplained |
|---|---|---|---|
| `translate` (CEL→Cedar where possible, `cel` crate otherwise) | 49,176 | 254 | 0 |
| `cel` (every rule through the `cel` crate) | 49,206 | 224 | 0 |

Every difference, with its cause (from `out/summary.json`; per-row detail in
`out/mismatches-*.json`). Direction is PDP → Cedar.

| Rows | Direction | Cause | Class |
|---|---|---|---|
| 96 | Deny → Allow | **r33**: a visual rule value contains an unescaped `"`. The derived CEL is `R.attr.status == "x" \|\| true \|\| "y"`, a type error. The PDP accepts the policy (Admin API 200) and then errors on **every record check of the tenant**. The worker fails closed, so every record is denied. Cedar drops the invalid allow rule and decides the rest normally. | reference bug (§7.3) |
| 96 | Deny → Allow | **r38**: visual `in` with the string the UI input sends gives `R.attr.region in US,EU`, a parse error. The effect is the same as r33. | reference bug (§7.3) |
| 17 | Allow → Deny | Action `*` (r35, `x-star`): Cerbos's `*` also matches actions outside the platform vocabulary (the probe sends `record:approve`). Cedar's actions are declared, and an undeclared action is denied. | closed vocabulary |
| 9 | Allow → Deny | Effect `deny`, as the admin UI stores it (r34, `x-ui-deny`). The reference turns anything except `EFFECT_DENY` into `EFFECT_ALLOW`. Cedar compiles `deny` to a forbid. | reference bug (§7.1) |
| 6 | Allow → Deny | Top-level `\|\|` in the rule CEL (r13, r18, r47). The reference's `guard && a \|\| b` parses as `(guard && a) \|\| b`, so the rule also matches **other collections**. Cedar keeps it to its own collection. r27 (a ternary at the root) is flagged the same way, but its else branch is `false`, so no row differs. | reference bug (§7.2) |
| 30 | Allow → Deny | Typed attributes (r05, r10, r39 only). A record variant carries a value its field type cannot hold: a string in CURRENCY, a non-integer in INTEGER, or a value outside Cedar's decimal range. Values beyond 4 decimal places are rounded. Cerbos compares the raw JSON; Cedar leaves the attribute out, so the rule does not match. Typed columns cannot produce the first two cases. The range and precision cases *can* (§8). | typing |

In `cel` mode the 30 typing rows disappear, because the crate receives raw JSON as Cerbos does.
The 224 rows left are exactly the reference-bug and vocabulary rows. **The `cel` crate itself
causes 0 differences.**

Each deviation could be reproduced if bit-for-bit parity were the goal, but that was not built.
For example, a compat flag could compile `deny` to a permit. Reproducing the deviations would
carry the bugs forward, so this spike recommends against it.

## 3. CEL classification

The corpus has 76 rules over all tenants: the 50 generator shapes, plus the extended,
owner-share and perf rules. The result for the 50 shapes:

| Outcome | Shapes | Rules |
|---|---|---|
| **Translated** to Cedar | 38 | r01–r18, r22–r25, r27, r30–r32, r34, r35, r39–r47, r50 |
| **`cel` fallback**: host evaluates, Cedar reads `context.celTrue` | 8 | r19 `matches()` · r20 `size()` · r21 `lowerAscii()` · r26 `%` · r28 string `<` · r29 `exists()` macro · r48 `double(<string>)` · r49 string `+` |
| **Invalid**: the PDP fails the tenant (§7.3) | 2 | r33 (type error), r38 (parse error) |
| No condition / disabled | 2 | r37 / r36 |

Over all 76 rules: 60 translated, 10 fallback, 2 invalid, 2 without a condition, 2 disabled.

**Constructs that translate.** Comparison, equality and the boolean operators, including
three-valued `||` absorption and the ternary. Also:

| CEL | Cedar |
|---|---|
| `in` over list or map literals | membership |
| `has()` | `has` |
| `contains()`, `startsWith()`, `endsWith()` | `like` with escaping |
| `double()` and `int()` on numeric attributes | `decimal` / `Long` |
| `timestamp()`, `duration()`, `now()`, durations since | `datetime` / `duration` via the `@ts` shadow and `context.now` |
| `hasIntersection()` | `containsAny` |
| `+ - *` on constants | folded |

`P.attr.*`, `P.id`, `R.id` and `C.*` constants also translate.

**Constructs that need the fallback.** Regular expressions, `size()`, the string-extension
methods, `%` and `/`, string ordering, comprehension macros, string concatenation, and
`double()` of a string.

**Fallback rules and SQL.** The fallback is a pre-check, so it costs one `cel` evaluation per
check, per fallback rule in the request slice. It also **blocks SQL pushdown** for that profile
and collection, because the host cannot partially evaluate `cel`. The list path then falls back
to filtering rows after the fetch.

**Rule handling in the compiler.**
- Effect `deny` or `EFFECT_DENY`, in any case, compiles to a forbid.
- An unknown effect skips the rule and reports it.
- Invalid CEL compiles a deny rule to an unconditional forbid for its scope (fail closed) and
  drops an allow rule.
- Every outcome is in `out/rules-translate.json`. Kelta Next should surface these outcomes on
  config health.

## 4. Partial evaluation to SQL (owner scope + sharing)

**API.**
- `PolicySet::tpe(&PartialRequest, &PartialEntities, &Schema) -> TpeResponse`
- feature `tpe`; `partial-eval` is needed for the residual types
- both features belong to Cedar's `experimental` umbrella, so the API is not covered by semver
  stability

The steps:
1. The principal is concrete, the resource is an unknown `Rec_X`, and the context is concrete.
2. `TpeResponse::residual_policies()` returns the policies that are still conditional.
3. `Policy::to_pst()` turns each residual into a typed AST (`cedar_policy::pst`).
4. `residual_sql.rs` walks the AST into a `sea_query::Expr`.

The mapping:

| Residual | SQL |
|---|---|
| a field attribute | its column |
| `has` | `IS NOT NULL` |
| a `decimal` | `CAST(… AS numeric)` |
| `like` | escaped `LIKE` |
| a share set | `id IN (SELECT record_id FROM record_share WHERE collection=… AND shared_with_type=… AND shared_with_id IN (…) AND access_level IN (…))` |

The predicate is `(any permit) AND NOT (any forbid)`, with constant folding. Cedar's helper
`query_resource` only filters entities that are already loaded, so it cannot push down to SQL.

**Result** (`scripts/owner-share.sh`, `out/owner-share.json`). The fixture has six synthetic
users (`*@example.test`): internal, internal with VIEW_ALL, and portal. There are three
collections (owner scope ALL, PORTAL and NONE), 120 records each, and deterministic user and
group shares. Five custom rules sit on top: plain deny, visual deny, numeric deny, visual allow
and a CURRENCY threshold.

The reference composition is the real PDP plus the worker's owner-scope, share-widening and
write-guard logic, ported:
- Per row, read and edit: 4,320 decisions, **0 differences** from Cedar.
- Per list query: 18 queries (6 users × 3 collections), run on Postgres 15. Each returns
  **exactly the reference's id set**.
- A query whose decision is `Allow` has no predicate, and one whose decision is `Deny` sends no
  query.

Example: the portal user `member-c@example.test` lists `tickets`. The collection has owner scope
ALL and a custom rule "deny read when `priority >= 7`". The query has bound `$n` values, shown
inlined here:

```sql
SELECT "id" FROM "tickets" WHERE NOT (
  ("priority" IS NOT NULL AND (NOT "priority" < 7) AND (NOT (
      "id" IN (SELECT "record_id" FROM "record_share" WHERE "collection" = 'tickets' AND "shared_with_type" = 'USER'
               AND "shared_with_id" IN ('aaaaaaaa-0000-0000-0000-00000000000c') AND "access_level" IN ('READ', 'EDIT'))
   OR "id" IN (SELECT "record_id" FROM "record_share" WHERE "collection" = 'tickets' AND "shared_with_type" = 'GROUP'
               AND "shared_with_id" IN ('g-members') AND "access_level" IN ('READ', 'EDIT')))))
  OR (NOT (("owner" IS NOT NULL AND "owner" = 'aaaaaaaa-0000-0000-0000-00000000000c')
       OR "id" IN (/* same user share */) OR "id" IN (/* same group share */)))
) ORDER BY "id" ASC
```

The residuals that produced it are below. The record permit for `p-member` is fully true, so
only forbids remain:

```cedar
// custom:os-prio:read
forbid(principal, action, resource) when { (resource has priority) && (!(resource.priority < 7)) && (!(<read share>)) };
// owner:read:tickets
forbid(principal, action, resource) when { !(((resource has owner) && (resource.owner == "aaaa…000c")) || (<read share>)) };
```

Cedar prints `>=` as `!(<)`. The SQL is correct but not pretty. A peephole pass can tidy it.

**Build cost.** Partial evaluation plus SQL build takes 104 µs p50 and 122 µs p99 on the
699-policy tenant (§5). Pushdown also fixes a reference behaviour: today list reads filter rows
after the fetch and short-change pages (§7.7).

## 5. Performance

Setup:
- One thread, release build.
- Machine: 32 cores, load ~3 from other sessions.
- Tenant: `tenant-perf`, which compiles to **699 Cedar policies**. Compile plus strict
  validation takes 274 ms; this happens once per tenant config change, per pod.
- Results are in `out/bench.json`.

| Path | p50 | p99 | Rate |
|---|---|---|---|
| **Full path with request slice**: build entities + request + `is_authorized` (`decide`) | **52.8 µs** | **70.8 µs** | ~22k/s (p99.9 264 µs) |
| `is_authorized` only, request slice (p50 2, max 23 policies) | 7.0 µs | 38.6 µs | ~126k/s |
| `is_authorized` only, whole 699-policy set | 628 µs | 1,083 µs | ~1.5k/s |
| Full path, whole set | 687 µs | 874 µs | ~1.5k/s |
| `is_authorized` vs the first N policies (N = 0 / 1 / 10 / 100) | 0.8 / 3.2 / 14.8 / 133 µs | | |
| `is_authorized`, caller's profile slice (3–50 policies) | 80 µs | 128 µs | |
| Partial evaluation + SQL predicate build (list query) | 104 µs | 122 µs | ~9.6k/s |
| **Cerbos 0.40 PDP, HTTP on localhost, one check per call** | 4,465 µs | 7,861 µs | 237/s |

**Agreement.** On these 3,000 perf-tenant record checks, Cedar and the PDP agree 3,000/3,000.
Request slices change no decision (0 of 60,000).

**Request slices are required.** Cedar's authorizer evaluates every policy in the set it gets.
That costs ~0.9 µs per policy here, and a tenant set grows with profiles × collections.

For each (caller profile, action, resource type), the host keeps only the policies whose
*scope* can match:
- principal: `Any`, or `in` the caller's one profile
- action: `Any`, or equal to or listing the action (the schema has no action groups)
- resource: `Any`, or of the request's type

A policy outside that set cannot be satisfied, so leaving it out cannot change the decision.
This is a pure function of the policy set, so it is valid for one tenant config version. It
must be rebuilt on the `ConfigChanged` broadcast. In the bench, 1,895 slices were cached.

**Extension values are expensive.** Measured per request:
- principal entity: 3.2 µs
- record entity: 23.5 µs with two `decimal` and one `datetime`, vs 5.2 µs with strings only
- `Entities::from_entities`: 3.9 µs
- context with a `datetime`: 6.6 µs; it is cached per clock tick

Recommendation for `core-authz`: encode CURRENCY and DOUBLE as `Long` fixed-point, and DATETIME
as epoch-ms `Long`, in the hot entities. That removes most of the 31 µs record build. It also
fixes the range and precision risk in §8.

**Against today.** Today's ~27 ms is the prod p50 through the worker's gRPC path. The local
HTTP figure of 4.5 ms is a floor for a PDP sidecar. In-process Cedar is roughly 80–500× faster
per check. It also removes the breaker, the 50-resource batch limit and the network hop.

## 6. Policy analysis (SymCC): feasible

`cedar-policy-symcc` 0.8.0 (Apache-2.0) compiles a policy set, for one request environment, to
SMT-LIB and checks properties with cvc5:
- `check_implies` and `check_equivalent`
- `check_disjoint`
- `check_always_allows` / `check_always_denies`
- `check_never_errors`

Each has a `*_with_counterexample` form that returns a concrete request and entity store. The
upstream README says the compiler is formally modelled and verified in Lean. The crate pins
`cedar-policy =4.14.0`, the same version used here.

"What does this profile change grant?" is the following check, run for each request
environment from `schema.request_envs()` (one per principal type, action and resource type):

```
grants  = !check_implies(new, old)   // counterexample: a request the edit newly allows
revokes = !check_implies(old, new)
```

**Demo** (`crates/symcc-demo`, `out/symcc*.json`). The demo runs real edits on the compiled
tenants:

| Tenant | Edit | Result | Time |
|---|---|---|---|
| `tenant-os` (34 policies, 25 envs) | `p-member` gains Edit on orders | grants `collection:edit` and `record:edit` on `Rec_orders` | 120 ms |
| | remove custom deny rule `os-prio` | grants `record:read` on `Rec_tickets` | 57 ms |
| | `p-staff`: `tickets.priority` becomes HIDDEN | revokes `field:read` and `field:write`; grants nothing | 31 ms |
| | `p-member` gains VIEW_ALL_DATA | grants on 5 environments | 123 ms |
| `tenant-perf` (699 policies, 119 envs) | `p-05` gains Edit on `c-02` | grants `collection:edit` and `record:edit` on `Rec_leads` | 2.3 s |
| | set Delete to a value it already has | proves the edit is a no-op: 0 grants, 0 revokes | 2.2 s |
| | remove custom deny rule `perf-region` | grants `record:read` on `Rec_leads` | 2.2 s |

Per environment the check takes ~1–2 ms on the small tenant and ~17 ms on the large one. That
includes compiling both sets.

What production needs:

1. **Encode the one-profile invariant.** SymCC quantifies over *every* well-formed input. The
   schema allows `User in [Profile]` as a set, so counterexamples show a user in all three
   profiles. Some reported grants also only reach users who do not exist (for example,
   internal users holding the portal profile). The fix is to analyse the **edited profile's
   slice**: policies scoped to that profile, plus the unscoped ones. This is sound, because a
   user has exactly one profile, and it is much faster. The alternative is
   `compile_with_custom_symenv`, which upstream marks "use at your own risk" because it has no
   Lean counterpart.
2. **Check only affected environments.** Analyse only the environments whose action and
   resource type appear in the diff, not all 119.
3. **Ship cvc5.** The solver is a separate binary (`CVC5=<path>`), and the API is async (tokio).
   Ship cvc5 1.3.1 in the `kn-core` image, or run the analysis as a job.
4. **Rules that use the fallback** appear only as `context.celTrue.contains("<id>")`. The
   analysis treats them as "may or may not match", which is conservative but coarse.
5. **The crate is pre-1.0** (0.8.0). Its counterexample type `Env` prints Cedar values. The
   profile-change screen needs its own rendering of them.

## 7. Findings in the reference generator (snapshot `ef8810964`)

These are reference behaviours. The Cedar compiler does not reproduce them. Items 1–3 are
security-relevant: fix them in the reference as security PRs, never auto-merged. Also add them
to Kelta Next's `authz/` acceptance suite as expected decisions.

1. **Custom deny rules cannot take effect.**
   - `CerbosPolicyGenerator` (line ~292) emits `EFFECT_DENY` only when the stored effect equals
     `"EFFECT_DENY"`, ignoring case. Everything else becomes `EFFECT_ALLOW`.
   - The admin UI (`CustomPolicyEditor.tsx`) offers `allow` and `deny`, with `deny` as the
     default. `CustomRuleController` stores the value unchanged.
   - `profile_custom_rules.effect` is `varchar(10)`, so the 11-character `EFFECT_DENY` cannot
     even be stored.
   - Result: every stored custom rule compiles to an allow rule. A rule written as "deny edit
     when status = locked" *grants* edit on locked records, even to a profile with no edit
     permission. Cedar compiles `deny` to a forbid. This changes decisions for every tenant
     that uses deny rules (§9).
2. **A custom rule can apply outside its collection.**
   - The guard is concatenated as `R.attr.collectionId == "<c>" && <cel>`, without parentheses.
   - A rule whose CEL has a top-level `||` therefore matches matching records in **every**
     collection, for that profile and action.
   - A ternary at the root does the same when its else branch is not `false`.
3. **Visual condition values are not escaped**, so a bad value breaks every record check of
   the tenant.
   - `CerbosPolicySyncService.convertVisualToCel` concatenates the value into CEL.
   - A value with a `"` changes the expression. Combined with item 2, it can extend the rule
     beyond its collection.
   - `in` with the string the UI sends (`US,EU`) yields CEL that does not parse.
   - The Admin API accepts the invalid policy (200), and Cerbos fails at check time.
   - Then **every record check of the tenant** errors. The worker fails closed (all denied),
     and these errors count toward the pod-wide circuit breaker.
   - Kelta Next should build rule CEL or Cedar as an AST, never by string concatenation, and
     reject invalid rules when they are saved.
4. `P.attr.groups` is never sent on the worker's record checks. Rules that read it
   (`hasIntersection(P.attr.groups, …)`, `exists`) never match in production.
5. The default field permit has no tenant guard. The reference relies on the record check
   having passed first. Cedar's version carries the guard.
6. On a collection with an owner scope, an EDIT share does not let a non-owner edit. The write
   guard ignores shares. The Cedar compiler reproduces this behaviour to keep parity, and marks
   it in the compiler for a product decision.
7. List reads filter per row after the fetch, so pages come back short. SQL pushdown (§4) fixes
   this.
8. Noticed in passing, not tested: `CustomRuleController.createRule` takes `tenantId` from the
   request body before the scope header. RLS `WITH CHECK` should reject a foreign tenant id.
   Confirm that with a test.

## 8. Risks

| Risk | Note / mitigation |
|---|---|
| Partial evaluation and SymCC are experimental or pre-1.0 | `tpe` sits under `experimental`, and `symcc` is 0.8.0. Pin exact versions. Keep the residual-to-SQL walker small and covered by the owner-share differential test (per row vs SQL), run in CI. |
| Linear policy cost | Request slices are mandatory (§5). Rebuild slices on config change. Bound slice-cache memory per tenant. |
| Extension-value cost | Encode `decimal` and `datetime` as `Long` in hot entities (§5). |
| Decimal range and precision | Cedar `decimal` has 4 decimal places, with a maximum of ~9.22e14. CURRENCY is `NUMERIC(18,2)` (up to 1e16), and DOUBLE PRECISION can exceed 4 dp. Fixed-point `Long` (scale 2 for CURRENCY) is exact over the full CURRENCY range. DOUBLE needs a declared scale. |
| Datetime precision | Cedar datetimes have millisecond precision. Reference DATETIME reads back as an RFC 3339 `Instant` string, which works for the `@ts` shadow. Finer stored precision is truncated. |
| Fallback rules block pushdown | Those (profile, collection) pairs filter rows after the fetch. The prod half must count them (§9). Config health should show them. |
| Closed action vocabulary | `*` means "all declared actions". A check for an undeclared action is denied. Grep the worker and gateway for every action they check. |
| Deliberate deviations change prod decisions | §7.1–7.3 change behaviour for tenants that have such rules. Roll out with a prod-clone diff (§9) and a per-tenant notice. Keep fixing the reference first, so the decision tables on both stacks agree. |
| cvc5 dependency | Ship it pinned in the image, or run the analysis as a job. Without it, the access-change screen is unavailable, but authorization is unaffected. |
| Images pinned by tag | Pin the Cerbos and Postgres images by digest before this harness becomes the `authz/` suite's oracle. |

## 9. What the prod-profile half must check (on a prod **clone**)

1. **Run the same table on real metadata.** Load every tenant's collections, profiles,
   permissions and custom rules from the clone. Run the oracle, then the PDP, then Cedar, then
   compare. Use the same harness with real fixtures instead of synthetic ones. Report rows per
   tenant and every mismatch, with its cause.
2. **Effect values.** `SELECT effect, count(*) FROM profile_custom_rules GROUP BY 1`. Every row
   that is not an allow is today an *allow* (§7.1). List the tenants whose decisions change.
3. **Guard escapes.** Find rules whose derived CEL has a top-level `||`, or a `?:` with an else
   branch that is not `false` (§7.2).
4. **Visual values.** Find visual rules with a `"` in the value, with `in` and a string value,
   or with a non-numeric value in `greater_than`/`less_than` (§7.3). List tenants whose PDP
   checks error today: compare the worker's Cerbos error counts in logs to the tenants found.
5. **CEL constructs in use.** Count translated vs fallback vs invalid per tenant. Also count
   the (profile, collection) pairs that lose SQL pushdown.
6. **Group rules.** Find rules reading `P.attr.groups` (§7.4).
7. **Numeric fields in rules.** Find CURRENCY or DOUBLE fields referenced by rules, the
   maximum values and scales in their columns, and DATETIME precision.
8. **Actions.** Find rules with `*`, or with an action outside the CRUD set. Grep worker and
   gateway check sites for every action they send.
9. **Inactive or missing collections.** Find rules that point at inactive or missing
   collections, or at a collection referenced by name instead of id.
10. **Sizes.** Report profiles, collections, Cedar policies and slices per tenant, and
    compile/validate time for the largest tenant. Re-run `bench` on the largest tenant.
11. **Real record attributes.** Sample the worker's record payloads and diff them against the
    field types. Confirm the typed-coercion rows of §2 never occur, or list them.
12. **Owner scope and shares on real data.** For a sample of users, compare SQL pushdown
    against the reference composition, row by row, on the clone.
