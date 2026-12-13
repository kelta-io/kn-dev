# P9.03 — Data-plane enforcement

> **Status:** ⚪ Draft (extractor, 2026-12-12). It waits for Craig's answers to §5 Q1–Q3 and for
> his review of this spec (CLAUDE.md rule 10; the reviewer bot's findings are answered in §9).
> **Security slice:** it changes kn-db's `TenantTx`, the row-level security of every user table,
> kn-core's read scope and write pipeline, and kn-edge's interim guard, all security paths
> (§8 lists the new ones). Craig reviews this spec and the implementation PR.
> **Repos:** kn-sdk-rust (`kn-db`, `kn-jobs`, `kn-audit`, `kn-outbox`'s callers), kn-core, kn-edge,
> kn-protocol, and the `TenantTx` call sites of kn-identity, kn-notify and kn-files; tests in kn-dev
> `acceptance/org-tree/` and `kn/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow). Slices 01
> ([#1026](https://github.com/kelta-io/kn-dev/pull/1026)) and 02
> ([#1032](https://github.com/kelta-io/kn-dev/pull/1032)) are built and merged.
> **Reference:** none for the tree ([`README.md`](README.md)). Today's Kelta has no node inside a
> tenant: one RLS policy on `tenant_id`, record visibility by profile, owner and shares. It was read
> for the jobs next to this slice: record visibility (`CerbosAuthorizationService`: profile and
> owner), reference and unique checks on write (`DefaultValidationEngine`) and the delete cascade. The mechanism is spike 00's ([`00-closure-rls-spike.md`](00-closure-rls-spike.md),
> [`RESULT.md`](../../spikes/p9-00-closure-rls/RESULT.md) → "The shape the slices build"); this
> spec does not re-decide it.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "01
R<n>" and "02 R<n>" are slices 01's and 02's rules; "00 E2", "00 C6" and the like are the spike's.
C1–C20 are this spec's changes (§3). The **bound node** is the node a `TenantTx` was opened with;
a **root binding** is one whose node is the tenant's root (whose id is the tenant's id, 01 R6). A
node's **reach** is its subtree, itself included (`org_node_closure` rows with `ancestor_id` the
node). A **tree-scoped** table is one whose rows carry `org_node_id` and the reach policies.

## 1. Scope

Inventory row: `core.authz.org-reach` (stays `planned` after this slice; slices 04–06 finish it,
→ §8).

A non-root caller reads and writes only the records of its reach, enforced twice: by Postgres
row-level security keyed on a node the transaction is bound to, and by kn-core's own predicate.
This slice builds:

- **kn-db:** a required node on every `TenantTx` (`NodeBinding`), the setting
  `app.current_org_node` in the same binding message as `app.current_tenant_id`, the root role
  `kn_org_root` taken exactly on a root binding, the reach policy texts (`policy.rs`), the DDL ops
  that add the node column, its index and the policies, and `check_catalog`'s tree convention;
- **records:** the system field `orgNode` (`org_node_id`) on every user table; `treeScope`
  (`node`, `tenant`, and `root` for system collections) and `treeReads` (`down`,
  `down-and-up`) on collection definitions; placement on create and move; references and
  master-detail children; per-node unique keys; the node delete guard;
- **kn-core's read scope:** a reach condition in every `ReadScope`, intersected with what Cedar
  and owner scope give, so the app predicate alone isolates under `predicate_only_tx`;
- **the surface:** the record routes `GET|POST /api/<collection>` and
  `GET|PATCH|DELETE /api/<collection>/<id>` open to a non-root binding, at the edge and in core;
  every other core route keeps refusing it (`403 ORG_NODE_NOT_ENFORCED`, 02 R28) until its slice;
- **CLAUDE.md rule 4's amendment** (C3, design call 2).

## 2. Behavior

The rules a black-box or DB test can check. **Reference** names where today's Kelta does the job,
or "—" when it has no such job.

### Binding the node (kn-db)

| # | Rule | Reference |
|---|---|---|
| R1 | Every `TenantTx` is opened with a node: `begin_tenant(&scope, binding)` and `begin_tenant_read(&scope, binding)` take a `NodeBinding`, and no constructor takes none. The binding message sets `app.current_org_node` with `set_config(…, true)` in the same `SELECT` as `app.current_tenant_id` (still one message, `begin_is_one_message`). There is no sentinel node: an empty or unparsable `app.current_org_node` matches no row of any reach policy. | — |
| R2 | `NodeBinding::node(id)` is built only from a verified binding (`kn_service::assertion::Binding`, 02 R26, or a `Caller`'s); `NodeBinding::root(label)` binds the tenant's root for a path with no caller, `label` a `&'static str` that names the path. `TenantTx::node()` and `TenantTx::is_root()` answer the bound node. | — |
| R3 | When the bound node equals the tenant id, the binding message also runs `SET LOCAL ROLE kn_org_root`; otherwise the transaction keeps the application role. kn-db decides this in one function (`binding_role(tenant, node)`) from the two ids alone; no caller passes a role. | — |
| R4 | Every place that changes the role inside a `TenantTx` restores the **bound** role, not the session's: `DdlSession::finish`, `security.rs`'s `narrow`, `narrow_for_apply` and `reset_to_tenant`, and `export_snapshot.rs`'s `ExportPreparingRead::narrow`. A root-bound transaction is `kn_org_root` again after each; a non-root one is the application role. | — |
| R5 | `kn_org_root` is `NOLOGIN NOSUPERUSER NOBYPASSRLS`, is not a member of the application role, and holds exactly the application role's privileges on every schema it uses (`USAGE`, and `SELECT, INSERT, UPDATE, DELETE` on tables; sequences and functions likewise). The application role and every spec p8/01 pinned tenant login are members of it. `kn migrate`'s role contract refuses a database where any of this is false, and `serve`'s schema check refuses to start. | — |
| R6 | Default privileges `FOR ROLE kn_platform` grant every new table to `kn_org_root` as they grant it to the application role, so a data schema made later by a DDL session is covered with no extra step. | — |

### The policies (kn-db `policy.rs`)

The texts are spike 00's, with `<tenant>` the C6 expression
`(SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))`
and `<node>` `(SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)`.

| # | Rule | Reference |
|---|---|---|
| R7 | A `node`-scoped table (R13) carries, besides `tenant_isolation`, the restrictive policy `org_node_reach` `FOR ALL TO <app role>`: `USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node>))` (00 E2) and `WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node> AND c.descendant_id = org_node_id))` (00 E1, C7). It is `TO` the application role only, so a root binding reads with `tenant_isolation` alone (00 C10). | — |
| R8 | The same table carries two restrictive policies `TO kn_org_root`: `org_node_root_insert` `FOR INSERT WITH CHECK (<E1>)` and `org_node_root_update` `FOR UPDATE USING (true) WITH CHECK (<E1>)`. With the root bound, E1 holds for every node of the tenant and for no node of another tenant or none: a root writer cannot write an `org_node_id` that is not a node of its tenant. | — |
| R9 | A `node`-scoped table with `treeReads: down-and-up` has `org_node_reach`'s `USING` widened to the reach **or** an ancestor of the bound node: `… OR org_node_id IN (SELECT c.ancestor_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.descendant_id = <node>)`. Its `WITH CHECK` stays E1 (down only), and two more restrictive policies `TO <app role>`, `org_node_reach_update` `FOR UPDATE USING (<E2>)` and `org_node_reach_delete` `FOR DELETE USING (<E2>)`, keep an ancestor's rows read-only. | — |
| R10 | A `tenant`-scoped user table (R13) carries no `org_node_reach`; it carries `org_node_shared`, restrictive `TO <app role>`, `FOR INSERT WITH CHECK (false)`, plus `org_node_shared_update` `FOR UPDATE USING (false)` and `org_node_shared_delete` `FOR DELETE USING (false)`: every binding reads it, only a root binding writes it. `TO kn_org_root`, `org_node_root_insert` and `org_node_root_update` check `org_node_id = <tenant>` (the root) instead of E1. | — |
| R11 | Each table's policy set is a function of its `(treeScope, treeReads)` (`policy::tree_policies(scope, reads)`), and kn-db renders it; no service writes a policy text. A policy change is a DDL session op (`ReplaceTreePolicies`, C9), so a `treeScope` or `treeReads` change swaps the set under the tenant's DDL lock. | — |
| R12 | `check_catalog` gains convention 8, `TreeScoped`: every tenant table either has `org_node_id uuid NOT NULL`, its `no_<t>` index and exactly one of R7–R10's policy sets, or is an `Exception` with convention `TreeScoped` and a reason. Convention 4 (`OnePolicyForm`) accepts these policies beside `tenant_isolation` and still refuses any other. kn-core passes one generated exception per system collection with `treeScope: root` ("refused to a non-root binding at the API, R31") and a hand-written list for its other tables (closure, queues, outbox, settings, search, history, …), each with its reason; kn-identity, kn-notify and kn-files list theirs. | — |

### Collections and the `orgNode` field

| # | Rule | Reference |
|---|---|---|
| R13 | A collection definition has `treeScope`: `node` (the default for a user collection: rows belong to nodes), `tenant` (shared reference data: every binding reads it, a root binding writes it, every row sits at the root) or `root` (system collections only: only a root binding reaches it through the API). A user collection never takes `root` (`400 enum` at `/data/attributes/treeScope`); a system collection's value comes from its package and cannot be changed through the API (`400 immutable`). Every packaged system collection is `root` in this slice. | — |
| R14 | A collection definition has `treeReads`: `down` (default) or `down-and-up` (descendants also read an ancestor's records, read-only). It applies only to `treeScope: node`: on a `tenant` or `root` collection it is `null`, and a value is `400 notApplicable` at `/data/attributes/treeReads`; a change to `tenant` sets it `null`, a change to `node` sets it `down`. | — |
| R15 | Every user table has the system column `org_node_id uuid NOT NULL` with no default, and the index `no_<t>` on `(tenant_id, org_node_id, created_at, id)` (00 → node-order index). It has no foreign key (spec p2/12's reason: a key from every data table into `public` makes `public` DDL wait on every tenant's writes); R24 and R25 keep it pointing at a node. | — |
| R16 | Every record of a user collection serves the to-one relationship `orgNode` (`{type: "org-nodes", id}`), to every caller that can read the record. It is a reserved field name (`400 reserved` on a field named `orgNode` or `org_node_id`). The list route filters on it with `filter[orgNode][eq]`, `[neq]` and `[in]`; any other operator is `400 INVALID_QUERY`, and `sort=orgNode` is `400 INVALID_QUERY`. `include=orgNode` is refused (`400 INVALID_QUERY`): `org-nodes` is a `root` collection (R13). | — |
| R17 | A changed `treeScope` from `node` to `tenant` while any record of the collection sits at a node other than the root answers `409 TREE_SCOPE_IN_USE` (`meta.records`: how many) and changes nothing (§5 Q3). `tenant` to `node` is allowed: every record stays at the root. A `treeReads` change is always allowed. Each change swaps the table's policies in the definition's own transaction (R11). | — |
| R18 | When this slice is applied, every existing user table gets `org_node_id` set to its tenant's root for every row, the `no_<t>` index and the policies of its collection's `treeScope` (`node` for every existing user collection, `treeReads: down`), through `reconcile-collection-tables` (C10). Records that were tenant-wide stay visible exactly to root bindings, which is every binding that exists before this slice (fail closed, design call 5). | — |

### Reading

| # | Rule | Reference |
|---|---|---|
| R19 | A non-root binding lists, counts and gets only the records of its reach in a `node` collection (and, with `down-and-up`, its ancestors' records too); a record of a sibling subtree or an ancestor (with `down`) answers as missing: absent from lists and counts, `404 NOT_FOUND` by id. A root binding reads every record of the tenant. | `CerbosAuthorizationService` (profile and owner only) |
| R20 | Every `ReadScope` carries a reach condition, `Condition::Reach`, intersected with every other row condition (Cedar's residual, owner scope, personal and removed rows, approvals, read-through). For a non-root binding it is `Reach::Nodes(ids)`, rendered `org_node_id = ANY($ids)`, when the reach (with `down-and-up`, plus its ancestors) holds at most `org-tree.reach-array-max` nodes (a platform setting, default 2048, 00 A2); above that `Reach::Subtree { node, up }`, rendered as R7's (or R9's) subquery (00 A1). The ids are read in the request's own transaction. A root binding's condition is `Reach::All`, rendered as nothing. | — |
| R21 | A by-id statement (get, update, delete, the write's re-read, an include's fetch by ids) of a non-root binding carries the point probe `EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = $tenant AND c.ancestor_id = $node AND c.descendant_id = org_node_id)` (with `down-and-up`, also its reverse for reads), not the array. Under `predicate_only_tx` (RLS off) every statement of the record engine still returns only the reach. | — |
| R22 | The record list, count and include statements of a `node` collection are sent unnamed (sqlx `persistent(false)`, 00 C8), for every binding: a cached generic plan would freeze one reach's estimate for every other. | — |
| R23 | `include` follows the same scope: an included record outside the reach is left out as it is today for a record the caller cannot read (the relationship's `data` keeps the id); an include path through a `root` collection is `400 INVALID_QUERY` for a non-root binding, as for a collection the caller's profile cannot read. | p2/03 include rules |

### Writing

| # | Rule | Reference |
|---|---|---|
| R24 | A create in a `node` collection without `orgNode` is placed at the bound node. A create that names `orgNode` must name a node of the writer's reach (down only, even with `down-and-up`); otherwise `400 orgNodeNotInReach` at `/data/relationships/orgNode`. A node that does not exist, is in another tenant or is out of reach gets the same answer. A create in a `tenant` collection is placed at the root, and an `orgNode` other than the root is `400 orgNodeNotInReach`. | — |
| R25 | A create or a move locks the target node row (`SELECT … FROM public.org_node WHERE … FOR KEY SHARE`) before it writes, so a node delete running at the same time either sees the record (R30) or waits; a suspended node (01 R14) is a valid target. | — |
| R26 | A move is an update that changes `orgNode`. The new node must be in the writer's reach (`400 orgNodeNotInReach`); the record itself must be in reach (else `404`, R19), so both ends are within reach (design call 6). A record of a sibling subtree or out of reach answers `404` to `PATCH` and `DELETE`. | — |
| R27 | A write of a record a non-root binding reads only through `down-and-up` (an ancestor's) answers `403 ORG_NODE_READ_ONLY` to `PATCH` and `DELETE`; a write of a `tenant` collection by a non-root binding answers `403 ORG_NODE_READ_ONLY` too. The RLS policies (R9, R10) refuse the same writes if the pipeline missed them. | — |
| R28 | A reference (a `LOOKUP` or `MASTER_DETAIL` value) to a record of a `node` collection must name a record visible **from the record's own node** (its reach, or with the target collection's `down-and-up`, its ancestors). The write pipeline probes it in the write's transaction; the foreign key alone does not, because Postgres's referential checks ignore row-level security. A target outside the writer's reach answers `400 reference` at `/data/relationships/<field>` (the same detail and meta as a missing record, p1/03 R16). A target the writer reads but the record's node does not (a writer at A placing a record at A1 with a reference to A2's record) answers `400 referenceNotInReach` at `/data/relationships/<field>`, with `meta.field`. A move re-checks the record's outgoing references from the new node. A reference to a `tenant` collection's record or to a `root` collection's (an owner lookup to `users`) is checked as today. | `DefaultValidationEngine` (existence only) |
| R29 | A `MASTER_DETAIL` child sits at its master's node: a create takes the master's node (an `orgNode` that differs is `400 orgNodeFollowsMaster` at `/data/relationships/orgNode`), a direct move of a child is `400 orgNodeFollowsMaster`, and a master's move moves its children (and theirs) in the same transaction, under the same checks. | — |
| R30 | A delete of an org node (01 R13) while a record of any `node` collection sits at it answers `409 IN_USE`, judged after `ORG_NODE_ROOT` and `ORG_NODE_HAS_CHILDREN` and after the node row's lock: one probe per `node` table (`LIMIT 1` on `no_<t>`), `meta.dependants` naming up to 50 as `{type: <collection>, key: <id>, path: "/orgNode"}` and `meta.dependantCount` the count of collections with records there. Nothing is deleted, and `confirmDestructive` does not override it. | — |
| R31 | A unique key of a `node` collection has a scope: `node` (the default, §5 Q1: the index is on `(tenant_id, org_node_id, <columns>)`, so two nodes may hold the same value) or `tenant` (the index is on `(tenant_id, <columns>)`, today's). `uniqueConstraints[].scope` names it; a field's `unique: true` is scope `node`, and a field that must be unique tenant-wide is declared as a one-field `uniqueConstraints` item with `scope: tenant`. On a `tenant` collection every row sits at the root, so the scope changes nothing. A move into a node that already holds the value answers `409 UNIQUE_VIOLATION`. | `DefaultValidationEngine` (tenant-wide only) |
| R32 | A delete's application cascade (`core-query` `cascade.rs`) sees only the rows of the deleter's reach. A `MASTER_DETAIL` child is always at its master's node (R29), so a cascade never leaves one node. The database's `ON DELETE SET NULL` of a `LOOKUP` clears referencing rows at any node, out of the deleter's reach included: it writes nothing of theirs but a reference to a record that no longer exists, and reads nothing (C17). | cascade (spec p2/08) |
| R33 | A write's hooks, validation rules, formula and derive reads, rollups and wasm extensions (`records::get`, `records::find`) run in the write's own transaction, under its binding: they read only the reach. | — |

### The surface

| # | Rule | Reference |
|---|---|---|
| R34 | kn-edge's `NON_ROOT_ROUTES` (02 R28) gains, for `Base::Root` routes whose target is `kn-core` only: `GET /api/*`, `POST /api/*`, `GET /api/*/*`, `PATCH /api/*/*` and `DELETE /api/*/*`, each with `slice: "p9/03"`. A `*` segment never matches a segment that starts with `_` (`_aggregate`, `_search`, …), and an entry with a target matches only a route of that target. | — |
| R35 | kn-core keeps refusing a non-root binding on every route except the record routes of R34 and 02 R28's core entries (`/api/me`, `/api/me/settings`, the shell's boot loads, `/api/me/org-assignments`): `Authenticator::signed_in` answers `403 ORG_NODE_NOT_ENFORCED` for a non-root binding, and only `Authenticator::signed_in_at_node` admits one. A scan test lists every caller of `signed_in_at_node` (C13). | — |
| R36 | On the record routes, a non-root binding on a `root` collection (`/api/users`, `/api/profiles`, `/api/org-nodes`, …) answers `403 ORG_NODE_NOT_ENFORCED`, before any read; so do the record routes' subresources and query forms that a later slice scopes: `_aggregate`, `_search`, `_history`, `_diff`, `_revert`, record exports and list views' saved queries. | — |
| R37 | A root binding is unchanged everywhere: every route, every collection, `platform_admin` (02 R25). Every existing test that runs as a root binding passes unchanged, apart from the new `orgNode` relationship in records. | — |

### Paths with no caller

| # | Rule | Reference |
|---|---|---|
| R38 | A transaction with no verified caller binds the root with a label: jobs (`kn-jobs` worker), NATS consumers, outbox and migrate steps, internal routes, flow runs, the guest (unauthenticated) routes (§5 Q2), `Authenticator::signed_in`'s own lookup before the `Caller` exists, and kn-identity's, kn-notify's and kn-files' transactions on their own tables. Each service's scan test lists every `NodeBinding::root` label with its reason (`ROOT_BINDINGS`), and fails on an unlisted one. Slice 06 gives jobs, flows and consumers a node and shrinks the list. | — |
| R39 | A request with a verified caller binds the caller's node: every `TenantTx` a request handler opens takes `NodeBinding::node` from the `Caller`. A handler that opens one with `NodeBinding::root` while it has a caller is a scan-test failure unless the label is listed with its reason (the module service principal's calls bind its own root assignment through its `Caller`, not a label). | — |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `TenantTx` carries a node; `begin_tenant`/`begin_tenant_read` take a `NodeBinding` (R1, R2). Every call site in kn-core, kn-identity, kn-notify, kn-files, kn-jobs and kn-audit changes in this PR. `predicate_only_tx` and `begin_tenant_as_platform` (tests) take a node too. | No | Design call 2: no transaction without a node, so no path forgets one. |
| C2 | The root role `kn_org_root` and its grants (R3, R5, R6): created by kn-core's migration with the role contract's checks; the pinned-login path of spec p8/01 grants it to each new login. | No | 00 C10, allowed by Craig on 2026-12-12: the root reads with no reach predicate, which a non-root role cannot. |
| C3 | **CLAUDE.md rule 4, amended** in this PR to read: "**Tenant isolation by type.** Tenant DB access takes a `TenantTx` (a transaction that ran `SET LOCAL app.current_tenant_id` and `app.current_org_node` in one message). There is no `TenantTx` without a node, and no sentinel tenant or node. Platform paths take a distinct `PlatformTx`. Cross-tenant work loops tenants, one `TenantTx` each; only platform infrastructure (`migrate`, the outbox relay, the job queue's claim) runs across tenants in one labelled `PlatformTx`, and a claimed job runs in its tenant's `TenantTx` (spec p3/01). A path with no verified caller binds the tenant's root with a labelled `NodeBinding::root`, listed with its reason in its service's scan test (spec p9/03 R38). Two scoped elevations set a role, both in kn-db and nowhere else: the DDL session (`TenantTx::ddl`, spec p1/07 Q4), and the root binding's `kn_org_root` (spec p9/03 R3), which kn-db picks from the bound node alone and which keeps its write checks." | No (agent guide) | Design call 2 names this the second closed exception; the rule must say so, or the next reader takes the role for a "run as platform" helper. |
| C4 | Reach is a row condition in `read_scope`, **not** a Cedar `OrgNode` entity (design call 3 said both). The profile is already the assignment's (02 R25), so Cedar already decides per node; what Cedar would add is "the resource's node is in the principal's reach", which is a row condition the database evaluates (R20) and the closure changes with every move. Putting the closure into Cedar's entity store would copy a moving table into every decision. Cedar's schema and bundle are unchanged. | No | The simplest sound design; design call 3's intent (intersection with the profile's grants) holds by R20. |
| C5 | A by-id statement carries a point probe (R21), not spike 00 C9's "no app predicate". 00 C9 relied on RLS alone for by-id; design call 3 requires the app predicate to hold alone under `predicate_only_tx`. One probe on the closure's primary key per row costs microseconds on a by-id statement. | No | Defense in depth is a stated rule (design call 3); C9 was a timing choice for lists, which keep the array. |
| C6 | `org-tree.reach-array-max` is a platform setting (default 2048), not a constant: the spike measured 2048 on its hardware. | No | Rule 1: an operator may tune it without a deploy. |
| C7 | `treeScope` gains a third value, `root`, for system collections (R13). The README named `node` and `tenant` only, for user collections. System tables are read by core's own machinery inside every request (profiles, permissions, settings, metadata), so they cannot carry a reach policy without breaking core for a non-root binding; `root` makes them unreachable through the API instead, and slice 04's `x-kn-tree` and slices 05–07 open them one by one. | Yes: `treeScope` in collection definitions | Fail closed without breaking the platform's own reads. |
| C8 | The `orgNode` relationship on every record (R16). | Yes | Root and higher nodes need to see where a record sits; it is also the move's write. |
| C9 | New `DdlOp`s: `AddOrgNodeColumn` (the column, `NOT NULL` with a constant default of the tenant's root, then `DROP DEFAULT`, both in one session: a fast default, no rewrite), `CreateNodeOrderIndex` (`no_<t>`, `names::node_order`), `ReplaceTreePolicies { scope, reads }` (drops the table's tree policies and creates R7–R10's set) and `CreateUniqueKey`/`DropUniqueKey` with a `scope` (`uc_<t>_<h>` hashes the scope too). | No | DDL stays the closed set (CLAUDE.md rule 4). |
| C10 | `reconcile-collection-tables` adds the column, the index and the policies to a table without them (R18), and rebuilds each unique key whose index differs from its scope; it is the step that runs this slice on existing tenants. | No | One path for new and existing tables. |
| C11 | `OnePolicyForm` (convention 4) accepts the tree policies; convention 8 `TreeScoped` is new (R12). | No | Definition of done: every new tenant table is tree-scoped or says why. |
| C12 | The `Condition::Reach` variant in `core-query`'s grammar (`Nodes`, `Subtree { node, up }`, `All`). Realtime's in-memory evaluation answers `Subtree` as undecidable, so outside (as every undecidable condition is today); realtime stays refused to a non-root binding until slice 05. | No | One condition type for SQL and memory. |
| C13 | `Authenticator::signed_in_at_node`, beside `signed_in`, which now refuses a non-root binding (R35). | No | Core is the backstop behind the edge's list: a route a later slice forgets stays closed. |
| C14 | kn-edge's guard entries gain an optional target (`Option<Service>`), and `*` no longer matches a `_`-prefixed segment (R34). | No | The record route shapes match kn-notify's and kn-files' `/api/…` routes too. |
| C15 | Unique keys of `node` collections default to per node (R31), and `uniqueConstraints[].scope` is new. Existing keys are rebuilt per node by C10 (every row is at the root, so no existing pair changes meaning). The README said "an optional `perNode` scope" (tenant by default); §5 Q1 asks. | Yes | A tenant-wide `409` tells a writer at A1 that A2 holds the value: an existence leak across siblings. |
| C16 | New error codes: `TREE_SCOPE_IN_USE` (409), `ORG_NODE_READ_ONLY` (403); field codes `orgNodeNotInReach`, `referenceNotInReach`, `orgNodeFollowsMaster`; `IN_USE` and `ORG_NODE_NOT_ENFORCED` descriptions extended (§7). | Yes | One code per refusal a client can act on. |
| C17 | The database's `ON DELETE SET NULL` of a `LOOKUP` runs past the deleter's reach (R32): referential actions ignore row-level security. The alternative, clearing out-of-reach references through the pipeline, would need the deleter to see them. A dangling reference has no reader to protect. | No | Stated, not hidden: the only write across reach the platform makes. |
| C18 | A `node` → `tenant` change with records off the root is refused (R17, §5 Q3). | Yes | It would widen every node's reads to every record. |
| C19 | Reach ids are read once per request transaction (`core_org_tree::reach(tx)`), not cached across requests: a move commits closure rows that the next transaction must see (01 C3). | No | No cache to invalidate (rule 3). |
| C20 | The spike's folder `spikes/p9-00-closure-rls/` is deleted in the implementation PR (spec 00 §2.8); `RESULT.md`'s numbers move into this spec's §6 citations by name. | No | The spike's code is not production code. |

### The shape

**kn-db.**

```rust
pub enum NodeBinding { Node(Uuid), Root(&'static str) }   // constructors: node(id), root(label)
impl Db {
    pub async fn begin_tenant(&self, scope: &TenantScope, node: NodeBinding) -> Result<TenantTx, DbError>;
    pub async fn begin_tenant_read(&self, scope: &TenantScope, node: NodeBinding) -> Result<TenantTx, DbError>;
}
impl TenantTx { pub fn node(&self) -> Uuid; pub fn is_root(&self) -> bool; }
```

The binding message becomes:
`{begin}; SELECT set_config('app.current_tenant_id', $t, true), set_config('app.current_org_node', $n, true), set_config('statement_timeout', …), set_config('idle_in_transaction_session_timeout', …); SET LOCAL ROLE kn_org_root` — the last statement only when `$n = $t`. Both ids are rendered from validated `Uuid`s, as today. The README's two `BEGIN` messages are updated and `begin_is_one_message` still pins one message.

`policy.rs` owns: `ORG_NODE_SETTING`, `ROOT_ROLE`, `TreeScope { Node { up: bool }, Tenant }`, `tree_policies(scope) -> Vec<PolicyDef>` (name, command, `TO`, using, check), and `reach_expression`/`point_probe` used by core's renderer (one text for both). kn-core's renderer takes the probe from kn-db, so the policy and the predicate cannot drift (`policy::tests::predicate_and_policy_share_text`).

**kn-core.** `core_org_tree::reach(tx, up) -> Reach` (`SELECT descendant_id … LIMIT K+1`; `up` adds the ancestors, at most 12, 01 R12). `Caller::node()`. `read_scope` and `cedar_access` add `Condition::Reach`. The write pipeline gains a placement step after authorization and before validation: stamp or check `orgNode` (R24, R29), lock the node (R25), and after validation the reference probe (R28). The collection definition writer handles `treeScope`/`treeReads` (R13, R14, R17) and calls `ReplaceTreePolicies`. The node delete guard (R30) runs in `core-org-tree`'s delete, after its existing checks.

**Migrations.** kn-core's next migration creates `kn_org_root`, grants it, sets the default privileges and grants it to existing pinned logins; `create-org-tree-roots` and `create-root-assignments` are unchanged. `reconcile-collection-tables` (C10) runs after them. kn-identity, kn-notify and kn-files have no migration: their tables are exceptions (R12).

## 4. Not in this slice

| Item | Where |
|---|---|
| `x-kn-tree` on every operation, the lint, core's refusal on `root-only` by tag | slice 04 (C13's scan test is the interim) |
| Search documents' node, realtime's reach check, `_aggregate`, metrics, history, list views, exports for a non-root binding | slice 05 (refused until then, R36) |
| A node on jobs, flows, approvals, consumers, events, the outbox, kn-files attachments, kn-mcp, the audit log | slice 06 (root-labelled until then, R38) |
| Users, profiles and assignments managed from a node; `org-assignments` with a reach policy | slice 07 (`root` until then) |
| Domains mapping a guest to a node | slice 10 (§5 Q2) |
| A filter for "records under node X" (`filter[orgNode][under]`) | not planned: a root caller switches to X (design call 12) |
| Re-checking incoming references when a record moves (a record at A that another record at A1 references, moved to A2) | not checked: the referencing record keeps a reference its node no longer sees, which reads as a missing record. Node moves (01 R11) never touch records. Stated as a limit. |
| Auto-number gaps across nodes | an auto-number sequence is tenant-wide (spec p2/05): a writer sees that numbers were used elsewhere, not by what. Stated as a limit. |
| An owner lookup to `users` reveals whether a user id exists | R28 checks `root` targets as today; slice 07 limits the user directory. |

## 5. Open questions

Product calls only, each with a recommendation. Design calls are made above.

1. **Q1 — Unique keys on tree-scoped collections: per node or tenant-wide by default?**
   Per node (C15, R31): two customers may each hold invoice number 1001, and a writer at A1 is never
   told that A2 holds a value. Tenant-wide stays available per key (`scope: tenant`), documented as
   telling every writer that the value exists somewhere in the tenant. The README's design call 5
   said "an optional `perNode` scope", that is tenant-wide by default. **Recommendation: per node by
   default.**
2. **Q2 — Which node does a guest (an unauthenticated caller of a `guest` route, spec p2/25) read
   at?** The root, as today, through `NodeBinding::root("guest")`, until slice 10 maps a domain to a
   node. Guest routes stay what each tenant published for its whole tenant. **Recommendation: the
   root until slice 10.**
3. **Q3 — May a collection change from `treeScope: node` to `tenant` while records sit at other
   nodes?** It would make every record readable by every node. **Recommendation: refuse with `409
   TREE_SCOPE_IN_USE`** (R17); the admin moves the records to the root first, which is a deliberate
   act per record.

## 6. Test map

DB tests are `#[sqlx::test]` against the test cluster (`scripts/test-db.sh up`); kn-db's in
`crates/kn-db/src/tests.rs`, kn-core's in the crate that owns the code. Black-box cases are in
`acceptance/org-tree/tests/reach.spec.ts`, `placement.spec.ts` and `surface.spec.ts`, tagged
`forSlice('p9/03')`.

| Rule | Test |
|---|---|
| R1 | kn-db `tests::binding::node_is_set_in_the_binding_message`, `begin_is_one_message` (updated), `empty_node_matches_no_row`, `no_constructor_without_a_node` (trybuild `tests/ui/fail/tenant_tx_without_node.rs`) |
| R2 | kn-db `tests::binding::node_and_is_root_answer_the_binding`; kn-core `core_authz::caller::tests::node_binding_comes_from_the_assertion` |
| R3 | kn-db `tests::binding::root_binding_takes_the_root_role`, `other_binding_keeps_the_app_role`, `role_is_picked_from_the_ids_alone` |
| R4 | kn-db `tests::binding::ddl_finish_restores_the_root_role`, `narrow_restores_the_bound_role`, `narrow_for_apply_restores_the_bound_role`, `reset_to_tenant_restores_the_bound_role`, `export_narrow_restores_the_bound_role` |
| R5 | kn-db `migrate::tests::role_contract_refuses_a_root_role_with_bypassrls`, `…_that_is_a_member_of_the_app_role`, `…_with_missing_grants`, `…_with_extra_grants`; `serve_refuses_a_bad_root_role`; kn `serve::tests::pinned_login_can_take_the_root_role` |
| R6 | kn-db `tests::ddl::new_data_schema_tables_are_granted_to_the_root_role` |
| R7 | kn-db `tests::reach::sibling_rows_are_hidden`, `ancestor_rows_are_hidden`, `write_outside_reach_is_refused`, `move_out_of_reach_is_refused`; spike 00 R1–R16 repeated as `tests::reach::spike_r<n>_…` against kn-db's policy texts (each spike case by its number) |
| R8 | kn-db `tests::reach::root_reads_every_node`, `root_cannot_write_a_node_of_another_tenant`, `root_cannot_write_a_missing_node` |
| R9 | kn-db `tests::reach::down_and_up_reads_ancestors`, `down_and_up_cannot_update_or_delete_an_ancestors_row`, `down_and_up_writes_down_only`; case `reach.spec.ts` "down-and-up reads the ancestor's record, read-only" |
| R10 | kn-db `tests::reach::tenant_table_is_read_by_every_node`, `tenant_table_is_written_only_by_root`, `tenant_table_rows_sit_at_the_root`; case `reach.spec.ts` "a tenant collection is read by every node and written only at the root" |
| R11 | kn-db `ddl::tests::replace_tree_policies_renders_each_set`; `tests::ddl::replace_tree_policies_swaps_under_the_lock` |
| R12 | kn-db `testing::tests::check_catalog_names_every_violation` (cases for convention 8 and the widened 4); kn-core `schema::tests::catalog` (every table tree-scoped or excepted), kn-identity, kn-notify, kn-files' catalog tests |
| R13 | kn-core `core_metadata::tree_scope::tests::user_collection_refuses_root`, `system_scope_is_immutable`; DB `packaged_system_collections_are_root`; case `surface.spec.ts` "a collection's tree settings default to node and down" |
| R14 | kn-core `core_metadata::tree_scope::tests::tree_reads_needs_node_scope`; case `surface.spec.ts` "a collection's tree settings default to node and down" |
| R15 | kn-core DB `records_it::org_node::column_and_index_on_every_user_table`; kn-db `ddl::tests::add_org_node_column_renders` |
| R16 | case `reach.spec.ts` "the root sees each record's orgNode"; kn-core `core_api::records::tests::org_node_operators`, `include_org_node_is_refused`, `org_node_is_reserved` |
| R17 | case `surface.spec.ts` "treeScope node to tenant is refused while records sit off the root"; kn-core DB `tree_scope::changing_swaps_the_policies` |
| R18 | kn-core DB `reconcile::existing_tables_get_the_root_node`, `reconcile_is_rerunnable` |
| R19 | cases `reach.spec.ts` "a node reads its subtree", "a sibling subtree is invisible", "a descendant does not read its ancestor", "a get by id outside reach is 404" |
| R20 | kn-core `core_authz::read_scope::tests::reach_is_intersected_with_owner_scope`, `reach_above_k_is_a_subquery`, `root_adds_no_condition`; DB `records_it::reach::array_and_subquery_agree` |
| R21 | kn-core DB `records_it::reach::predicate_alone_isolates` (every record statement under `predicate_only_tx` with a non-root node: list, count, get, update, delete, include) |
| R22 | kn-core DB `records_it::reach::collection_statements_are_unnamed` (no `pg_prepared_statements` row after a list) |
| R23 | case `reach.spec.ts` "an include leaves out-of-reach records out"; kn-core `includes::tests::root_collection_include_is_refused_off_root` |
| R24 | cases `placement.spec.ts` "a create is stamped with the active node", "a create below the active node", "a create outside reach is refused"; `reach.spec.ts` "a tenant collection is read by every node and written only at the root" |
| R25 | kn-core DB `records_it::placement::create_waits_for_a_node_delete`, `node_delete_sees_a_concurrent_create` |
| R26 | cases `placement.spec.ts` "a move within reach", "a move out of reach is refused", "a sibling's record cannot be changed or deleted" |
| R27 | cases `reach.spec.ts` "down-and-up reads the ancestor's record, read-only", "a tenant collection is read by every node and written only at the root" |
| R28 | cases `placement.spec.ts` "a reference outside the writer's reach is a missing record", "a reference the record's node cannot see is refused"; kn-core DB `records_it::placement::fk_does_not_see_rls` (the probe is the check) |
| R29 | kn-core DB `records_it::placement::child_takes_the_masters_node`, `child_cannot_move_alone`, `master_move_moves_children` |
| R30 | case `placement.spec.ts` "a node holding records cannot be deleted"; kn-core DB `org_tree::delete::guard_names_dependants` |
| R31 | case `placement.spec.ts` "unique per node"; kn-core DB `records_it::unique::tenant_scope_is_tenant_wide`, `move_into_a_holding_node_conflicts`; kn-db `ddl::tests::unique_key_scope_renders` |
| R32 | kn-core DB `records_it::cascade::cascade_stays_in_reach`, `lookup_set_null_crosses_reach` |
| R33 | kn-core DB `records_it::hooks::hook_reads_see_only_reach`; `core_wasm::tests::records_get_is_scoped` |
| R34 | kn-edge `tree_guard::tests::record_routes_open_for_core_only`, `underscore_segments_stay_closed`; cases `surface.spec.ts` |
| R35 | kn-core `core_authz::caller::tests::signed_in_refuses_a_non_root_binding`, `scan::signed_in_at_node_callers`; case `surface.spec.ts` "root collections are refused off the root" (`collection-definitions`) |
| R36 | cases `surface.spec.ts` "root collections are refused off the root", "_aggregate is refused off the root" |
| R37 | kn-core's existing suites (unchanged apart from `orgNode`); case `reach.spec.ts` "the root sees each record's orgNode" |
| R38 | `scan::root_bindings` in kn-core, kn-identity, kn-notify, kn-files, kn-sdk-rust (`kn-jobs`, `kn-audit`) |
| R39 | `scan::request_handlers_bind_the_caller` in kn-core |
| C3 | review (CLAUDE.md diff in the PR) |
| C4 | kn-core `core_authz::cedar::tests::bundle_is_unchanged` (schema snapshot) |
| C6 | kn-core `settings::tests::reach_array_max_is_a_platform_setting` |
| C9, C10 | kn-db `ddl::tests::*` per op; kn-core DB `reconcile::*` |
| C14 | kn-edge `tree_guard::tests::target_limits_an_entry` |
| C16 | kn-protocol `scripts/org-tree-contract.test.mjs` (the codes and their slices) |
| C20 | the implementation PR's diff |

Timing: spike 00's binding cost, list, count and by-id cells are rerun once against kn-db and core
with the spike's data shape (the `#[ignore]`d `records_it::reach::timing_matches_the_spike`, in the
nightly job); a miss beyond the spike's accepted costs (00 → Q3, Q5) is a finding for Craig, not a
silent pass.

## 7. Contracts touched

- `kn-protocol/schemas/metadata/collection-definition.v1.schema.json`: `treeScope` (`node`,
  `tenant`, `root`; default `node`), `treeReads` (`down`, `down-and-up`; default `down`); the
  system relationship `orgNode`; `orgNode`/`org_node_id` reserved.
- `kn-protocol/schemas/metadata/unique-constraints.v1.schema.json`: `scope` (`node`, `tenant`;
  default `node`, §5 Q1).
- `kn-protocol/schemas/metadata/package.v1.schema.json`: a system collection's `treeScope`.
- `kn-protocol/openapi/core/` records and collections: the `orgNode` relationship, its filter
  operators, `treeScope`/`treeReads`, and the new errors on the record routes.
- `kn-protocol/errors.yaml`: `TREE_SCOPE_IN_USE`, `ORG_NODE_READ_ONLY`, field codes
  `orgNodeNotInReach`, `referenceNotInReach`, `orgNodeFollowsMaster`; `IN_USE` (R30) and
  `ORG_NODE_NOT_ENFORCED` (R34–R36) descriptions; `UNIQUE_VIOLATION` names the scope.
- `kn-protocol/scripts/org-tree-contract.test.mjs`: the new codes.
- kn-core's platform settings: `org-tree.reach-array-max` (integer, 64–65536, default 2048).

## 8. Docs to update

- Root `CLAUDE.md` rule 4 (C3, the text in §3); its pitfall on a sentinel tenant also names the
  node.
- `kn-sdk-rust/CLAUDE.md`: kn-db's package-map row (`NodeBinding`, the root role, `policy.rs`'s
  tree policies, the new `DdlOp`s, convention 8), the "Tenant SQL stays in kn-db" idiom
  (`app.current_org_node` joins the guarded names), "One message per `begin_*`", and a "P9/03"
  section listing the public API changes (every `begin_tenant` caller changes).
- `kn-sdk-rust/crates/kn-db/README.md`: the two `BEGIN` messages.
- `kn-core/CLAUDE.md` and `kn-core/docs/schema.md`: `org_node_id`, `no_<t>`, the policies,
  `treeScope`/`treeReads`, the exception lists, `ROOT_BINDINGS`.
- `kn-edge/CLAUDE.md`: the guard's new entries and target.
- `inventory/features.yaml` `core.authz.org-reach`: note "p9/03 built: records" (stays `planned`
  until slices 04–06).
- `specs/p9/README.md`: slice 03's row; design call 3's Cedar entity replaced by C4; design call 5's
  `perNode` by R31 and §5 Q1's answer.
- `acceptance/org-tree/README.md`: the new files, environment and inventory rows.
- `CLAUDE.md` → Spec workflow is unchanged.

**Security paths** (`.github/security-paths.yaml`, each with this spec): kn-db's `src/tx.rs`,
`src/policy.rs`, `src/ddl.rs`, `src/security.rs`, `src/export_snapshot.rs`, `src/migrate.rs` and
`src/testing.rs` (the catalog check); kn-core's `core-query`'s scope and grammar (`scope.rs`,
`grammar.rs`), the write pipeline's placement and reference steps, `core-metadata`'s tree scope,
`core-org-tree` (already listed whole by slice 01), the role migration, and each service's
`ROOT_BINDINGS` scan test. `core-authz/src/read_scope.rs` and kn-edge are listed already.

**Deleted in the implementation PR:** `spikes/p9-00-closure-rls/` (C20).

## 9. Reviewer bot

Pending: the reviewer bot reviews this spec and its cases on the spec's PR; each finding is answered
here.
