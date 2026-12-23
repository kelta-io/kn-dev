# P9.01 — Org tree model

> **Status:** ✅ Built ([#1026](https://github.com/kelta-io/kn-dev/pull/1026), implementer, 2026-12-12; Craig reviews it, CLAUDE.md rule 10).
> Every rule of the test map has a passing test, `acceptance/org-tree` passes 24 of 24 twice on a
> local all-in-one test stack, and the gaps the build found are settled in §6 → What the build
> settled. Spec: Craig approved the draft ([#1022](https://github.com/kelta-io/kn-dev/pull/1022),
> extractor, 2026-12-12) and decided §5 Q1–Q3 as recommended; the reviewer bot's findings are
> answered in §9. **Security slice** (§8 lists the new security paths).
> **Repos:** kn-core, kn-sdk-rust (kn-db), kn-protocol; one migration each in kn-identity,
> kn-notify and kn-files and one DB test in kn-dev's `kn/` (C6 only, §3); tests in kn-dev
> `acceptance/org-tree/` · **Extractor
> session:** the session that adds this file, not the one that built slice 00 · **Implementer
> session:** a different session (CLAUDE.md → Spec workflow)
> **Reference:** none for the tree. Today's Kelta has no org tree ([`README.md`](README.md)). The
> slice reads today's Kelta only for the jobs next to it: the quotas as settings (spec p2/06),
> hierarchical self lookups (spec p2/42), the tenant's provisioning (spec p1/06). The SQL and the
> numbers come from slice 00's result,
> [`spikes/p9-00-closure-rls/RESULT.md`](https://github.com/kelta-io/kn-dev/blob/f59a0b2768d4be8c6c5d99651c9547eb2da51600/spikes/p9-00-closure-rls/RESULT.md) ("the
> result" below), and the spike's spec, [`00-closure-rls-spike.md`](00-closure-rls-spike.md)
> ("spec 00").

Terms are the README's (→ Terms): provider, org tree, org node ("node"), assignment, reach. "Under
the lock" means while the transaction holds the tenant's tree lock (C3). C1–C13 are this spec's
changes (§3); the result's own C6–C10 are always called "the result's".

## 1. Scope

Inventory row: `core.tenancy.org-tree` (turns green when this slice is built).

Every tenant gets an org tree: a root node created with the tenant, whose id is the tenant's id,
and below it any tree of typed nodes the provider builds. This slice builds the tree as data and
keeps its ancestry exact:

- the `org-node-types` config type (name, allowed parent types), with a packaged `root` type;
- the `org-nodes` system collection, stored in `public.org_node`;
- the closure table `public.org_node_closure`, maintained in the node write's own transaction;
- the root node at provisioning, and a migrate step that gives every existing tenant its root;
- creating, moving, retyping, suspending and deleting a node, every structural write under one
  per-tenant advisory lock, cycles refused and the depth cap checked under it;
- the quotas `quota.max-org-nodes` and `quota.max-tree-depth`;
- `tenant_isolation` rewritten as one init plan (the result's C6), platform-wide, so that slice 03
  only adds the second policy.

It confines nothing yet. No record carries a node, no session has one, and no read or write is
limited to a reach: those are slices 02 and 03. Until slice 03 a node is a label with ancestry.
What this slice must get right is the ancestry itself, since slice 03's `org_node_reach` policy
trusts the closure table as the one source of who sees what.

Black-box cases go in the new suite `acceptance/org-tree/` (README → Definition of done), every
case `forSlice('p9/01')`. They move no gate list: Phase 9's gate is slice 14.

## 2. Behavior

Phase 9 has no reference, so "Reference" names where each rule comes from: the README's design
calls, spec 00 and the result, or an adjacent Kelta Next spec whose job it extends.

### The node types

`org-node-types` is a config type (`kind: config`, so it travels in the config tree, exports,
plans and bundles, and its writes broadcast `ConfigChanged`). Fields: `name` (the natural key,
`^[a-z][a-z0-9-]{0,62}$`, immutable), `displayName` (1–100), `description` (≤ 500) and
`allowedParents`, a JSON array of type names (kn-protocol `org-node-type-parents.v1`, each item an
`x-kn-ref` by key to `org-node-types`, so the config graph sees the edges and guard G2 keeps a type
another type names). Core's package seeds one row, `root`.

| # | Rule | Reference |
|---|---|---|
| R1 | Core's package holds the type `root` (`allowedParents` `[]`), installed in every tenant with the core package. Only the root node has it. | C1, design call 13 |
| R2 | `allowedParents` lists 1–50 distinct names of existing types; `root`'s list is empty. An unknown name answers `400` constraint `reference` at `/data/attributes/allowedParents/<i>` (G1); a repeated name `400` `uniqueItems` at `/data/attributes/allowedParents/<i>` of its second occurrence; an empty list on any other type `400` `minItems` at `/data/attributes/allowedParents`; a non-empty list on `root` `400` `rootTypeHasNoParents` at the same pointer. A type may list itself (a department under a department). | design call 13 (the provider's data) |
| R3 | A type cannot be deleted while a node has it: `409 IN_USE` (spec p2/08 G2), `meta.dependants` naming the nodes as `{type: "org-nodes", key: <id>, path: "/nodeType"}`. A type another type lists is kept the same way. Where G2 does not see a data collection's reference, an `org-node-types` delete guard gives the same answer. Behind both, `org_node.node_type` is a foreign key to `org_node_type (tenant_id, name)` (→ The shape), so a writer that skips the hooks (the package loader, a converter) cannot leave a node with a type that does not exist. | spec p2/08 G2 |
| R4 | A change to `allowedParents` judges only later node writes. Nodes already placed stay where they are, as a lowered quota removes nothing (spec p2/06 R15). | — |
| R5 | Writes need `MANAGE_ORG_TREE` (new, §3 C9). Every user with `API_ACCESS` reads the types. An agent writes a type only through a plan a person approves (C10). | spec p2/41 (setup grade) |

### The nodes

`org-nodes` is a system collection of `kind: data` (C4), table `org_node`. Attributes: `name`
(required, 1–200, the display field), `description` (≤ 500), `nodeType` (required, a by-key
reference to `org-node-types`), `status` (`ACTIVE` or `SUSPENDED`, default `ACTIVE`) and
`externalKey` (optional, 1–200, unique in the tenant). Relationship: `parent` (a `LOOKUP` to
`org-nodes`, `hierarchical: true`, spec p2/42). Plus the four audit fields every system
collection has.

| # | Rule | Reference |
|---|---|---|
| R6 | **Every tenant that is not `DECOMMISSIONED` has exactly one root.** Its id is the tenant's id, its `parent` is null, its `nodeType` is `root`. Every other node has a non-null `parent` in the same tenant. The table enforces both (`CHECK ((parent_id IS NULL) = (id = tenant_id))` and the composite foreign key, → The shape). | design call 1, C2 of spec 00 |
| R7 | **Provisioning creates the root** in the provisioning transaction, after the core package install (which brings the `root` type): `name` the tenant's `name`, `status` `ACTIVE`, and its closure row `(root, root, 0)`. The one writer of a root is `core_org_tree::create_root(tx: &mut PlatformTx, tenant, name)`: one `INSERT` of the row and one of `(root, root, 0)`, outside the pipeline, plus the audit event `org-node.created` (R22). It writes no record event, since record events come only from the pipeline (kn-core `CLAUDE.md` → Events), and it runs no quota stage. It takes no tree lock: no node write can succeed in a tenant with no root, because every create names an existing parent (R10). No pipeline write creates a root: the `org-nodes` hooks refuse `nodeType` `root` and a null `parent` for every actor, `Actor::Platform` included, so a migrate step, a package install or a converter cannot write one either. A sandbox tenant (spec p6/03) gets its own root the same way; nodes are data, so a sandbox copy never copies the parent's nodes. | spec p1/06, p6/03 |
| R8 | **Every existing tenant gets its root** from the migrate step `create-org-tree-roots`: one `PlatformTx` per tenant, through `create_root`, idempotent (a tenant that has a root is skipped). Like spec p1/03 Q21's per-tenant step, it skips `DECOMMISSIONED` tenants, which serve nothing. | kn-core `CLAUDE.md` (post-migrate steps), spec p1/03 Q21 |
| R9 | **The root is fixed.** A write that would delete it, set its `parent`, change its `nodeType` or set its `status` to `SUSPENDED` answers `409 ORG_NODE_ROOT` and changes nothing. Its `name`, `description` and `externalKey` may change. `ORG_NODE_ROOT` comes before every other error of the write. On a `PATCH`, the check is the first `org-nodes` normalize hook (stage 6, which sees the body and the stored row), so it answers before stage 7's `HIERARCHY_CYCLE`: every node is the root's descendant, so any move of the root is also a cycle. On a `DELETE`, the check is the first `org-nodes` delete guard, before `ORG_NODE_HAS_CHILDREN`. | design call 2 (root reach is the tenant's) |
| R10 | **Create.** For every actor, `Actor::Platform` included (R7): `parent` is required (`400` `required` at `/data/relationships/parent`); it names a node of the tenant (else `400` `reference`). `nodeType` is not `root` (`400` `rootTypeReserved` at `/data/attributes/nodeType`), and the parent's type is in the node type's `allowedParents` (`400` `parentTypeNotAllowed` at `/data/relationships/parent`, `meta.parentType`). The new node's depth is the parent's plus one, at most `quota.max-tree-depth` (R16). The count is within `quota.max-org-nodes` (R15). `name` need not be unique, even among siblings (§5 Q3). Then the node and its closure rows are written: `(n, n, 0)`, and `(a, n, d + 1)` for every row `(a, parent, d)`. | design call 1 |
| R11 | **Move** is a `PATCH` that changes `parent`. A `PATCH` that sets `parent` to null on a node that is not the root answers `400` `required` at `/data/relationships/parent` (on the root, R9). The new parent is a node of the tenant (else `400` `reference`, as R10). It is not the node itself or one of its descendants: `422 HIERARCHY_CYCLE` at `/data/relationships/parent` (spec p2/42's code). The new parent's type is in the node's type's `allowedParents` (`400` `parentTypeNotAllowed`). The deepest node of the moved subtree ends at most `quota.max-tree-depth` deep (`409 QUOTA_EXCEEDED`, R16). Then the closure is rewritten as the result's move algorithm (C7) and the node's `parent_id` is set. No other row changes: not the descendants' rows, and never a record. | design call 1, result → Q9 |
| R12 | **Retype** is a `PATCH` that changes `nodeType`: the new type is not `root`, its `allowedParents` holds the parent's type (`400` `parentTypeNotAllowed` at `/data/attributes/nodeType`, or at `/data/relationships/parent` when the same `PATCH` moves the node), and every child's type lists the new type (`400` `childTypeNotAllowed` at `/data/attributes/nodeType`, `meta.child` the first child's id in id order). A move and a retype in one `PATCH` are judged together, on the new parent. | design call 13 |
| R13 | **Delete** removes a leaf only: a node with a child answers `409 ORG_NODE_HAS_CHILDREN` (`meta.children`, the count). The node's closure rows go in the same transaction. Slice 02 adds the guard for a node an assignment names, slice 03 for a node a record names; slice 12 builds the subtree purge. | slices 02, 03, 12 |
| R14 | **Status.** `SUSPENDED` and back to `ACTIVE` are plain `PATCH`es of `status`. A node is **effectively suspended** when it or an ancestor is `SUSPENDED`: one probe of its ancestors through the descendant index, `EXISTS (SELECT 1 FROM org_node_closure c JOIN org_node s ON s.tenant_id = c.tenant_id AND s.id = c.ancestor_id WHERE c.tenant_id = $1 AND c.descendant_id = $2 AND s.status = 'SUSPENDED')`. This slice records the status and defines that predicate (`core_org_tree::effectively_suspended`); what a suspension does is slice 02's (sign-in and token revocation) and slice 12's (subtree suspend). Creating or moving a node under a suspended node is allowed. | slices 02, 12 |
| R15 | **`quota.max-org-nodes`** counts every `org-nodes` row of the tenant, the root included, through spec p2/06's quota stage (8b) on create: at the limit, `409 QUOTA_EXCEEDED`, `meta.quota` `quota.max-org-nodes`, `meta.limit`, `meta.used`. The root is written by `create_root`, outside the pipeline and its quota stage (R7), so a limit of 0 still leaves the root. Lowering the limit below the count removes nothing. | spec p2/06 R8, R15 |
| R16 | **`quota.max-tree-depth`** bounds the depth of every node (the root is depth 0). A create or move that would put a node deeper answers `409 QUOTA_EXCEEDED`, `meta.quota` `quota.max-tree-depth`, `meta.limit`, `meta.used` the depth the write would make, checked under the lock. A move is judged by the deepest node of the moved subtree, not by the moved node alone (C7). Lowering it below the deepest node removes and moves nothing; only writes that would go deeper are refused. | result → R8 (the cap on moves) |
| R17 | **One lock per tenant tree.** Every write of an `org-nodes` row takes the tenant's tree lock (C3) before it locks or reads any node row, and holds it to commit. The hooks that take it: an `org-nodes` pre-lock hook on update and delete (the pipeline runs it before the row's own `FOR UPDATE`), and the first `org-nodes` defaults hook on create (stage 6, before stage 7, stage 8b's quota lock and the insert). Node writes read the `org-node-types` rows they judge `FOR SHARE` under the tree lock, so a type cannot change under them. Type writes take no tree lock: the foreign key and the delete guard keep a used type (R3), and a narrowed type judges only later writes (R4). Record reads and record writes never take the tree lock, nor does any reader of the closure. A wait longer than `org-tree.lock-timeout-ms` answers `503 DATABASE_BUSY` with `Retry-After` and writes nothing. | result → C3, Q9 |
| R18 | **The closure is exact.** After every committed node write, the closure equals the transitive closure of the `parent` pointers, depths included: every node has its depth-0 row, and there is no cycle. This holds under concurrent creates, moves, retypes, renames and deletes made through the pipeline with its bound hooks, which is where the lock and the checks live (R9, R17). | spec 00 R8 |
| R19 | **A move is atomic to readers.** A statement in another transaction sees the closure entirely before or entirely after a move, never a mix. | spec 00 R7 |
| R20 | **Writes need `MANAGE_ORG_TREE`;** reads need `MANAGE_ORG_TREE` or `VIEW_SETUP`. A caller without it: `403 FORBIDDEN` on a write, and the read refusal of spec p1/08 on a read. Slice 07 widens both to a node admin's reach. | design call 9 (until slice 07) |
| R21 | **Tenant isolation.** A node of tenant B is `404` to tenant A by id: a read, a `PATCH` or a `DELETE` of it, which changes nothing. As a `parent`, on a create or a move, it is an unknown reference (`400` `reference`, R10, R11). Tenant A's closure holds no row of tenant B. | CLAUDE.md rule 4 |
| R22 | **Events.** Every pipeline write of a node emits its record event (every kind does, spec p1/03; `create_root` emits none, R7). In the write's transaction, every node write also emits one security audit event (spec p2/11) per facet it changes: `org-node.created`, `org-node.moved` (old parent, new parent, the moved subtree's node count), `org-node.retyped`, `org-node.status-changed`, `org-node.updated` (`meta.fields`: which of `name`, `description` and `externalKey` changed, never their values), `org-node.deleted`. A `PATCH` that moves and retypes emits `moved` and `retyped`. They name ids and field names, never a node's `name` or `externalKey` (provider data). | spec p2/11 |
| R23 | **The quotas are settings.** Both are seeded definitions of core (owner `core`, category `quota`, exposure `admin`, `protected: true`, scopes P T N) and appear in `GET /api/admin/settings?filter[category][eq]=quota`. `quota.max-org-nodes` has the `count` counter and `meta.usage`, schema `{"type": "integer", "minimum": 0, "maximum": 30000}`: platform administrators may set a tenant override up to 30,000. The original tier defaults in §5 Q1 are retained. `quota.max-tree-depth` has no counter and no `meta.usage`, as the guest budgets (spec p2/25). Defaults: §5 Q1. | spec p2/06 |

### The shape (from the result)

The DDL, as the result built and measured it, with `org_node` in the shape of every system
collection table (`docs/schema.md`: `id` the primary key, `UNIQUE (tenant_id, id)` for the
composite foreign keys, the audit columns, the creation-order index) and one index the spike did
not need (the children of a node, for R12 and R13). `org_node_type` is the table of the config
type `org-node-types`, in the shape of every config type table (`ui_hierarchy`, migration `0115`).
`org_node_closure` is exactly the result's.
Both tables are tenant-scoped, not tree-scoped: the reach policy reads them, so it cannot confine
them (spec 00 §2.1).

```sql
CREATE TABLE org_node_type (
    id              uuid PRIMARY KEY,
    tenant_id       uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    name            text NOT NULL CHECK (name ~ '^[a-z][a-z0-9-]{0,62}$'),
    display_name    text NOT NULL CHECK (char_length(display_name) BETWEEN 1 AND 100),
    description     text CHECK (char_length(description) <= 500),
    allowed_parents jsonb NOT NULL,             -- org-node-type-parents.v1
    created_at      timestamptz NOT NULL DEFAULT now(),
    created_by      uuid,
    updated_at      timestamptz NOT NULL DEFAULT now(),
    updated_by      uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, name)
);

CREATE TABLE org_node (
    id           uuid PRIMARY KEY,             -- UUIDv7; the root's is the tenant's id
    tenant_id    uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    parent_id    uuid,                         -- NULL only on the root
    name         text NOT NULL CHECK (char_length(name) BETWEEN 1 AND 200),
    description  text CHECK (char_length(description) <= 500),
    node_type    text NOT NULL,                -- an org-node-types name, by key
    status       text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED')),
    external_key text CHECK (char_length(external_key) BETWEEN 1 AND 200),
    created_at   timestamptz NOT NULL DEFAULT now(),
    created_by   uuid,
    updated_at   timestamptz NOT NULL DEFAULT now(),
    updated_by   uuid,
    UNIQUE (tenant_id, id),
    FOREIGN KEY (tenant_id, parent_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, node_type) REFERENCES org_node_type (tenant_id, name),   -- R3
    CHECK ((parent_id IS NULL) = (id = tenant_id)),           -- the root's id is the tenant's (R6)
    CHECK ((id = tenant_id) = (node_type = 'root'))           -- only the root is root (R1, R10)
);
CREATE INDEX org_node_created ON org_node (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_node_parent ON org_node (tenant_id, parent_id);
CREATE UNIQUE INDEX org_node_tenant_id_external_key_key ON org_node (tenant_id, external_key)
    WHERE external_key IS NOT NULL;

CREATE TABLE org_node_closure (
    tenant_id     uuid     NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    ancestor_id   uuid     NOT NULL,
    descendant_id uuid     NOT NULL,
    depth         smallint NOT NULL CHECK (depth >= 0),  -- 0: the node itself
    PRIMARY KEY (tenant_id, ancestor_id, descendant_id),
    FOREIGN KEY (tenant_id, ancestor_id) REFERENCES org_node (tenant_id, id),
    FOREIGN KEY (tenant_id, descendant_id) REFERENCES org_node (tenant_id, id)
);
-- A node's ancestors (moves, the depth check, effectively suspended): descendant first.
CREATE INDEX ix_org_node_closure_descendant
    ON org_node_closure (tenant_id, descendant_id, depth);
```

Each gets RLS enabled and forced and the one `tenant_isolation` policy, in C6's form. Where
`docs/schema.md` and the block above differ on a convention column or index name,
`docs/schema.md` wins; the closure's key, its index, the foreign keys and the two `CHECK`s do not
change. `org_node_closure` has no `created_at`: a closure row's creation time means nothing (a
move deletes and rewrites rows), and the result measured the table without one. kn-core's catalog
test names the exception (`kn_db::testing::Exception::new("org_node_closure",
Convention::Types, "a closure row: no creation time, as measured (spec p9/01)")`), and the same
way for any other convention `check_catalog` names for it. The
closure's primary key serves the reach policy slice 03 adds (`ancestor_id = <node>` is a prefix
scan after `tenant_id`); the descendant index serves every ancestor read.

## 3. Deliberate changes

No reference: these are the extractor's design calls on top of the README's and the result's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The root has a type, `root`, seeded by core's package.** `allowedParents` names `root` to allow a type directly under the root; no other node takes it. | yes (`nodeType` `root`) | The rule "which type may sit under which" then has one form for every edge, the root's included, and needs no flag such as `underRoot`. |
| C2 | **The root node's id is the tenant's id** (spec 00 C2, carried over), enforced by the table's `CHECK`. | yes (the root's id) | Slice 03's binding decides "root" from the node alone, and the result's C10 root role keys on it (design call 2). A sentinel lookup would be one more read per binding. |
| C3 | **One tree lock per tenant**: kn-db gains `TenantTx::lock_org_tree(timeout: Duration)`, `pg_advisory_xact_lock(ORG_TREE_LOCK_CLASS, ddl_lock_key(tenant))`, with `ORG_TREE_LOCK_CLASS = 0x6B6E_6F74` ("knot"), a class of its own. The class and the method live in `kn-db/src/org_tree.rs`, as `ddl.rs` holds its own classes. Like `TenantTx::ddl(lock_timeout)` and `lock_row_within`, the method sets `lock_timeout` for the acquisition, capped by what the transaction's deadline leaves, and then restores it. A `TenantTx` has no `lock_timeout` of its own: without this, a waiter would run into the 30 s `statement_timeout` and answer `QUERY_TIMEOUT`. The wait is the seeded setting `org-tree.lock-timeout-ms` (scope P, owner `core`, default 2000, schema integer 100–30000); past it, `55P03` is `DbError::LockTimeout`, `503 DATABASE_BUSY`. kn-db's lock API is the one way core takes it, so the class and the key are written once. Spec p2/20's universal order places it after the metadata fence, `LAST_ADMIN` and the DDL lock, and before spec p2/06's quota lock (stage 8b) and every row lock: R17's pre-lock and defaults hooks take it before any of those. | no | Node writes are rare, and serializing them is the simplest way to rule out a cycle or a stale closure from two concurrent moves (spec 00 R8: 38,221 moves under contention, closure exact). Readers and record writers never wait on it (result → Q9: no read or write waited for a move). Only node writes take it, as in spec 00 §2.1, so a config apply that changes a type never holds it (R17). |
| C4 | **`org-nodes` is `kind: data`, not config.** It is in no config tree, export, plan, bundle or git push; its writes write no config version and no `ConfigChanged`. Its trail is the record event and the audit events (R22). | yes (`/api/admin/config/**` does not list it) | Nodes are the provider's customers: thousands of rows that change as business happens, not configuration a sandbox copies or a plan reviews. The types are config (C1); the nodes are data. Slice 12 provisions nodes from templates; spec p2/36's bundles keep seeding records, not nodes. |
| C5 | **No registry of the tree.** Every hook reads `org-node-types` and the tree in the write's own transaction, under the lock; nothing caches them, so rule 3 has nothing to broadcast. | no | A cache would need a `ConfigChanged` handler for data that changes with every node write. The reads are a few index lookups under a lock already held. |
| C6 | **`tenant_isolation` becomes one init plan, platform-wide**: `<column> = (SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))`, for `USING` and `WITH CHECK` alike. kn-db's contract form changes to it: `ddl::policy_expression` (the text; the name stays `names::POLICY`, `tenant_isolation`) and `testing::check_catalog`'s convention `OnePolicyForm` (`check_policy`). So `DdlOp::CreatePolicy` renders it for every new user table. Every service that owns a `tenant_isolation` policy rewrites its own in one new migration (`ALTER POLICY tenant_isolation ON … USING (…) WITH CHECK (…)`). The schemas: kn-core `public`, `kn_data`, `audit_queue`; kn-identity `identity`, `identity_audit_queue`; kn-notify `notify`; kn-files `files`; and the tables kn-sdk-rust's `kn-outbox`, `kn-jobs` and `kn-audit` create (their `sql/` files, and each consuming service's migration). Each tenant data schema (`t_<hex>`) is rewritten by a kn-core post-migrate step, `rewrite-tenant-isolation`: one `PlatformTx` per tenant, idempotent, skipping a policy already in the new form. One migration over every tenant's tables would take an `AccessExclusiveLock` per table in a single transaction, which can pass `max_locks_per_transaction` on a large stack. The old-form fixtures change in the same PR: `kn-db/src/tests.rs` (`:65-103`, `:293-297`, `:328-332`), `kn-outbox/sql/test-tenant.sql`, `kn-outbox/tests/crash-ledger.sql`, `core-metadata/tests/fixtures/test_tables.sql`. | no | Alone, the old form meets the query's own `tenant_id = $1` and becomes a one-time filter; with a second restrictive policy it turns into a per-row `current_setting()` call (result → C6: a root count went from 26 to 210–250 ms). The init-plan form costs nothing alone (result → round 3: every root cell, where F2 leaves only `tenant_isolation`, is within noise of B). One form for every table keeps kn-db's convention one convention, and doing it here leaves slice 03 only the second policy. Nothing is in production, so there is no expand and contract. kn-billing, out of tree, rewrites its own when it takes the kn-sdk-rust release that carries the new form. |
| C7 | **The move algorithm is the result's,** in one transaction under the lock, as three statements: (1) delete every `(a, d)` where `d` is in the moved subtree `S` and `a` is a strict ancestor of `S`; (2) insert `(a, d, depth(a→Q) + 1 + depth(S→d))` for every ancestor-or-self `a` of the new parent `Q` and every `d` in `S`'s subtree; (3) set `S.parent_id = Q`. The cycle check is one primary-key probe, `(S, Q)` in the closure; the depth check is `depth(root→Q) + 1 + max depth(S→d)`. | no | Measured: a 1,111-node subtree moves in 24/35 ms (p50/p99), a 4,268-node subtree in 74/90 ms (result → Round 4, target 250 ms), with readers unblocked. While moves run, a record update's p99 rises ~0.2 ms (spec 00 Q5, accepted). |
| C8 | **`quota.max-tree-depth` is a quota-category setting without a counter.** Schema `{"type": "integer", "minimum": 1, "maximum": 12}`, never null. The org-nodes hook enforces it under the lock; spec p2/06's quota stage does not run it. | yes | Depth is a shape, not a usage: neither `count` nor `period` measures it, and a third counter kind for one setting is more mechanism than the job needs. The guest budgets (spec p2/25) are the precedent for a `quota.` setting with no counter. The maximum, 12, is the depth the result's 10-minute stress kept the closure exact at; the default is what was timed (§5 Q1). An unbounded depth is not offered: random moves drifted an uncapped tree to depth 129 and grew its closure ninefold (result → R8). |
| C9 | **A new permission, `MANAGE_ORG_TREE`** (category Application Setup, `setupGrade: true`, `delegationGrantable: false`, `serviceGrantable: false`), held by the packaged System Administrator profile. | yes | A move changes who sees what once slice 03 lands, so it is a setup-grade act an ordinary profile never holds (spec p2/41). Not delegation-grantable: an agent writes nodes and types only through a plan a person approves, which runs in that person's own session (C10, as `sandboxes` with `MANAGE_SANDBOXES`). |
| C10 | **Agent tier.** `org-nodes` and `org-node-types` both `agent: {read: true, write: "plan"}` (spec p8/06: a person approves each write). | yes (kn-mcp) | Both need `MANAGE_ORG_TREE`, which no delegation holds (C9), so a `direct` tier could never succeed: a delegated write is the meet of the caller and the delegation profile (`docs/authorization.md` → Delegated requests). One permission for the whole tree keeps one rule; a type write is rare enough that an approval costs nothing. |
| C11 | **`parent` is a hierarchical self lookup** (spec p2/42), so `filter[parent][descendantOf]=<id>` and `ancestorsOf` list a subtree or a path with the existing operators, and spec p2/42's stage-7 check answers its `422 HIERARCHY_CYCLE`. With R17's placement it runs under the tree lock, so it and the closure probe (R11) read the same tree; the probe is the one the move algorithm relies on, and both answer the same code. On the root, R9's normalize hook answers first. | yes | The provider console (slice 13) and kn-cli list subtrees without a new route. One cycle code across trees. |
| C12 | **`externalKey`**, optional and unique in the tenant. | yes | The provider's own id for a customer (a CRM account, a billing id), so an integration finds or creates a node idempotently (`filter[externalKey][eq]`). Slice 12's provisioning API leans on it. |
| C13 | **No stored depth.** A node's depth is its closure row from the root; `org_node` has no `depth` column. | no | A move then updates exactly one `org_node` row, as the result measured. A stored depth would rewrite every descendant row on each move. |

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| `org_node_id` on records, the `org_node_reach` policy, the node binding, the result's C10 root role, the app predicate (A2, K = 2048), the result's C8 (unnamed collection statements), `check_catalog`'s second policy | Enforcement, not the model | slice 03 |
| The amendment of CLAUDE.md rule 4 for the result's C10 root role (the second closed exception beside the DDL session, allowed by Craig on 2026-12-12) | Slice 03 builds the role and the binding that takes it, so it writes the rule in the PR that makes it true (README → design call 2) | slice 03 |
| Assignments, tokens, the session's node, what a suspension revokes | Identity | slice 02 |
| Deleting a node an assignment or a record names | Those guards come with the rows they guard | slices 02, 03 |
| Subtree suspend, offboarding, purge, provisioning from a template | Lifecycle | slice 12 |
| Node admins: reads and writes limited to a reach | Delegated administration | slice 07 |
| A tree browser, node pages in the shell and the Apple apps | Console | slice 13 |
| Per-node quota counters and rate shares | Metering | slice 11 |
| Search over nodes | `org-nodes` has no searchable field in this slice; slice 13 adds one if the console needs it | slice 13 |

## 5. Open questions

For Craig: product calls only, each with a recommendation. All three ✅ decided as recommended
(Craig, 2026-12-12: "accept all three recommendations").

- **Q1. Quota defaults.** ✅ Decided as recommended (Craig, 2026-12-12). The result passed at 10,000 nodes and depth 8 (spec 00 §2.2; moves and
  the stress ran deeper, to 12). *Recommendation:*

  | Key | Default | FREE | PROFESSIONAL | ENTERPRISE | UNLIMITED |
  |---|---|---|---|---|---|
  | `quota.max-org-nodes` | 1,000 | 1 | 1,000 | 10,000 | 10,000 |
  | `quota.max-tree-depth` | 8 | — | — | — | — |

  The default is the `PROFESSIONAL` value, as for every core quota (spec p2/06). FREE holds only
  the root, so the tree stays invisible there. UNLIMITED is 10,000 and not `null`, unlike the
  other core quotas. A tenant override may raise the count to 30,000 after a sizing run on a tree of about 27,000 nodes with about 150,000 records. The original tier defaults are retained (spec 00 Q2's reasoning). `quota.max-tree-depth` has no tier values:
  8 everywhere, which a platform admin can raise per tenant up to the schema's 12.
- **Q2. May a suspended subtree still be reorganized?** ✅ Decided as recommended (Craig,
  2026-12-12): yes. R14 lets a `MANAGE_ORG_TREE` holder
  create, move and retype under a suspended node. *Recommendation:* yes. Suspension is about the
  customer's access (slice 02), not about the provider's own bookkeeping, and the provider often
  restructures exactly while a customer is suspended.
- **Q3. May two nodes share a name?** ✅ Decided as recommended (Craig, 2026-12-12): yes. R10 makes `name` a label with no uniqueness, even among
  siblings, and `externalKey` the unique handle. *Recommendation:* yes, names repeat. Two
  customers each have a "Sales" department, and a provider renaming a customer should never
  collide with a sibling it cannot see once slice 07 limits a node admin's view. An integration
  that needs a unique handle sets `externalKey`.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/` (every case `forSlice('p9/01')`). Internal
rules are kn-core tests the implementer writes; the names below are the ones this spec expects,
and the PR may rename them by updating this table.

| Rule | Test | Where |
|---|---|---|
| R1, C1 | `types.spec.ts › the root type is packaged and only the root has it` | Kelta Next suite (black-box) |
| R2 | `types.spec.ts › allowed parents are checked` | Kelta Next suite (black-box) |
| R3 | `types.spec.ts › a type a node has cannot be deleted`; `kn_core::schema::tests::org_node_checks_hold` (the foreign key refuses a node of an unknown type) | black-box; kn-core DB test |
| R4 | `kn_core::org_tree_it::a_narrowed_type_keeps_placed_nodes` | kn-core DB test |
| R5, R20 | `permissions.spec.ts › a member neither writes nodes nor types`, `permissions.spec.ts › a member does not read nodes but reads types` | Kelta Next suite (black-box) |
| R6, C2 | `nodes.spec.ts › every tenant has one root whose id is the tenant id`; `kn_core::schema::tests::org_node_checks_hold` (the two `CHECK`s refuse a second root and a parentless node) | black-box; kn-core DB test |
| R7 | `kn_core::org_tree_it::provisioning_creates_the_root`, `kn_core::authz_it::sandboxes::a_sandbox_gets_its_own_root`; `kn_core::org_tree_it::no_actor_creates_a_root_through_the_pipeline` (a user and `Actor::Platform`, both refused); `core_org_tree::scans::only_create_root_inserts_a_root` (no other Rust names `org_node` in an `INSERT`) | kn-core DB tests; kn-core scan test |
| R8 | `kn_core::org_tree_it::create_org_tree_roots_is_idempotent` (a `DECOMMISSIONED` tenant is skipped) | kn-core DB test |
| R9 | `nodes.spec.ts › the root cannot be moved, retyped, suspended or deleted`; `kn_core::org_tree_it::root_errors_come_first` | black-box; kn-core DB test |
| R10 | `nodes.spec.ts › a node is created under an allowed parent`, `nodes.spec.ts › a create is refused under a parent its type does not allow`, `nodes.spec.ts › no node but the root takes the root type`; `kn_core::org_tree_it::create_writes_its_closure_rows` | black-box; kn-core DB test |
| R11 | `moves.spec.ts › a node moves with its subtree`, `moves.spec.ts › a move into its own subtree is a cycle`, `moves.spec.ts › a move is refused under a parent its type does not allow`, `nodes.spec.ts › a node's parent cannot be removed`; `kn_core::org_tree_it::move_rewrites_only_closure_rows` (no record and no descendant `org_node` row changes), `…::a_move_into_its_subtree_is_a_cycle` | black-box; kn-core DB test |
| R12 | `moves.spec.ts › a retype is checked against the parent and the children` | Kelta Next suite (black-box) |
| R13 | `nodes.spec.ts › only a leaf is deleted`; `kn_core::org_tree_it::delete_removes_the_closure_rows` | black-box; kn-core DB test |
| R14 | `nodes.spec.ts › status round-trips and a suspended node takes children`; `kn_core::org_tree_it::effectively_suspended_follows_ancestors` | black-box; kn-core DB test |
| R15 | `quotas.spec.ts › quota.max-org-nodes refuses a create at the limit` (needs `PLATFORM_TOKEN`, `ALLOW_MUTATION=1`) | Kelta Next suite (black-box) |
| R16 | `quotas.spec.ts › quota.max-tree-depth refuses a create or a move that goes deeper` (needs `PLATFORM_TOKEN`, `ALLOW_MUTATION=1`; the refused move moves a node with a child); `kn_core::org_tree_it::move_checks_the_deepest_descendant` | black-box; kn-core DB test |
| R17 | `kn_core::org_tree_it::node_writes_serialize_on_the_tree_lock`, `…::record_writes_never_wait_on_the_tree_lock`, `…::renaming_an_ancestor_while_a_child_is_created_does_not_deadlock`, `…::a_lock_timeout_is_database_busy` (against `org-tree.lock-timeout-ms`); `kn_core::wiring::tests::every_bound_hook_declares_its_reads` (its snapshot shows `org-nodes pre-lock` and the `org-nodes` defaults hook) | kn-core DB tests; kn-core unit test |
| R18 | `kn_core::org_tree_it::stress_keeps_the_closure_exact` (`#[ignore]`, nightly; every write through `Pipeline` with the bound hooks: 4 movers, 4 creators and retypers, 2 renamers, 2 deleters, 8 readers checking R19, 10 minutes and at least 2,000 moves, `quota.max-tree-depth` 12 as the spike's movers capped; then closure = transitive closure of `parent`, depths included) and `…::concurrent_moves_never_make_a_cycle` (two sessions, explicit interleaving: `A` under `B` and `B` under `A`, one refused) | kn-core DB tests |
| R19 | `kn_core::org_tree_it::a_move_is_atomic_to_readers` (spec 00 R7's check: a reader's snapshot sees one closure) | kn-core DB test |
| R21 | `isolation.spec.ts › another tenant's node is not found`, `isolation.spec.ts › another tenant's node is not a parent`, `isolation.spec.ts › another tenant's node is not a new parent`, `isolation.spec.ts › another tenant's node cannot be changed or deleted`; every `kn_core::org_tree_it` repository test runs twice (tenant `a` under RLS, tenant `b`, under `kn_db::testing::predicate_only_tx`, each beside the other's tree) | black-box; kn-core DB tests |
| R22 | `kn_core::org_tree_it::each_write_audits_once_without_provider_text` (also a rename, an `externalKey` change and a `PATCH` that moves and retypes); kn-protocol `schemas/events/examples/audit.org-node.*.json` validate (`scripts/org-tree-contract.test.mjs`, which also checks the type schema and the codes) | kn-core DB test; kn-protocol check |
| R23 | `quotas.spec.ts › both quotas are protected core settings` | Kelta Next suite (black-box) |
| C3 | `kn_db::tests::org_tree_lock_is_its_own_class`, `kn_db::tests::org_tree_lock_restores_lock_timeout`, and R17's tests | kn-sdk-rust unit and DB tests |
| C6 | `kn_db::tests::policy_is_one_init_plan` (the rendered text); `kn` `tenant_isolation::every_tenant_isolation_policy_is_the_init_plan_form` (kn-dev `kn/tests/tenant_isolation.rs`: runs `kn migrate` with every service's migrations and steps, provisions a tenant with a user table, then asserts every `pg_policies` row named `tenant_isolation`, in every schema, has `qual` and `with_check` equal to `policy_expression(<column>)`, is `PERMISSIVE`, `FOR ALL`, `TO public`); `check_catalog` in every service: kn-core's `catalog_follows_conventions` widened to `kn_data` and `audit_queue`, kn-identity's widened to `identity_audit_queue`, new `kn_notify::it::notify_schema_follows_the_conventions` and `kn_files::it::files_schema_follows_the_conventions`; `kn_core::org_tree_it::rewrite_tenant_isolation_is_idempotent`, `kn_db::tests::rewrite_tenant_isolation_is_idempotent` | kn-sdk-rust unit test; kn-dev, kn-core, kn-identity, kn-notify and kn-files DB tests |
| C7 | R11's and R18's tests | kn-core DB tests |
| C10 | `core_model::package::tests::agent_tiers_match_the_write_permission` (no `direct` tier on a collection whose `writePermission` holds only permissions that are not `delegationGrantable`) | kn-core unit test |
| C12 | `nodes.spec.ts › a node is created under an allowed parent` (a second node with the same `externalKey` is `409`) | Kelta Next suite (black-box) |
| C4, C5, C8, C9, C11, C13 | `kn_core::wiring::tests::core_registry_builds` (the collections, the permission, the agent tiers), `core_settings::definitions` check tests (C8's definition, `quota.max-org-nodes`'s maximum, `org-tree.lock-timeout-ms`), `kn_core::tests::published_config_schemas_are_generated` (`org-node-types.v1`) | kn-core unit tests |

### What the build settled

The implementation PR found these gaps and settled them here:

- **The `externalKey` index** is `org_node_tenant_id_external_key_key`, not
  `uq_org_node_external_key`: the query engine maps a unique violation back to its field by the
  name `<table>_tenant_id_<column>_key`, so C12's `409` names `externalKey`.
- **`parent` is not `required` in the collection's metadata.** The pipeline answers a missing
  required field with the constraint `nullable`, and the root has no parent. The `org-nodes`
  validator answers R10's and R11's `400 required` at `/data/relationships/parent` instead.
- **A root `PATCH` with `parent: null`** and no other structural change is not refused: it changes
  nothing (R9 refuses a non-null `parent`).
- **Quota check 7** (spec p2/06) accepts a quota schema of `"integer"` as well as
  `["integer", "null"]`: `quota.max-org-nodes` is never unlimited.
- **The catalog exceptions:** `org_node_closure` has no creation time (convention 6, §9 N5) and
  `org_node` names its type by name (convention 1). The DDL keeps both, and both of kn-core's
  catalog checks (`schema::tests::catalog_follows_conventions` and
  `collections::it::user_table_passes_check_catalog`) take them from one list,
  `kn_core::testing::org_tree_exceptions`; kn-notify's first catalog check waives its two
  push tables, which stamp rows with `clock_timestamp()`.
- **Where the tests live:** the DB tests the table names `core_org_tree::it::…` are
  `kn_core::org_tree_it::…`, because only kn-core has the migrations and the hooks wired together;
  the migrate and provisioning tests sit there too. A test that writes the policy form before C6
  uses `kn_db::testing::write_legacy_policy`, so no Rust outside kn-db names the binding.
- **C10's test found one collection outside this slice**: `bulk-jobs` is `write: direct` but
  `BULK_RECORD_JOBS` is not delegation-grantable (spec p6/09 C4), so no delegated agent write can
  pass. The test names it as the one known exception; spec p6/09 decides which side changes.

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `schemas/config/types/org-node-types.v1.schema.json` (generated; `KN_UPDATE_DOCS=1`, kn-core
  `docs/config-types.md` → Adding one) and `schemas/config/org-node-type-parents.v1.schema.json`
  (the `allowedParents` array, `x-kn-ref` by key).
- `errors.yaml`: `ORG_NODE_ROOT` (409), `ORG_NODE_HAS_CHILDREN` (409, `meta.children`); the field
  codes (`400`, at the member's pointer) `parentTypeNotAllowed` (`meta.parentType`),
  `childTypeNotAllowed` (`meta.child`), `rootTypeReserved`, `rootTypeHasNoParents`; `HIERARCHY_CYCLE` and `QUOTA_EXCEEDED` gain a sentence each for the org
  tree (`meta.quota` `quota.max-tree-depth`, `meta.used` the depth the write would make).
- `schemas/events/event-types.v1.yaml`: the six `org-node.*` audit types (R22), with examples.
- The record routes' OpenAPI is generic (`openapi/core/records.yaml`); `org-nodes` and
  `org-node-types` need no path of their own. kn-core's generated `docs/system-collections.md`
  lists them.

## 8. Docs to update

In the implementation PR:

- `.github/security-paths.yaml` (spec p9/01, CLAUDE.md rule 10), then `scripts/codeowners.py`:
  - `/kn-core/crates/core-org-tree/`: the new crate, whole (the hooks, the closure SQL, the move,
    `effectively_suspended`). Reason: slice 03's reach policy trusts the closure it writes.
  - `/kn-core/crates/kn-core/migrations/<n>_org_tree.sql` and `<n+1>_tenant_isolation_init_plan.sql`:
    the tables, their policies, and the rewrite of every tenant's isolation policy.
  - `/kn-core/metadata/system/collections/org-nodes.json` and `org-node-types.json`: who may write
    the tree.
  - `/kn-sdk-rust/crates/kn-db/src/org_tree.rs` (the lock) and the file that holds the one
    `tenant_isolation` text (today `ddl.rs`'s `policy_expression`; the implementer moves it to
    `kn-db/src/policy.rs`, which slice 03 extends with `org_node_reach`, so the path names one
    small file and not all of `ddl.rs`).
  - `/kn-sdk-rust/crates/kn-db/src/testing.rs`: `check_policy` is the oracle for C6 and slice 03's
    policy; a weaker check would pass a wrong policy everywhere.
  - `/kn-sdk-rust/crates/kn-outbox/sql/outbox.sql`, `/kn-sdk-rust/crates/kn-jobs/sql/jobs.sql`,
    `/kn-sdk-rust/crates/kn-audit/sql/pending.sql`: C6 rewrites their isolation policy text.
  - `/kn-core/crates/kn-core/src/migrate.rs`: `create-org-tree-roots` and
    `rewrite-tenant-isolation` write roots, closure rows and policies for every tenant in a
    `PlatformTx`, where RLS does not apply.
  - `/kn-core/crates/kn-core/src/wiring.rs`: it binds the `org-nodes` hooks; an unbound hook means
    no lock and no closure maintenance, and `core_registry_builds` checks collections, not hooks.
  - kn-identity, kn-notify and kn-files are security paths whole already.
- kn-core `CLAUDE.md` (the crate's row), `docs/schema.md` (the three tables, C6's policy form),
  `docs/config-types.md` (Org node types), `.claude/docs/settings.md` (the two quotas and
  `org-tree.lock-timeout-ms`),
  `docs/system-collections.md` (generated).
- kn-sdk-rust's kn-db docs: the policy form and the tree lock class.
- `acceptance/org-tree/README.md` (its inventory table) and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `core.tenancy.org-tree` turns green, with the tests above.
- [`README.md`](README.md): slice 01's row (✅, the PR), and its Repos column (kn-sdk-rust, and the
  C6 migrations of kn-identity, kn-notify and kn-files).
- This status line.

## 9. Reviewer bot

Security slice (README → Slices): the reviewer bot reviews this spec and its cases on the spec's
PR, before Craig. Its findings, and where each is answered, go here.

The bot reviewed the spec and its cases at `ad455290` after the spec's PR,
[#1022](https://github.com/kelta-io/kn-dev/pull/1022), merged
([review](https://github.com/kelta-io/kn-dev/pull/1022#issuecomment-7653804590)): 3 blockers,
9 should fix, 10 nits. Each claim was checked against the code. Every finding is accepted and
answered within §5's decisions, so the spec stays 🟡. Three are fixed differently from the bot's
proposal; the table says why.

| Finding | Disposition |
|---|---|
| B1: C6's rewrite untested in most services; `audit_queue` missing | C6 lists every schema with a `tenant_isolation` policy. §6 C6 is now a kn-dev `kn/` DB test over every service's `pg_policies` (`qual`, `with_check`, `PERMISSIVE`, `FOR ALL`, `TO public`), plus `check_catalog` in kn-notify and kn-files and widened in kn-core (`kn_data`, `audit_queue`) and kn-identity (`identity_audit_queue`). |
| B2: R10 forbids the root, and provisioning writes through the pipeline in a `PlatformTx` with no tree lock | R7: `core_org_tree::create_root(&mut PlatformTx, …)` is the one writer of a root, outside the pipeline; no pipeline write creates one for any actor (R10). It needs no lock: with no root, no node write can succeed. R8 and R15 follow. Tests `no_actor_creates_a_root_through_the_pipeline` and `scans::only_create_root_inserts_a_root`. |
| B3: the lock is taken after the row lock (deadlock) and has no `lock_timeout` | R17: an `org-nodes` pre-lock hook on update and delete, the first defaults hook on create. C3: `lock_org_tree(timeout)` sets and restores `lock_timeout` as `ddl` and `lock_row_within` do, from the new setting `org-tree.lock-timeout-ms`, and its place in spec p2/20's order is stated. Tests `renaming_an_ancestor_while_a_child_is_created_does_not_deadlock` and `a_lock_timeout_is_database_busy`, plus the hook snapshot. |
| S1: the root case cannot pass if R9 is a validator | R9 is the first `org-nodes` normalize hook (stage 6) and the first delete guard, and `ORG_NODE_ROOT` comes first. Fixed differently: the bot named a pre-lock hook, but a `PreLockHook` sees only the row id, not the `PATCH` body. Test `root_errors_come_first`. |
| S2: isolation stops at create; a null `parent` on `PATCH` unspecified | R11: a null `parent` on a node that is not the root is `400 required`. R21 covers `PATCH`, `DELETE` and a move. New cases: `isolation.spec.ts › another tenant's node is not a new parent`, `… cannot be changed or deleted`, `nodes.spec.ts › a node's parent cannot be removed`. |
| S3: the depth case moves only leaves | The case now builds a subtree to depth 4 at a limit of 4 and moves a node whose child would end at depth 5: `409`, `meta.used` 5. R16 states that the deepest node decides. Test `move_checks_the_deepest_descendant`. |
| S4: R18's stress drifts from spec 00 R8 | The stress drives every write through `Pipeline` with the bound hooks. It adds renames, retypes and 8 readers checking R19, runs 10 minutes with at least 2,000 moves, and caps depth at 12. |
| S5: a `direct` type write can never pass with a non-delegable permission | C10: `org-node-types` is `write: "plan"`, like `org-nodes`, so one permission covers the tree. Fixed differently: the bot also offered a delegable type permission; one permission and one rule is simpler, and type writes are rare. A plan runs in the approver's own session, as `sandboxes` does. Test `agent_tiers_match_the_write_permission`. |
| S6: `nodeType` has no database integrity | The shape adds `org_node_type` (`UNIQUE (tenant_id, name)`) and a foreign key from `org_node`. The guard stays for the clean `409 IN_USE` (R3). `org_node_checks_hold` adds the unknown type. |
| S7: R22's audit coverage contradicts itself | R22: one event per changed facet, the new `org-node.updated` naming the fields changed, never their values; a move and a retype emit both. The test covers a rename and a combined `PATCH`. |
| S8: §8 misses security paths | §8 adds `kn-db/src/testing.rs`, the three `kn-sdk-rust` `sql/` files, `kn-core/src/migrate.rs` and `kn-core/src/wiring.rs`. |
| S9: unstated suite fixtures | The README's Environment states them: a non-FREE tenant A, at least 20 nodes of headroom, depth of at least 3, and a `MEMBER_TOKEN` user without `VIEW_SETUP` or `MANAGE_ORG_TREE`. `support/org-tree.ts`'s `checkHeadroom` fails every file at `beforeAll` with a clear message when tenant A is short. |
| N1: "no lock SQL in kn-core" is cited wrongly | C3 cites kn-db's lock API as the one place the class and key are written. |
| N2: the lock's file is named two ways | `kn-db/src/org_tree.rs` holds the class and the method (C3, §8). |
| N3: `ddl::POLICY` names the policy, not its text | C6 names `ddl::policy_expression` and `names::POLICY`. |
| N4: no test rows for C1, C2, C12 | Added to §6. |
| N5: the closure has no `created_at` | The shape keeps it without one (as measured) and names the `Convention::Types` exception with its reason. |
| N6: one migration's locks; the old-form fixtures | Tenant data schemas move to the post-migrate step `rewrite-tenant-isolation`, one `PlatformTx` per tenant. C6 lists the fixtures. |
| N7: decommissioned tenants | R6 and R8 skip `DECOMMISSIONED` tenants, as spec p1/03 Q21. |
| N8: `quota.max-org-nodes` has no maximum | Schema maximum 30,000 (R23), with the original Q1 defaults retained. |
| N9: pointers for retype and R2 codes | R2 and R12 give each pointer. |
| N10: a type write would hold the lock for a whole apply | Fixed differently: type writes take no tree lock (R17). Node writes read the types they judge `FOR SHARE` under the lock, and the foreign key and delete guard keep a used type. This is spec 00's scope, node writes only. |
