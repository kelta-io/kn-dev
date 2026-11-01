# Spike (b): embedded Cedar replaces the Cerbos PDP

**Verdict: PASS. Both halves pass. The spike does not switch to its fallback (Cerbos sidecar
behind the `core-authz` trait).**

| Half | Decision table | Cedar = PDP | Differ | Unexplained | Custom rules |
|---|---|---|---|---|---|
| Synthetic (§1–8) | 49,430 rows, 54 tenants | 49,176 | 254 | 0 | 50 shapes: 38 translate, 8 `cel` fallback, 2 invalid, 2 without condition |
| Production, prod clone 2026-11-01 (§9) | 775,506 rows, 29 tenants, full matrix, no sampling | 775,506 | 0 | 0 | 0 rules in production |

The deciding numbers for the production half (§9):
- **Decision table.** Every tenant of the clone that has a profile (29) is in the table. The
  deployed generator (`f10ce99`, with PR #2124) wrote the reference policies. A real Cerbos
  0.40.0 PDP decided all 775,506 rows with 0 errors. Cedar agrees on all of them, in both modes.
  Cerbos 0.42.0, the version production runs, gives the same answers (0 differences). So does
  the production policy store itself, read from the clone (0 differences).
- **Store = generator.** All 145 tenant policies in the production store (29 tenants × 5) equal
  the generator's output as JSON trees. Cedar strict validation: 0 errors in 29 tenants.
- **CEL.** Production has 0 custom rules. The criterion holds vacuously: 0 translated, 0
  fallback, 0 invalid, 0 (profile, collection) pairs that lose SQL pushdown. The synthetic half
  covers every shape the generator and the UI can emit.
- **Owner scope and sharing on real data.** 260 per-row decisions and 70 SQL list predicates on
  real users, records and shares: 0 differences. Real data exercises little: 1 owner-scoped
  record and 0 groups. The synthetic half (4,320 decisions, 18 queries) remains the main
  evidence.
- **Speed on the largest real policy set** (241 policies): 20.9 µs p50 and 111 µs p99 per
  decision with request slices. Compile plus strict validation takes 375 ms p50.

> **Production finding (§9, item 4).** Some worker pods started without the Cerbos Admin API
> password in the 24 hours before the clone. Such a pod logs "Cerbos policy sync is disabled"
> and cannot push policies. The push runs on the pod that handles the permission change, so a
> revocation handled by that pod would not reach the PDP. Seen: 16 such lines at 8 pod starts,
> in one 15-minute window on 2026-10-31. No change was lost: 0 "not synced" lines, and the store
> matched the metadata at clone time. The current worker ReplicaSet has the password. Embedded
> Cedar removes the push step, and with it this failure. Cause, already known and resolved: a
> cross-repo merge-order slip. kelta-io/kelta#2121 removed the default admin password and was
> merged before RZWare/homelab-argo#514 set the new one. Policy sync was off from about 16:02Z
> to 16:18Z on 2026-10-31.

The synthetic half in detail:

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

Partial evaluation and policy analysis are **experimental** in Cedar (§4, §6).

> **Read §7 first.** The spike found security-relevant behaviour in the reference generator:
> custom deny rules cannot take effect, and a custom rule can apply outside its collection.
> PR #2124 (deployed in `f10ce99`) fixed §7.1–7.3 in the reference. Production has no custom
> rules, so these findings changed no production decision.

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

The production half (§9) reads a **clone** of production only, never production itself. Every
output goes to `prod/` (gitignored), because rows carry real ids.

```bash
# port-forward to the clone and its read-only libpq env (PGHOST must be 127.0.0.1)
kubectl -n kelta-next port-forward --address 127.0.0.1 svc/prod-clone-rw 15432:5432 &
source <clone-ro.env>
scripts/prod-extract.py                    # fixtures, owner data, sampled records -> prod/
scripts/prod-oracle.sh snapshot            # deployed f10ce99 generator -> prod/out/policies (+ snapshot)
export KN_SPIKE_OUT=prod/out KN_SPIKE_MATRIX=prod
scripts/cerbos-table.sh 0.40.0             # real PDP decides every row -> prod/out/table.jsonl
scripts/cerbos-table.sh 0.42.0             # the production version -> prod/out/table-0.42.0.jsonl
scripts/cerbos-prod-store.sh               # production's own store (no push) -> table-store.jsonl, store-diff.json
./target/release/spike-b table-diff table.jsonl table-0.42.0.jsonl
./target/release/spike-b table-diff table.jsonl table-store.jsonl
./target/release/spike-b compare           # Cedar vs PDP, both modes -> prod/out/summary.json
./target/release/spike-b prod-sizes        # sizes + bench on the largest policy set -> sizes.json
./target/release/spike-b prod-coercions prod/records   # real rows vs typed entities -> coercions.json
scripts/prod-owner-share.sh                # owner scope + shares on real data -> prod/out/owner-share.json
```

`KN_SPIKE_SYS_SAMPLE=<n>` samples system collections deterministically if the matrix grows too
large. The run here did not need it.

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

**Status in production (§9).** PR #2124 is deployed (`f10ce99`). It compiles `deny` to
`EFFECT_DENY` (7.1), puts the rule CEL in parentheses under its guard (7.2), escapes visual
values and validates rules at save (7.3), and ignores a body `tenantId` (7.8). Items 4–7 were
not re-checked against `f10ce99`. On the clone no tenant has a custom rule, so none of 7.1–7.4 changed a production decision,
and the snapshot and deployed generators give identical policies on real metadata (178 of 178
files).

## 8. Risks

| Risk | Note / mitigation |
|---|---|
| Partial evaluation and SymCC are experimental or pre-1.0 | `tpe` sits under `experimental`, and `symcc` is 0.8.0. Pin exact versions. Keep the residual-to-SQL walker small and covered by the owner-share differential test (per row vs SQL), run in CI. |
| Linear policy cost | Request slices are mandatory (§5). Rebuild slices on config change. Bound slice-cache memory per tenant. |
| Slice-cache cardinality | Slices are keyed per (profile, action, resource type). Real tenants have few policies but many profiles and collections. The tenant with the most profiles (222 profiles, 13 policies) touched 116,775 slice keys in the table, and most slices are empty (p50 0 policies). Build slices lazily, cache them with an LRU bound, and share one empty slice (§9). |
| Extension-value cost | Encode `decimal` and `datetime` as `Long` in hot entities (§5). |
| Decimal range and precision | Cedar `decimal` has 4 decimal places, with a maximum of ~9.22e14. CURRENCY is `NUMERIC(18,2)` (up to 1e16), and DOUBLE PRECISION can exceed 4 dp. Fixed-point `Long` (scale 2 for CURRENCY) is exact over the full CURRENCY range. DOUBLE needs a declared scale. On the clone, real CURRENCY values fit (scale ≤ 2, max ~6.1e7). 46,144 real DOUBLE values have more than 4 dp, mostly coordinates (§9). |
| Datetime precision | Cedar datetimes have millisecond precision. Reference DATETIME reads back as an RFC 3339 `Instant` string, which works for the `@ts` shadow. Finer stored precision is truncated. On the clone, 15 of 244,932 real values have sub-millisecond precision. |
| Field types must follow real data | The prod half found AUTO_NUMBER typed as `Long` in the compiler; its values are formatted strings. Fixed (now `String`). Type every field kind from the reference's storage, and keep a coercion check on sampled real rows in CI. |
| Fallback rules block pushdown | Those (profile, collection) pairs filter rows after the fetch. Production has none today (0 rules). Config health should show them. |
| Closed action vocabulary | `*` means "all declared actions". A check for an undeclared action is denied. The prod half found every action the worker and gateway send inside the vocabulary, except the admin authorization test endpoint, which forwards any action (§9). |
| Deliberate deviations change prod decisions | §7.1–7.3 change behaviour for tenants that have such rules. Production has none, and #2124 fixed the reference, so the decision tables on both stacks agree (§9). Keep the prod-clone diff as the rollout gate for tenants that add rules later. |
| cvc5 dependency | Ship it pinned in the image, or run the analysis as a job. Without it, the access-change screen is unavailable, but authorization is unaffected. |
| Images pinned by tag | Pin the Cerbos and Postgres images by digest before this harness becomes the `authz/` suite's oracle. |

## 9. Production half (prod clone, 2026-11-01)

**Verdict for the production half: PASS.** Cedar and the PDP agree on 775,506 of 775,506 rows
built from real metadata. Production has no custom rules. The production policy store equals
the generator's output.

### 9.1 Method

| Input | What was used |
|---|---|
| Data source | A CNPG clone of production, read through a port-forward with a read-only role. Production Postgres was never queried. Clone data stays in gitignored `prod/`; this file holds aggregates only. |
| Fixtures | `scripts/prod-extract.py` loads each tenant the way `CerbosPolicySyncService.syncTenant` and `BootstrapRepository` do: active collections as RLS returns them (the tenant's own plus system collections), active fields, profiles with system, object and field permissions, and custom rules. |
| Tenants | 31 in the clone. 29 have at least one profile and are all in the table: 13 active, 1 provisioning, 15 decommissioned (the store holds policies for all of them). 2 have no profiles; `syncTenant` skips them, and so does the table. |
| Oracle | The **deployed** generator: `CerbosPolicyGenerator` and `CustomRuleCel` at `f10ce99` (includes PR #2124), with the sync's rule extraction (`oracle/deployed/.../SyncCel.java`). Sources are copied into `prod/oracle/src`; the snapshot copy in `oracle/src` is unchanged. |
| #2124 effect | The snapshot generator (`ef8810964`) was run on the same fixtures. Output: 178 of 178 policy files identical. #2124 changes nothing on real metadata, because there are no rules and no id needs escaping. |
| PDPs | Cerbos **0.40.0** (the spike's reference) and **0.42.0** (the version production runs), each with the oracle's policies pushed to a fresh sqlite store. Then 0.42.0 again on **production's own store**, read from the clone's `cerbos` database through the postgres driver, with nothing pushed. |
| Matrix | Per tenant: every profile, plus four negative principals (an unknown profile, an empty profile, a profile under another tenant id, another tenant's profile under this tenant id). Kinds: every granted system permission plus a missing one; collection checks by id (gateway shape) and record checks by name (worker shape) on every visible collection plus a missing one, actions create/read/edit/delete plus `approve`; field checks read/write/unmask plus `edit` on every field with a field permission, the first two fields of each tenant collection and the first field of two system collections, plus a missing field. |
| Record shape | Production collections have no custom rules, so the worker sends collection-wide record checks (`__collection_wide__`, no record attributes). The table does the same. |
| Sampling | None for the decision table: the full matrix ran. Records: at most 200 rows per tenant collection (item 11). Bench: every second row of the largest policy set's own table rows (item 10). |
| Synthetic re-check | After the harness changes for this half and the AUTO_NUMBER fix (item 11), `compare` was re-run on the synthetic inputs. `summary.json`, both `mismatches-*.json` and both `rules-*.json` are byte-identical to the tracked files. |

### 9.2 Decision table

| Kind | Rows | Allow | Cedar = PDP (`translate`) | Cedar = PDP (`cel`) |
|---|---|---|---|---|
| collection | 360,370 | 18,176 | 360,370 | 360,370 |
| record | 360,370 | 18,176 | 360,370 | 360,370 |
| field | 37,656 | 28,240 | 37,656 | 37,656 |
| system_feature | 17,110 | 1,490 | 17,110 | 17,110 |
| **Total** | **775,506** | **66,082** | **775,506** | **775,506** |

Per tenant: 7,026 to 284,534 rows (median 15,996) and 65 to 4,652 allows (median 2,027).
Every tenant has 0 mismatches. The tenant with the most rows is the one with the most profiles
(222). The system_feature allows (1,490) equal the granted system-permission rows, one each.

| Comparison, same 775,506 rows | Differ | PDP errors |
|---|---|---|
| Cerbos 0.40.0 vs Cedar, both modes | 0 | 0 |
| Cerbos 0.40.0 vs Cerbos 0.42.0 | 0 | 0 / 0 |
| Cerbos 0.40.0 vs production's store on 0.42.0 | 0 | 0 / 0 |

**The production store.** It holds 153 policies:
- 145 tenant policies for the 29 tenants (5 each). All equal the deployed generator's output as
  JSON trees. Only array order differs, because `syncTenant` loads profiles without `ORDER BY`.
- 4 base policies.
- 4 stale resource policies of one tenant that has no profiles now. Nothing in that tenant can
  match them. Cedar compiles from metadata on each config change, so it keeps no such state.

Cedar strict validation: 0 errors in 29 tenants. The 29 tenants compile to 921 Cedar policies.

### 9.3 CEL classification

`profile_custom_rules` has 0 rows in the whole clone.

| Outcome | Rules | Tenants |
|---|---|---|
| Translated to Cedar | 0 | 0 |
| `cel` fallback | 0 | 0 |
| Invalid | 0 | 0 |
| (profile, collection) pairs that lose SQL pushdown | 0 | 0 |

The criterion "every prod CEL custom rule translates or runs in the `cel` post-check" holds
vacuously. The rule shapes a tenant can create are the 50 synthetic shapes (§3): 38 translate,
8 run in the fallback, and 2 are now rejected at save by #2124.

### 9.4 The twelve checks

1. **Same table on real metadata.** Done (§9.2). 775,506 rows over 29 tenants, full matrix.
   0 mismatches in either mode, 0 PDP errors, so no causes to list.
2. **Effect values.** 0 rules, so 0 effect values. No tenant's decisions change from §7.1.
   #2124 also fixed §7.1 in the reference.
3. **Guard escapes.** 0 rules, so 0 top-level `||` and 0 root ternaries (§7.2).
4. **Visual values and today's PDP errors.** 0 visual rules, so 0 bad values (§7.3). Worker logs
   in Loki, last 24 hours:
   - 0 lines for fail-closed checks, failed checks, the circuit breaker or timeouts.
   - 0 error lines from the Cerbos pods.
   - 16 worker ERROR lines, all "Cerbos policy sync is disabled" (the Admin API password is not
     configured). They come from 8 pod starts across three worker ReplicaSets, within 15 minutes
     on 2026-10-31.
   - 0 "not synced" lines, so those pods dropped no push. 274 "policies synced" lines came from
     other pods.
   - The current worker ReplicaSet reads the password from its secret.

   **Security-relevant.** The push runs on the pod that handles the permission change. A pod
   without the password drops the push, so a revocation it handles would not reach the PDP.
   Embedded Cedar has no push step. The window was the known #2121 / homelab-argo#514
   merge-order slip, already resolved (see the note at the top).
5. **CEL constructs in use.** 0 translated, 0 fallback, 0 invalid in every tenant (§9.3). 0
   (profile, collection) pairs lose SQL pushdown.
6. **Group rules.** 0 rules read `P.attr.groups`. The clone also has 0 group memberships, so
   §7.4 does not affect production.
7. **Numeric and datetime fields.** No rule references any field. The columns, across all
   tenants:

   | Type | Fields (with data) | Tenants | Values | Max \|x\| | Max scale | Beyond Cedar `decimal` |
   |---|---|---|---|---|---|---|
   | CURRENCY | 69 (41) | 10 | 1,791 | ~6.1e7 | 2 | 0 |
   | DOUBLE | 38 (20) | 5 | 118,293 | ~1e4 | 13 | 46,144 values beyond 4 dp |
   | PERCENT | 2 | – | 5 | – | ≤ 4 | 0 |
   | NUMBER | 47 | – | 4 (integers) | – | 0 | 0 |

   DATETIME: 145 fields (58 with data), 244,932 values. 15 values in 7 fields have
   sub-millisecond precision, which Cedar would truncate.
8. **Actions.** 0 rules with `*` or a non-CRUD action. Check sites at `f10ce99`:
   - The worker sends record and collection create/read/edit/delete, field read/write/unmask,
     and system permission names.
   - The gateway sends collection CRUD (`checkObjectPermission`) and system permissions
     (`API_ACCESS`, `MANAGE_TENANTS`, the override permissions).
   - `AuthorizationTestController` forwards an action the admin types, unvalidated. It is the
     only path that can send an action outside the vocabulary. Cedar denies such an action.

   The table probes record `approve` and field `edit`: 0 mismatches. With no `*` rule, the PDP
   denies them too.
9. **Inactive or missing collections.** 0 rules, so none point at a bad collection. All 259
   object-permission rows (in the 8 tenants that have any) point at active, visible collections.
   The one field-permission row points at an active field. 10 active users have no profile; the
   empty-profile principal covers them. Both engines deny it on every collection, record and
   system-permission check. Its field checks fall to the default field permit (1,821 of 2,428
   allowed), but a field check only follows a record check that passed (§7.5).
10. **Sizes.** Per tenant:

    | Measure | Min | Median | Max |
    |---|---|---|---|
    | Profiles | 2 | 8 | 222 |
    | Active collections (own + system) | 112 | 120 | 134 |
    | Active fields | 1,424 | 1,482 | 1,640 |
    | Object-permission rows | 0 | 0 | 108 |
    | Field-permission rows | 0 | 0 | 1 |
    | Cedar policies | 5 | 13 | 241 |
    | Compile + strict validation | 42 ms | 65 ms | 471 ms |
    | Slice keys the table touches | 2,350 | 5,753 | 116,775 |

    Bench on the largest policy set (241 policies, 19 profiles), single thread, release build.
    Its own table rows: 15,951 checks × 3 passes.

    | Path | p50 | p99 | Rate |
    |---|---|---|---|
    | Compile + strict validation (5 runs) | 375 ms | 378 ms (max) | |
    | `decide` with request slice | 20.9 µs | 111 µs | ~38.9k/s |
    | `decide`, whole policy set | 241 µs | 307 µs | ~5.0k/s |

    Slices: 6,194 cached, 0 to 33 policies each (p50 0). Real policy sets are small: the
    median tenant has 13 policies. Slice-cache cardinality is the cost to watch instead: the
    tenant with 222 profiles touched 116,775 slice keys for 13 policies (§8).
11. **Real record attributes.** Today the worker sends no record attributes, because no
    collection has a custom rule (item 1). For the day rules exist, real rows were mapped the
    way the worker maps them (`toAttributeValue`) and built into typed Cedar entities. Sample:
    4,328 rows from 18 tenants, 66,453 values.
    - 1,035 DOUBLE values (7 coordinate fields in 2 tenants) have more than 4 dp. Cedar
      `decimal` would round them.
    - The compiler typed AUTO_NUMBER as `Long`, but its values are formatted strings: 253 values
      were left out. Fixed in `cel_translate.rs` (AUTO_NUMBER is now `String`); re-run: 0.
    - The §2 typing cases (a string in CURRENCY, a non-integer in INTEGER, a value out of range)
      occur 0 times.
12. **Owner scope and shares on real data.** 3 tenants have owner-scoped collections or shares:
    30 real users, 9 collections (8 owner-scoped and 1 shared system collection), 10 records
    and 9 shares. The reference composition (the real PDP on the deployed generator's policies,
    plus the ported owner predicate, share widening and write guard) vs Cedar:
    - Per row: 260 decisions, 43 allowed, 9 of them only through a share. 0 differ.
    - SQL: 70 list queries on a throwaway Postgres 15 with the same ids. 44 were decided without
      a predicate (allow all or deny). 26 ran a predicate. 0 differ from the reference's id set.

    Real data exercises little: 1 record in an owner-scoped collection, and 0 groups. The
    synthetic half (§4) remains the main evidence for owner scope and sharing.

### 9.5 What remains open

- The gateway sends principal attributes (`profileName`, `groups`) that the table holds fixed.
  No production policy reads them, so they cannot change a decision today.
- Production has no custom rules and almost no owner-scoped data. Re-run this half on a fresh
  clone before cut-over, and gate each tenant's switch on a 0-mismatch table.
