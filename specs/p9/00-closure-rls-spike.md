# P9.00 — Spike: closure-table RLS for the org tree

> **Status:** ✅ Done (2026-12-12; #1018, #1019, #1020, #1021). [`RESULT.md`](https://github.com/kelta-io/kn-dev/blob/f59a0b2768d4be8c6c5d99651c9547eb2da51600/spikes/p9-00-closure-rls/RESULT.md):
> correctness green; 98 of 107 timing cells pass with C6–C10; Q9's moves take 35–90 ms; K = 2048.
> Craig decided Q1 and Q2 (2026-12-11) and Q3–Q5 (2026-12-12) (→ §5): **design call 1 stands, the
> closure table**, with its residual misses accepted as stated costs and C10's root role allowed. Blocking for Phase 9: its result decides design
> call 1 of [`README.md`](README.md) and fixes the policy text slices 01 and 03 build. Not a
> security slice by path: the spike's code lives under `spikes/` and ships in no binary. The
> slices that build on its result are security slices.
> **Repos:** kn-dev (`spikes/p9-00-closure-rls/`, `specs/p9/`) · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec
> workflow)
> **Reference:** none. Today's Kelta has no org tree. This is a measurement of a new design on
> Kelta Next's own storage shape (kn-db's `TenantTx`, the `tenant_isolation` policy, core's user
> tables).

## 1. Scope

Inventory rows: `core.tenancy.org-tree` (this spike turns nothing green; it decides how slice 01
builds the row).

Phase 9 confines a session to the **reach** of its active org node: that node and its subtree in
the tenant's org tree (terms as in [`README.md`](README.md) → Terms, decided by Craig on 2026-12-11;
"node" below always means an org node, and a session's node comes from its active assignment). Design
calls 1 and 2 put that confinement in Postgres. Records carry only `org_node_id`, ancestry lives in
a closure table, and every tree-scoped table gets a second RLS policy, `org_node_reach`, that
semi-joins the row's node against the closure rows of the active node. This spike answers two
questions before any Phase 9 code is written:

1. **Is it fast enough?** At 1M records, 10k nodes and depth 8, does a list, a count, an
   `_aggregate`, a search, a get and a write cost about what they cost today, at root, at a mid
   node and at a leaf (§2.4)?
2. **Is it correct?** Does a sibling subtree stay invisible, does an out-of-reach write fail, and
   do both still hold while nodes move concurrently (§2.5)? Does the app-level predicate (design
   call 3) isolate on its own when RLS is off?

The spike ends with `RESULT.md`: a verdict against the pass criterion (§2.6), the numbers, and the
exact SQL slices 01 and 03 adopt (the closure DDL, the policy text, the indexes, the root fast
path, the app predicate's form). If it fails, it names the fallback (§2.7) and measures it on the
same matrix. It moves no gate suite.

## 2. The spike

### 2.1 The schema under test

All of it is in the spike's own migration, on a database provisioned like kn-core's (the
`kn_platform` owner role, an app role without `BYPASSRLS`, collation `C`). Names follow kn-db's
schema conventions (spec p1/02), so slice 01 can keep them.

**The tree.** In `public`, beside `tenant`, because every tenant's policy reads it and a
`public` table carries one policy text for every tenant:

```sql
CREATE TABLE org_node (
    tenant_id  uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    id         uuid NOT NULL,
    parent_id  uuid,               -- NULL only on the root
    created_at timestamptz NOT NULL DEFAULT now(),
    updated_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (tenant_id, id),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES org_node (tenant_id, id),
    CHECK ((parent_id IS NULL) = (id = tenant_id))   -- the root's id is the tenant's id (C2)
);

CREATE TABLE org_node_closure (
    tenant_id     uuid     NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    ancestor_id   uuid     NOT NULL,
    descendant_id uuid     NOT NULL,
    depth         smallint NOT NULL CHECK (depth >= 0),  -- 0: the node itself
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id),
    FOREIGN KEY (tenant_id, ancestor_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, descendant_id) REFERENCES org_node (tenant_id, id)
);
-- A node's ancestors (moves, the oracle): descendant first.
CREATE INDEX ix_org_node_closure_descendant
    ON org_node_closure (tenant_id, descendant_id, depth);
```

Both tables have the forced `tenant_isolation` policy and nothing else. They are tenant-scoped,
not tree-scoped: the reach policy reads them, so they cannot be confined by it.

**The records.** One user table in the tenant's data schema (`t_<tenant hex>`), created with the
DDL kn-db renders today for `DdlOp::CreateTable` (`ddl::render`, read in place: the keys `pk_`,
`tk_`, `ck_…_tenant` and the creation-order index `co_<t>` on `(tenant_id, created_at, id)`),
`EnableRls` and `CreatePolicy`. Fields: `name text` (searchable, the display field), `status text`
(8 values), `amount numeric(12,2)` with `ix_<t>_amount`, `ix_<t>_status`. Then the tree's
additions, the shape slice 03 would add to every tree-scoped table:

```sql
ALTER TABLE <records> ADD COLUMN org_node_id uuid NOT NULL;
-- The node-order index: a reach of few nodes reads its rows in creation order (Q1, Q4).
CREATE INDEX no_<t> ON <records> (tenant_id, org_node_id, created_at, id);
```

`kn_data.search_document` is created as kn-core's migration 0043 has it, with
`ix_search_document_field`, and filled for `name`. A second copy, `search_document_node`, adds
`org_node_id` with the reach policy (§2.4, Q6 variant S2).

**The binding.** The spike's `begin_tenant` sends kn-db's one message plus the node, as design
call 2 says:

```sql
BEGIN; SELECT set_config('app.current_tenant_id', '<tenant>', true),
              set_config('app.current_org_node', '<node>', true),
              set_config('statement_timeout', '<ms>', true),
              set_config('idle_in_transaction_session_timeout', '<ms>', true)
```

Below, `<tenant>` stands for `NULLIF(current_setting('app.current_tenant_id', true), '')::uuid`
and `<node>` for `NULLIF(current_setting('app.current_org_node', true), '')::uuid`. An unset or
empty node is `NULL`, which matches no closure row, so a transaction without a node sees and
writes nothing tree-scoped (fail closed, like the tenant binding).

**The policy.** `org_node_reach` is `AS RESTRICTIVE` (C1): Postgres ORs permissive policies, so a
permissive second policy would widen `tenant_isolation`, not narrow it.

```sql
CREATE POLICY org_node_reach ON <table> AS RESTRICTIVE FOR ALL
    USING (<fast path> OR <reach>)
    WITH CHECK (<reach>);
```

The spike compares three forms of `<reach>` (all filtered by tenant first, so the closure's
primary key serves them):

| Form | `<reach>` |
|---|---|
| **E1** correlated `EXISTS` | `EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node> AND c.descendant_id = org_node_id)` |
| **E2** `IN`, a hashed subplan | `org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node>)` |
| **E3** an init-plan array | `org_node_id = ANY (ARRAY(SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node>))` |

and two forms of `<fast path>`:

| Form | `<fast path>` |
|---|---|
| **F0** none | `false` (the `OR` is dropped) |
| **F1** root by id | `(SELECT <node> = <tenant>)`: one init plan per statement, true exactly at root (C2), so no row reads the closure there |

The fast path is not an all-nodes bypass (design call 2): it is true only when the active node is
the tenant's root, whose reach is every node by definition. It applies to `USING` only.
`WITH CHECK` always probes the closure, so even at root a write naming a node that is not in the
tenant's tree is refused (R9). F1 and the closure path return the same rows at root as long as
every record's `org_node_id` names a node of its tenant (R10); slices 01 and 03 keep that without a
foreign key, which a user table cannot have to `public` (spec p2/12).

**The app predicate** (design call 3, `read_scope`). The spike renders it two ways, `AND`ed into
the statement's `WHERE` as core would:

| Form | Predicate |
|---|---|
| **A1** the same subquery | the chosen `<reach>` text, with the bound tenant and node instead of the settings |
| **A2** the reach as a bound array | at root, nothing; at a node whose subtree holds at most `K` nodes, `org_node_id = ANY($n::uuid[])` with the subtree's ids read from the closure in the same transaction; above `K`, A1. The spike picks `K` from the numbers. |

A2 is how a plan can see the reach's size: the policy's settings are read at execution, so the
planner never knows whether a statement runs at root or at a leaf, and a prepared statement's
generic plan is the same for both. A bound array is a parameter the planner can estimate (custom
plans, `plan_cache_mode` `auto`).

**Node writes.** Every write to the tree's structure (create, move, delete a node) takes one
per-tenant transaction advisory lock (a class of its own, keyed by `ddl_lock_key`'s folding of the
tenant id) before it reads the tree; readers and record writers take no lock (C3). A move of
subtree `S` from parent `P` to `Q`, in one transaction:

1. refuse when `Q` is in `S`'s subtree (a cycle);
2. delete the closure rows `(a, d)` where `d` is in `S`'s subtree and `a` is a strict ancestor of
   `S`;
3. insert `(a, d, depth(a→Q) + 1 + depth(S→d))` for every ancestor-or-self `a` of `Q` and every
   `d` in `S`'s subtree;
4. set `S.parent_id = Q`.

Records are never touched.

### 2.2 The data set

Generated by a seeded generator (the seed in `RESULT.md`), loaded with `COPY`, then
`VACUUM ANALYZE`.

| Tenant | Tree | Records |
|---|---|---|
| **T-bal** (balanced) | root, then branching 3 to depth 8: 9,841 nodes, topped up to 10,000 with leaves at depth 8 | 1,000,000: 95 % spread evenly over the leaves, 5 % over inner nodes |
| **T-skew** (skewed) | 10,000 nodes, max depth 8: one depth-1 node holds 60 % of the nodes; a single chain of depth 8; 30 % of inner nodes have one child; 20 % of nodes hold no record | 1,000,000 over nodes by a Zipf law (s = 1.1): the top node holds ~10 % of the records |
| **T-noise** | 1,000 nodes, depth 4 | 200,000 records in the same data schema shape, so tenant isolation has rows to exclude |

`search_document` holds one row per record's `name` (words from a fixed list, so a term's hit rate
is known). Created times span 2 years, so the creation order is not the insertion order.

**Reach points.** Fixed per tree and recorded in `RESULT.md` with their subtree size and record
count:

| Level | T-bal | T-skew |
|---|---|---|
| root | the root | the root |
| mid | a depth-2 node (~1,100 nodes, ~11 % of records) | **mid-heavy**: the 60 % depth-1 node; **mid-light**: a depth-3 node with ~1 % of records |
| leaf | a leaf with the median record count | the leaf with the most records, and a leaf with none |

### 2.3 How it is measured

- **The cluster.** The test cluster of `scripts/test-db.sh up`: rust-ci.yml's pinned
  `POSTGRES_IMAGE` (PostgreSQL 15) and PgBouncer in transaction mode. Statements go through
  PgBouncer with sqlx's statement cache on, as the platform runs them; the correctness cases (§2.5)
  run both direct and through PgBouncer. `RESULT.md` records the machine, Postgres' settings and
  the image digests.
- **The statements.** Each query's SQL is the statement kn-core renders today for the same request
  (captured from `core_query`'s rendering for the list, the count, the aggregate and the search),
  plus the app predicate (§2.1). The spike does not invent its own SQL shapes.
- **The configurations.**
  - **B**, the baseline: the same table and statements with no `org_node_reach` policy and no app
    predicate (today).
  - **P**, policy only: `org_node_reach` and no app predicate.
  - **P+A1**, **P+A2**: the policy and the app predicate, as production runs (design call 3).
  - **A-only**: `predicate_only_tx` (role `kn_platform`, RLS off) with A1 or A2. Correctness only
    (§2.5 R14); its latency is reported, not judged.
- **Two rounds.** Round 1 screens every `<reach>` × `<fast path>` form (E1–E3 × F0, F1) under P on
  T-bal for Q1, Q4 and Q5 at the three levels, and picks the form for round 2 (the fastest that
  meets §2.4 at root, mid and leaf; E2 or E3 on a tie, whichever plans more simply). Round 2 runs
  the whole matrix (every query, both trees, every reach point) with the chosen form under B, P,
  P+A1 and P+A2.
- **Timing.** One client. Per (configuration, query): 20 warm-up executions that mix the reach
  points (so prepared statements reach their generic plans, as in production), then 500 timed
  executions per reach point, interleaved in random order. Client-side round-trip time, p50 and
  p99. One `EXPLAIN (ANALYZE, BUFFERS)` per cell is saved under `results/plans/`.
- **The binding's cost.** `begin_tenant` with and without the node setting, 10,000 each: the
  added `set_config` must stay in the one message (kn-db's `begin_is_one_message`).

### 2.4 The queries and their targets

`B` is the baseline's number for the same query and the same percentile, in the same run. A
narrower reach must never cost much more than the whole tenant costs today.

| # | Query (one request each) | Root (F1) | Mid and leaf |
|---|---|---|---|
| Q1 | list, default order (`createdAt` desc, `id`), `page[size]=50`: page 1, page 20, and a cursor page (`page[after]`) after page 20 | p50 ≤ 1.1 × B + 0.2 ms; p99 ≤ 1.2 × B + 0.5 ms | p99 ≤ max(1.5 × B, B + 5 ms) |
| Q2 | list sorted by `-amount`, page 1 | same | same |
| Q3 | list filtered by `status eq` and `name icontains` (`LOWER(col) LIKE`: `LIKE` is not leakproof, so RLS evaluates it after the policy), page 1 | same | same |
| Q4 | the count of Q1 and of Q3 (`meta.page.total`) | same | p99 ≤ 1.25 × B |
| Q5 | `_aggregate`: `groupBy=status`, `sumOf=amount`, no filter | same | p99 ≤ 1.25 × B |
| Q6 | `_search`, two terms, page 1: **S1** today's shape (`search_document` rows, `record_id IN (<the filtered list>)`); **S2** `search_document_node` with its own reach policy | same | p99 ≤ max(1.5 × B, B + 5 ms) |
| Q7 | get by id: a record in reach, and one out of reach (zero rows) | p99 ≤ 1.2 × B + 0.2 ms | same as root |
| Q8 | writes: insert one record at the active node; update one record's `amount`; update one record's `org_node_id` to another node in reach | p99 ≤ B + 0.5 ms | p99 ≤ B + 0.5 ms |
| Q9 | node move (§2.1) of a 1,000-node subtree at depth 2 of T-bal, and of the heaviest depth-2 subtree of T-skew; no baseline | p99 ≤ 250 ms over 50 moves; concurrent Q1, Q7 and Q8 at other nodes stay within their own targets while moves run | — |

Q4 and Q5 at a narrower reach read fewer rows than at root, so they get the tighter bound; 25 % leaves room for a large reach above `K`, whose plan still scans the tenant and probes the closure per row. Every
cell holds under P+A2 for the result to pass. P and P+A1 are reported so slice 03 knows what the app
predicate buys. S1 and S2 are reported side by side; slice 05 takes the one that passes, S1 if both
do.

### 2.5 Correctness cases

Each case has an **oracle** computed outside the database: the harness keeps the parent pointers
and computes every node's subtree by walking them. The expected rows of a query at node `n` are the
rows whose node is in that subtree, filtered as the query says.

| # | Rule |
|---|---|
| R1 | **A sibling is never visible.** For 200 seeded pairs `(a, b)` of nodes of each tree where neither is an ancestor of the other, Q1–Q7 at `a` return exactly the oracle's rows for `a`, so none of `b`'s subtree; Q4 and Q5 equal the oracle's count and sums. Run under P, P+A1 and P+A2. |
| R2 | **An ancestor is not visible from below.** At a leaf, a record at its parent is absent from Q1, Q4, Q5, Q6 and Q7. |
| R3 | **Root sees the tenant.** At root, Q1–Q7 equal the oracle over the whole tenant, under F0 and F1 alike. |
| R4 | **An out-of-reach write is refused.** At `a`: an insert at a node of `b`'s subtree fails `42501` (new row violates row-level security policy); an update moving a record from `a`'s reach to `b`'s fails `42501`; an update and a delete of one of `b`'s records by id affect zero rows. |
| R5 | **Another tenant's node is refused.** An insert naming a T-noise node, at T-bal's root, fails `42501`; a node setting naming T-noise's node, with T-bal's tenant bound, sees zero records. |
| R6 | **No node, no rows.** With `app.current_org_node` unset or empty: zero rows on every read; every write fails `42501`. |
| R7 | **A move is atomic to readers.** During a move a reader's statement sees the closure entirely before or entirely after it: in a `begin_tenant_read` snapshot, the page and the count agree, and every row returned is in the reach computed from that snapshot's own parent pointers. |
| R8 | **Concurrent moves keep the closure exact.** Stress: 4 movers (random valid subtree, random valid new parent, cycles attempted and refused), 8 readers (random nodes, Q1 and Q4 under R7's check), 4 writers (inserts at random nodes, recording the node and their reach), for 10 minutes and at least 10,000 moves. After the run: the closure equals the transitive closure of the parent pointers, depths included; every node has its depth-0 row; there is no cycle; no reader saw a row outside its snapshot's reach. |
| R9 | **`WITH CHECK` has no fast path.** At root, an insert naming a node id that is not in the tenant's tree fails `42501`. |
| R10 | **The fast path equals the closure.** At root, F1 and F0 return identical rows for Q1–Q7 on both trees. |
| R11 | **A move against a write, both orders** (two sessions, explicit interleaving). A writer at `A` inserts at node `X` after a mover's commit took `X` out of `A`'s subtree: `42501`. The writer's insert commits first and the move after: the insert stands, and the record is at `X`, now outside `A`'s reach, which is the order "write, then move" (linearizable). |
| R12 | **A concurrent update re-checks reach.** T1 at `A` updates record `r` (in `A`'s reach) while T2, whose reach holds both, has moved `r` to a node outside `A`'s reach and committed first: after Postgres re-reads the row, T1's update affects zero rows. |
| R13 | **The binding ends with the transaction.** Through PgBouncer, a transaction after one that set the node, on the same server connection, without a node of its own, sees zero rows (R6), never the previous node's. |
| R14 | **The app predicate isolates alone.** Under `predicate_only_tx` (RLS off), R1, R2 and R4's reads give the oracle's rows with A1 and with A2. Negative control: with the app predicate left out, the same reads return rows of `b`'s subtree, which shows the predicate is what isolated. |
| R15 | **The policy isolates alone.** With RLS on and the app predicate deliberately widened to the whole tenant, R1 still holds: the policy is the backstop. |
| R16 | **The policy must be restrictive.** Negative control: the same policy created permissive lets `tenant_isolation`'s rows through (R1 fails), which is why C1 holds. |

### 2.6 The pass criterion

The spike **passes** when, on the reference run:

- every correctness case R1–R16 is green, direct and through PgBouncer;
- every round-2 cell of §2.4 meets its target under P+A2, on both trees and at every reach point;
- Q9 meets its target, and no node move blocks a record read or write.

Then design call 1 stands. `RESULT.md` gives slices 01 and 03:

- the closure DDL and its indexes, as built and measured;
- the chosen `<reach>` and `<fast path>` forms, and the policy text;
- the node-order index (`no_<t>`): kept on every tree-scoped table, or not needed;
- the app predicate's form and `K`;
- the search shape (S1 or S2);
- the move algorithm, its lock and its cost;
- anything learned that changes a design call, as a proposed change to `README.md`.

A target missed by a single cell whose plan shows the fix (an index, a predicate form) is fixed and
re-measured inside the spike, not reported as a failure.

### 2.7 The fallback

If the closure table fails the criterion and no fix inside the spike closes it, the spike measures
the fallback on the same matrix and correctness cases:

- **An `ltree` path on each record.** Each node gets a tenant-local integer `path_key` (a sequence
  per tenant), and a node's path is its ancestors' keys from the root (`1.17.302`). Every
  tree-scoped table carries `org_path ltree NOT NULL` beside `org_node_id`, with a GiST index
  `(org_path)`.
- `org_node_reach`: `USING (org_path <@ (SELECT path FROM public.org_node WHERE tenant_id = <tenant>
  AND id = <node>))`, one init plan; the same expression for `WITH CHECK`, which must also check
  the row's `org_path` equals its `org_node_id`'s path.
- **A node move rewrites the records** of the moved subtree in every tree-scoped table, in batches
  by a job, with the subtree's writes refused while it runs. Q9 then reports records per second
  and how long a subtree of 10 % of the records stays read-only.

If the fallback passes, `RESULT.md` says so, and design call 1 changes to it in `README.md`, with
the move cost as a stated limit. If neither passes, `RESULT.md` gives the largest tree (nodes and
depth) at which the closure table passes, for §5 Q2.

### 2.8 Where the code lives, and that it is throwaway

- **`spikes/p9-00-closure-rls/`** in kn-dev, as Phase 0's spikes were (`specs/p0/README.md`): a
  cargo workspace of its own (its own `[workspace]`, `Cargo.lock`, the root
  `rust-toolchain.toml`), not a member of the root workspace. It may depend on kn-sdk-rust crates
  by path to read them (kn-db's DDL rendering, `testing`), and changes none of them.
- `run.sh` reproduces everything from a clean checkout: `scripts/test-db.sh up`, the load, both
  rounds, the correctness cases, `test-db.sh down`. `results/` holds the summary tables and the
  saved plans, not raw samples.
- `RESULT.md`: the verdict, the tables of §2.4 filled in, the correctness results, the chosen SQL,
  and the reproduction command.
- `spikes/**` is in `monorepo/affects.toml`'s `[nothing]`: CI runs only Guards on it, and no
  platform crate, image or test depends on it.
- **It is throwaway.** No code moves from the spike into kn-db or kn-core: slices 01 and 03 write
  their own from their specs, citing `RESULT.md` for the SQL and the numbers. The folder is
  deleted in slice 03's PR; git history keeps it.
- Timing runs use one client, and the correctness stress caps itself at 16 connections. Cargo
  runs at `-j 2` locally.

## 3. Deliberate changes

No reference: these are the extractor's design calls on top of `README.md`'s, for slices 01 and 03
to inherit if the spike confirms them.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `org_node_reach` is `AS RESTRICTIVE`. kn-db's `check_catalog` convention 4 ("one policy form") becomes "`tenant_isolation`, plus `org_node_reach` restrictive on a tree-scoped table" in slice 03. | no | Postgres combines permissive policies with `OR`. A permissive second policy would admit every row `tenant_isolation` admits (R16). |
| C2 | The root node's id is the tenant's id. | no (a node id is opaque) | The fast path is then a comparison of the two settings, one init plan per statement, with no lookup. Slice 01 inherits it with the root node at provisioning. |
| C3 | The closure and the node table live in `public`, tenant-scoped, and every node-structure write holds one per-tenant advisory lock. | no | One policy text for every tenant, with no per-schema copy. Node writes are rare, and serializing them is the simplest way to rule out a cycle or a stale closure from two concurrent moves (R8). Readers and record writers never take it. |
| C4 | `WITH CHECK` has no fast path. | yes: a write naming a node outside the tenant's tree is refused even at root | The fast path is about reads. A write must name a real node, and the probe is one index lookup per written row. |
| C5 | The app predicate binds small reaches as a node array (A2). | no | The policy's settings are invisible to the planner, so its plan cannot depend on the reach's size. A bound array lets a leaf's list use the node-order index while root's keeps the creation-order index. The spike measures whether this is needed. |

## 4. Not in this spike

| What | Why | Where instead |
|---|---|---|
| Node types, node status, quotas on node count and depth | Model, not cost | slice 01 |
| Assignments, tokens, the session's node | The spike binds the node directly | slice 02 |
| `TenantTx`'s node scope in kn-db, the catalog check, `read_scope` | Production code, written from the result | slice 03 |
| Pinned tenant logins (`kn_pinned_tenant()`, spec p8/01) and their node | Their binding is slice 03's | slice 03 |
| Per-node unique keys, and what a unique violation reveals across nodes | A uniqueness question, not a reach cost | slice 03 (`perNode`) |
| `include`, metrics, realtime, record history, exports | Each reads through the same scope as Q1 and Q7 | slices 05 and 06 |
| `treeReads: down-and-up` | A second read form, built only if slice 03 keeps it; it adds the ancestors' closure rows, cheap by the same index | slice 03 |
| A production-clone data shape | There is no production tree yet | — |

## 5. Open questions

For Craig. Each with the extractor's recommendation. Phase 9's own questions (naming, the
lockbox, adding an existing email) are decided (README → Decisions) and are not repeated here.

- **Q1. How much slower may a customer's view be than the provider's?** ✅ Decided as recommended
  (Craig, 2026-12-11): §2.4's targets are the bar. The targets in §2.4 allow
  a non-root reach up to 1.5 × today's latency, or today's plus 5 ms, for lists and searches, and
  1.25 × today's for counts and aggregates. *Recommendation:* accept these. A
  narrower reach reads fewer rows, so a larger premium would mean the design is wrong, not that
  the bar is too high.
- **Q2. If neither the closure table nor `ltree` passes at 10k nodes and depth 8, cap the tree or
  change the model?** ✅ Decided as recommended (Craig, 2026-12-11): cap the tree. *Recommendation:* cap it. Keep Craig's model and set the defaults of
  `quota.max-org-nodes` and `quota.max-tree-depth` (slice 01) at the largest size that passes. A
  provider that needs more asks, and that becomes a measured raise rather than a redesign.
- **Q3. The closure table misses 9 of 107 cells (`RESULT.md` → Round 3): accept them, or measure
  the `ltree` fallback?** ✅ Decided (Craig, 2026-12-12): accept them as stated costs. Design call 1
  stands; the fallback (§2.7) is not measured, and Q2's cap does not apply. The accepted costs: a
  non-root reach holding most of the tenant counts at ~3× B and its single-record statements add
  0.5–1.6 ms; `OFFSET` page 20 at a ~1 % reach (the cursor page passes); one update p99 at an
  11 % reach.
- **Q4. May kn-db's binding take a root role (C10)?** ✅ Decided as recommended (Craig,
  2026-12-12): allow it. A root binding takes a role the reach
  policy is not `TO`, so root reads get today's plans; without it root counts and aggregates run
  at ~1.2–2.3× B (F1). It grants nothing F1 does not, but it sets a role, which CLAUDE.md rule 4
  forbids outside DDL. *Recommendation:* allow it, as a second closed exception beside the DDL
  session: kn-db picks the role from the node binding in the same message, and the root role keeps
  write-only checks (`RESULT.md` → C10). Slices 01 and 03 need the answer.
- **Q5. While node moves run, Q8's update p99 goes 0.17–0.26 ms over its target at three reach
  points (`RESULT.md` → Round 4): accept, or leave for slice 01?** ✅ Decided (Craig, 2026-12-12):
  accept them as stated costs, as Q3's.

## 6. Test map

All of these are tests in the spike (`spikes/p9-00-closure-rls/`), run by `run.sh`. None is a
platform test: the slices that build the result carry their own (slice 03's test map repeats
R1–R16 against kn-db and core).

| Rule | Test | Where |
|---|---|---|
| R1 | `correctness::sibling_never_visible` | spike |
| R2 | `correctness::ancestor_not_visible_from_below` | spike |
| R3 | `correctness::root_sees_the_tenant` | spike |
| R4 | `correctness::out_of_reach_write_refused` | spike |
| R5 | `correctness::other_tenant_node_refused` | spike |
| R6 | `correctness::no_node_no_rows` | spike |
| R7 | `moves::move_is_atomic_to_readers` | spike |
| R8 | `moves::stress_keeps_closure_exact` (`#[ignore]`, run by `run.sh`) | spike |
| R9 | `correctness::with_check_has_no_fast_path` | spike |
| R10 | `correctness::fast_path_equals_closure` | spike |
| R11 | `moves::move_against_write_both_orders` | spike |
| R12 | `moves::concurrent_update_rechecks_reach` | spike |
| R13 | `pgbouncer::binding_ends_with_the_transaction` | spike |
| R14 | `correctness::app_predicate_isolates_alone` (with its negative control) | spike |
| R15 | `correctness::policy_isolates_alone` | spike |
| R16 | `correctness::permissive_policy_leaks` (negative control) | spike |
| §2.4 Q1–Q9 | `bench` binary, rounds 1 and 2, written to `results/` | spike |
| C1–C5 | confirmed or changed in `RESULT.md`; built and tested by slices 01 and 03 | spike |

## 7. Contracts touched

None. The spike changes no `kn-protocol` file.

## 8. Docs to update

- `spikes/p9-00-closure-rls/RESULT.md` (new): the verdict and everything §2.6 lists.
- [`README.md`](README.md): the slice 00 row (✅ with the result and its link), design call 1 (the
  closure table confirmed, or the fallback), design call 2 (C1–C5 as `RESULT.md` confirms them),
  and the Status line.
- This spec's status line.
- No inventory row turns green: `core.tenancy.org-tree` stays `planned` until slice 01.
