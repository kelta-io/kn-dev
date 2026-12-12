# Spike p9/00: closure-table RLS: result

> **Status: result, 2026-12-12. Design call 1 stands: the closure table.** The correctness cases
> (R1–R16) are green, with the final shape too. With the fixes C6–C10 below, **98 of 107** P+A2
> cells meet §2.4 (round 3; round 2 had 71, then 79). Of the 9 misses, 6 are one shape, a non-root
> reach that holds most of the tenant; 2 are `OFFSET` paging at a 1 % reach and 1 is an update p99
> at an 11 % reach. **Craig accepted the 9 as stated costs** (spec §5 Q3, 2026-12-12), so the
> `ltree` fallback is not measured and Q2's cap does not apply. **C10's root role is allowed**
> (spec §5 Q4, Craig, 2026-12-12), a second closed exception to CLAUDE.md rule 4 that slice 03
> writes into the rule. Round 4 ran the rest: the node adds nothing measurable to the binding,
> K = 2048 is the best K, and node moves take 35–90 ms (Q9's 250 ms bar); during moves, Q8's
> update p99 rises 0.2–0.3 ms past its target at three reach points (→ Round 4).
> Spec: [`specs/p9/00-closure-rls-spike.md`](../../specs/p9/00-closure-rls-spike.md).

## Reproduce

```bash
spikes/p9-00-closure-rls/run.sh            # correctness, then the timing runs, ~3 h
spikes/p9-00-closure-rls/run.sh correctness
```

`run.sh` uses `scripts/test-db.sh` clusters (PostgreSQL 15.19, `postgres:15@sha256:baa22e62…`,
PgBouncer in transaction mode; settings in `results/postgres-settings.txt`), one for the correctness
cases and fresh ones for the timing runs (each cluster ends itself after 2 h). Seed 900. Machine:
Apple silicon laptop, 18 cores, Docker Desktop VM with 15.4 GiB. Times are client round trips
through PgBouncer, one client.

## The data set (§2.2)

| Tenant | Nodes | Max depth | Records | Reach points (subtree nodes / records) |
|---|---|---|---|---|
| T-bal | 10,000 | 8 | 1,000,000 | root; mid, depth 2 (1,111 / 111,637); leaf, depth 8 (1 / 141) |
| T-skew | 10,000 | 8 | 1,000,000 | root; mid-heavy, depth 1 (6,000 / 698,593); mid-light, depth 3 (248 / 9,611); leaf-max (1 / 71,081); leaf-none (1 / 0) |
| T-noise | 1,000 | 4 | 200,000 | — |

Deviation: Zipf s = 1.1 over 8,000 holder nodes puts ~15 % of T-skew's records on its top node, not
~10 %; kept as the spec's s.

## Correctness (§2.5)

**R1–R16 pass** on `p9_correct` (the same tree shapes, 100,000 records per tree), directly and
through PgBouncer (R13 only through it), with the chosen form (E2 F1, C6, C7):
`results/correctness-c7.log` and `results/moves-bouncer-c7.log` (`results/correctness.log` is the
first run, whose direct stage predates C7).

- **R8** ran 602 s with 4 movers, 8 readers and 4 writers: 38,221 moves, 54 cycles and 13,889
  moves deeper than 12 refused, 18,457 snapshot checks, 1,253,956 inserts. Afterwards the closure
  equalled the transitive closure of the parent pointers, depths included.
- **The depth cap is part of the test.** The first 10-minute run had no cap and kept the closure
  exact, but made only 7,832 moves: random moves drifted T-bal to depth 129, and its closure grew
  from ~70,000 rows to 639,000, so each move cost more. The movers now refuse a move that puts a
  node deeper than 12, as slice 01's `quota.max-tree-depth` will (`move_subtree_capped`).
- **The negative controls behave:** a permissive `org_node_reach` leaks (R16), and RLS off with
  no app predicate leaks (R14).

## Round 1: the policy forms (§2.3)

Under P (policy only) on T-bal: `results/round1-e1-e3.md` (E1–E3 × F0/F1 with today's
`tenant_isolation`) and `results/round1.md` (E2 F1 and E4 F1 with C6).

- **No form isolates cheaply on its own at a leaf.** The policy's settings are read at execution, so
  every form keeps root's plan (the creation-order index) at a leaf: Q1 page 1 at a 141-record leaf
  costs 160–180 ms in every form. A2 (the reach as a bound array in the app predicate) is required,
  as C5 expected: it brings the leaf to ~1 ms.
- **F0 is out.** Without the fast path, root reads a 10,000-element reach per statement; E3 F0 at
  root costs 3 s for Q1.
- **E3 and E4 (an array init plan) are out.** `= ANY(<array param>)` is a linear search per row:
  T-bal mid (1,111 nodes) counts in 1.3 s.
- **E2 F1 is chosen**: the hashed `IN` subplan, with the root fast path.
- **C6 (new): a second policy unfolds `tenant_isolation`.** Alone, `tenant_isolation`'s
  `tenant_id = COALESCE((SELECT kn_pinned_tenant()), current_setting(…)::uuid)` meets the query's
  own `tenant_id = $1` in an equivalence class and becomes a one-time filter. With any restrictive
  second policy (even `org_node_id IS NOT NULL`) it stays a per-row filter, so `current_setting()`
  runs once per row: a root count went from 26 ms to 210–250 ms in every form. Rewriting it as one
  init plan, `tenant_id = (SELECT COALESCE(kn_pinned_tenant(), current_setting(…)::uuid))`, makes
  every row compare with a parameter: root count 54 ms, root aggregate 101 ms (B 26 and 101).
- **C7 (new): `WITH CHECK` is the point probe (E1).** In the `IN` form it hashes the whole reach for
  every statement: an insert at root took 1.8 ms; with `EXISTS (… c.descendant_id = org_node_id)`
  it takes 0.1 ms (EXPLAIN ANALYZE, T-bal root). Re-timed (`results/round2-c7.md`, Q7 and Q8
  only): an insert at root p99 0.37 ms (B 0.54), and 17 of the 29 single-record cells pass (9
  before).

## Round 2: the matrix under B and P+A2 (§2.4)

E2 F1, C6, K = 2048: `results/round2.md`, `results/round2.json`, plans under
`results/plans/round2/`; Q7 and Q8 re-timed with C7 in `results/round2-c7.md` (its own baseline,
taken in the same run). P and P+A1 were not run in round 2 (round 1 shows P; time, below).

**79 of 107 cells meet their target.** The 28 misses:

| Group | Cells | Worst (p99, ms) | Cause | Fixed by |
|---|---|---|---|---|
| Single-record reads and writes (Q7, Q8) below the root | 12 | Q8 update at T-skew mid-heavy: 4.5, B 1.6 | A2 reads the reach in its own statement (one more round trip, ~0.25 ms at a leaf), then binds up to K ids for a one-row statement (T-bal mid: 1,111); above K (mid-heavy) the policy and A1 each hash the reach | C9 (round 3) |
| Lists, counts, aggregate and search over a reach above K that holds most of the tenant (T-skew mid-heavy: 6,000 nodes, 70 % of rows) | 5 | Q4 filtered: 448, B 38 | A2 falls back to A1, so the policy and the predicate each probe a 6,000-entry hash per row, without the indexes or plans the baseline uses | mostly C8 (round 3) |
| At root: counts, the aggregate, search, page 20 and Q3 | 7 | Q4 at T-bal root: 64, B 28 | the baseline counts from an index-only scan of `ix_orders_status`; the policy needs `org_node_id` from the heap; search and page 20 pay the same per row | C6, then C10 (round 3) |
| Page 20, and one filtered count, at a mid-size reach | 4 | T-skew mid-light page 20: 66, B 2.6 | plan choice for `OFFSET 950` with the bound array | partly C8 (round 3) |

Everything else meets its target, and most narrow reaches are far below the baseline: T-bal leaf Q1
~1 ms (P alone: 175 ms), T-bal mid count 16 ms (B 28), T-skew mid-light aggregate 9 ms (B 124).

## Round 3: the fixes, and the matrix again (§2.4)

E2, K = 2048, C6, C7 and C8–C10 below: `results/round2-r3.md`, `results/round2-r3.json`, plans
under `results/plans/round2-r3/`, log `results/round3.log`. The probes behind C8–C10 are
`results/round2-probe-*.md`, `results/round2-r3-f1.md` (C8 and C9 with F1) and
`results/round2-order-*.md` (B and F2 at root, in both orders).

- **C8 (new): collection statements are sent unnamed.** sqlx keeps prepared statements, and after
  five runs Postgres may settle on a generic plan, which cannot see the tenant, the node or the
  bound reach. Round 2's large-reach misses were that plan, not the closure table: T-skew
  mid-heavy filtered count, p50/p99 413/461 ms as prepared, 40/47 ms with custom plans (B 39/42).
  Lists, counts, aggregates and searches go unnamed (sqlx `persistent(false)`), so each is planned
  with its values; single-record statements stay prepared.
- **C9 (new): a by-id statement carries no app predicate.** The policy alone isolates it (R15) and
  the primary key picks the plan, so A2's reach lookup (one more round trip) and its bound array
  go: single-record cells 17 → 21 of 29 (`round2-probe-byid.md`).
- **C10 (new): the root binding takes a role the reach policy is not `TO`.** Allowed by Craig
  (2026-12-12, spec §5 Q4). At root
  F1's fast path returns before reading the reach, but the planner must still fetch `org_node_id`
  for every row, so a root count seq-scans instead of the baseline's index-only scan (2.3×). F2:
  `CREATE POLICY org_node_reach … AS RESTRICTIVE FOR ALL TO <app role> USING (<E2>) WITH CHECK
  (<E1>)`, with no fast path in the text, and kn-db's binding message adds `SET LOCAL ROLE
  <root role>` exactly when the node is the tenant's root. The root role has the app role's
  grants, no `BYPASSRLS`, and is not a member of the app role, so only `tenant_isolation` applies
  to it and the planner makes today's plans. Measured in one run, in both orders: root count 42.6
  vs B 41.8 ms, 43.1 vs 42.5 ms. It grants nothing F1 does not (F1 also shows the whole tenant
  when the bound node is the root); it moves that decision from the policy text to the role kn-db
  picks from the same value. It sets a role, which CLAUDE.md rule 4 allowed only for DDL; Craig allowed this second
  closed exception, which slice 03 writes into the rule. **The root role keeps the write check:** with no reach policy at
  all, the first F2 run let a root write name another tenant's node or no node (R5 and R9 failed,
  `results/correctness-f2.log` before the fix). Two write-only restrictive policies `TO` the root
  role, `FOR INSERT WITH CHECK (<E1>)` and `FOR UPDATE USING (true) WITH CHECK (<E1>)`, close it
  and never reach a SELECT's plan; R1–R16 then pass under F2 (`results/correctness-f2.log`), and
  root writes stay within target (`results/round2-r3-f2-writes.md`: insert p99 0.38 ms, B 0.47;
  update 0.71–0.91, B 0.60–0.67). Without C10 the 9 root cells of round 3's F1 run miss (root count
  2.3× before the vacuum fix below; not re-timed after it).
- **Method: every configuration starts after a `VACUUM`.** Q8's rolled-back writes leave dead
  tuples, which turn index-only scans into heap fetches for whatever runs next; B ran first, so
  rounds 2 and 3-F1 compared root counts with a fresher baseline. The bench now vacuums the
  tree-scoped tables before each configuration. Absolute times differ between runs (B's root count
  was 26–42 ms over the session); every comparison is within one run.

**98 of 107 cells meet their target** (the full run, `round2-r3.md`: 97; its root writes and counts
re-timed with the write checks, `round2-r3-f2-writes.md`, all pass). Every root cell is within
noise of B (count 26.1 vs 26.2 ms, aggregate p50 94.5 vs 103.7, search p50 2,282 vs 2,265). The 9
misses:

| Group | Cells | p99 (ms), B | Cause |
|---|---|---|---|
| T-skew mid-heavy: one depth-1 node whose 6,000-node subtree holds 70 % of the records | 6 | count 130, B 42; aggregate 180, B 124; get 0.88, B 0.32; insert 1.06, B 0.35; updates 2.4, B 0.6 | above K the reach is a subquery (A1): a count or aggregate filters 700,000 rows by node, which the baseline never reads; a single-record statement builds the 6,000-entry reach hash (~0.5 ms) per statement, twice for an update (the row lock and the update) |
| `OFFSET 950` at a reach of ~1 % of the rows (T-skew mid-light, leaf-max) | 2 | 59.5 and 11.1, B 3.1 | the planner walks the creation-order index and discards ~100,000 rows; the cursor page at the same points passes (≤ 3.2) |
| Update of the node at T-bal mid (1,111 nodes) | 1 | 1.28, target 1.17 | the reach hash, twice (p50 0.94, B 0.52) |

Mid-heavy's lists, cursor, filters, page 20 and searches pass; so does every cell at the other
seven reach points but the three above.

## Round 4: the binding, the K sweep and Q9 (§2.3, §2.4)

The final shape (E2, F2, C6–C10), `run.sh bench2`: `results/binding.md`, `results/ksweep.md`,
`results/q9.md`, log `results/bench2.log`.

- **The binding.** `begin_tenant`'s one message, 10,000 each, interleaved, through PgBouncer:
  tenant only (today) p50/p99 0.206/0.311 ms; with a non-root node 0.208/0.327; with the root node,
  taking the root role (C10), 0.211/0.325. The node and the role cost nothing measurable.
- **K = 2048 stands.** Below the reach sizes it serves, A2 falls back to the subquery and the plans
  go: K = 0 puts T-skew leaf-max's page 1 at 196 ms (B 0.8); K = 0 and 64 put T-bal mid's count
  (1,111 nodes) at 77–80 ms, against 15 ms at 2048. Above it, K = 10,000 binds mid-heavy's 6,000
  ids, and its lists miss (page 1 p99 7.0 ms, target 5.7; page 20 10.4, target 8.1) while its
  count and aggregate miss under every K (the accepted shape). Between 2048 and 10,000 nothing
  was measured; no reach point falls there.
- **Q9: node moves pass.** A 1,111-node subtree of T-bal moved 50 times between two depth-1
  parents: p50/p99 24/35 ms; T-skew's heaviest depth-2 subtree, 4,268 nodes: 74/90 ms (target
  p99 ≤ 250). No read or write waited for a move: a waiting statement would take the move's
  24–90 ms, and every reader's p99 outside mid-heavy is under 3.5 ms (record statements never take
  the tree lock, C3).
- **Q9's readers during moves.** Q1 and Q7 stay within round 3's targets at every point but
  mid-heavy. Q8's update misses by 0.17–0.26 ms at p99 at three points: T-bal leaf 1.40 (target
  1.14), T-bal mid 1.31 (1.14), T-skew root 1.34 (1.08); p50 0.65–1.00. Each move rewrites
  thousands of closure rows on the same small VM, and the update's write check probes that
  table. Mid-heavy misses as in round 3, more (Q7 1.81, Q8 4.47): the accepted shape.
- **Root cells vary between runs here.** In the K sweep, T-skew's root count missed at every K
  (p50 35.6 ms, B 29.0), a cell K cannot touch. The plan is the baseline's (index-only scan, the
  tenant check as a one-time filter), and the order test re-run straight after put F2 below B
  (`round2-k-order-*.md`: 34.7 vs 42.3 and 35.4 vs 43.0). On this laptop B's root count has
  ranged from 26 to 43 ms with one plan; root cells are judged by the order tests.

## The shape the slices build

- `tenant_isolation`: `tenant_id = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))` (C6).
- `org_node_reach`, restrictive, on every tree-scoped table:
  `USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant setting> AND c.ancestor_id = <node setting>))`
  `WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = <tenant setting> AND c.ancestor_id = <node setting> AND c.descendant_id = org_node_id))` (C7),
  `TO` the app role, with C10's root role (F2) carrying the two write-only checks (F1's fast path
  `(SELECT <node> = <tenant>) OR` in `USING` is the measured alternative, not chosen).
- The app predicate: none at root and none on a by-id statement (C9); otherwise A2 with K = 2048
  (`org_node_id = ANY($ids)`, the reach read in the transaction), above K the reach subquery (A1).
- Collection statements unnamed (C8).
- Node writes under one per-tenant advisory lock, a move capped by `quota.max-tree-depth`.

## Deviations from §2.3

- **Samples.** Each (configuration, query, reach point) takes 500 samples or stops after 15 s once
  it has 20 (`P9_CELL_SECS`, `P9_MIN_SAMPLES`); warm-ups are 20 or 10 s once 6 have run. Searches
  cost ~2 s at root (no GIN index, as kn-core's 0043), so their p99 rests on ~20 samples. The test
  cluster ends itself after 2 h, which a full 500-sample matrix of four configurations exceeds.
- **Round 2 ran B and P+A2 only**, the configuration §2.6 judges. P is characterised by round 1.
- **Q1's order is core's actual default**, `createdAt ASC, id ASC` (core-query `sql.rs`), not
  descending as §2.4 says.
- **Round 3 vacuums before each configuration** (above), which round 2 did not.
- Q6 times the search statement and the labels re-check together; Q8 times the row lock and the
  update together; history and outbox writes (the same in every configuration) are left out.

## Next

1. **Craig: Q9's update tails** (Round 4): accept Q8's p99 at +0.17–0.26 ms over target while
   moves run, as with the other residuals, or keep them open for slice 01 to re-measure.
2. For slices 01 and 03: the shape above, with K = 2048; the accepted costs (the large reach,
   `OFFSET` at a 1 % reach: kn-core could steer deep offsets to the cursor); the depth cap on
   moves; moves of a few thousand nodes take under 100 ms.
