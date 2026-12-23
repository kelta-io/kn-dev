# P9.03 — Data-plane enforcement

> **Status:** ✅ Built (2026-12-13, the implementation PR). Craig decided §5 Q1–Q3 as recommended
> ("accept all seven", 2026-12-13): unique keys per node by default, a guest at the root until
> slice 10, and `409 TREE_SCOPE_IN_USE` for a `node` → `tenant` change with records off the root.
> The reviewer bot reviewed it at `3068523f9` (3 blockers, 11 should fix, 9 nits); every finding
> is answered (§9). Every rule of §6 has its test; one open question the build answered is
> R39's channel: a native module's route call carries the caller's `org_node` and
> `org_assignment` in the signed `caller` claim (kn-protocol `module/openapi.yaml`), never on a
> call to an `http` module.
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
> [`RESULT.md`](https://github.com/kelta-io/kn-dev/blob/f59a0b2768d4be8c6c5d99651c9547eb2da51600/spikes/p9-00-closure-rls/RESULT.md) → "The shape the slices build"); this
> spec does not re-decide it.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "01
R<n>" and "02 R<n>" are slices 01's and 02's rules; "00 E2", "00 C6" and the like are the spike's.
C1–C21 are this spec's changes (§3). R12a was added after the reviewer bot's review and sits in its section out of order. The **bound node** is the node a `TenantTx` was opened with;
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
  every other route refuses it (`403 ORG_NODE_NOT_ENFORCED`): today only the edge does (02 R28),
  and this slice adds the same refusal in kn-core behind it (R35);
- **CLAUDE.md rule 4's amendment** (C3, design call 2).

## 2. Behavior

The rules a black-box or DB test can check. **Reference** names where today's Kelta does the job,
or "—" when it has no such job.

### Binding the node (kn-db)

| # | Rule | Reference |
|---|---|---|
| R1 | Every `TenantTx` is opened with a node: `begin_tenant(&scope, binding)` and `begin_tenant_read(&scope, binding)` take a `NodeBinding`, and so does every other constructor that ends in a `TenantTx` (`SecurityPreparationAuthority::begin_preparation`/`begin_apply`, the view authorities, `ExportSnapshotAuthority::begin_fenced`/`begin_budgeted`); no constructor takes none. The binding message sets `app.current_org_node` with `set_config(…, true)` in the same `SELECT` as `app.current_tenant_id` (still one message, `begin_is_one_message`); a preparation's or export's narrowing sets both in its reset message. There is no sentinel node: an empty `app.current_org_node` matches no row of any reach policy, and an unparsable one fails the statement (`22P02`); kn-db only ever renders a `Uuid`. | — |
| R2 | `NodeBinding::node(id)` binds a verified caller's node and is called only where a `Caller` (kn-core `core_authz::caller`, and each service's equivalent) or a verified `kn_service::assertion::Binding` is turned into one; `NodeBinding::root(label)` binds the tenant's root for a path with no caller, `label` a `&'static str` that names the path. kn-db sits below kn-service, so it cannot take the verifier's type: each service's scan test (R38) lists every call site of **both** constructors, so a `NodeBinding::node(tenant_id)` outside the caller module (a root binding with no label) fails it. `TenantTx::node()` and `TenantTx::is_root()` answer the bound node. | — |
| R3 | When the bound node equals the tenant id, the binding message also runs `SET LOCAL ROLE kn_org_root`; otherwise the transaction keeps the application role. kn-db decides this in one function (`binding_role(tenant, node)`) from the two ids alone; no caller passes a role. | — |
| R4 | Every place that changes the role inside a `TenantTx` restores the **bound** role, not the session's: `DdlSession::finish`, `security.rs`'s `narrow`, `narrow_for_apply` and `reset_to_tenant`, and `export_snapshot.rs`'s `ExportPreparingRead::narrow`. A root-bound transaction is `kn_org_root` again after each; a non-root one is the application role. The checks that today compare `current_user` with `session_user` after a narrowing (`security.rs`, `export_snapshot.rs`) compare it with `binding_role()` and `app.current_org_node` with the bound node. Config apply, its plans and exports are root-only (R35), so their callers pass the caller's root binding. | — |
| R5 | `kn_org_root` is `NOLOGIN NOSUPERUSER NOBYPASSRLS NOINHERIT NOCREATEROLE NOCREATEDB`, is not a member of the application role, and the application role is its only member. Like every role it is provisioned outside migrations (p1/02 C18: `kn_platform` is `NOCREATEROLE` and cannot create or grant a role), by every provisioning path: `compose/postgres/10-kelta-next.sh`, `.github/actions/test-services`, `rust-ci.yml`'s service setup, kn-db `testing.rs`'s test cluster, `kn-identity/conformance/run.sh`, the managed cluster's roles and spec p8/01's `scripts/tenant-database-init.sql`. `kn migrate`'s role contract (which runs before any migration) and `serve`'s schema check refuse a database where the role is missing, has another attribute or member, or is a member of the application role. Pinned tenant logins (`tenant_db_role`, p1/02 Q3) never run kn-db's binding and are not members. Nothing is in production, so an existing development database is re-provisioned (`docker compose down -v`). | — |
| R6 | `kn_org_root` holds exactly the application role's privileges: every schema `USAGE`, table, sequence and function grant the application role has, and none it lacks (kn-core `0077`'s revoked writes on `tenant_module_dead_letter` stay revoked). A kn-db post-migrate step, `mirror-app-grants`, which every service's `migrate` appends (kn-core, kn-identity, kn-notify, kn-files), compares the two roles' grants (`aclexplode`) on every schema it owns and grants or revokes the difference; default privileges `FOR ROLE kn_platform` name `kn_org_root` beside the application role for tables, sequences, functions and schemas, so a data schema a DDL session makes later is covered. `protect_history` revokes from both roles. The role contract and `serve` refuse a database where the two differ. | — |

### The policies (kn-db `policy.rs`)

The texts are spike 00's, with `<tenant>` the C6 expression
`(SELECT COALESCE(kn_pinned_tenant(), NULLIF(current_setting('app.current_tenant_id', true), '')::uuid))`
and `<node>` `(SELECT NULLIF(current_setting('app.current_org_node', true), '')::uuid)`. `<app role>`
is rendered as the `session_user` of the session that creates the policy, the same name the default
privileges grant to (p1/02: the role `DATABASE_URL` names).

| # | Rule | Reference |
|---|---|---|
| R7 | A `node`-scoped table (R13) carries, besides `tenant_isolation`, the restrictive policy `org_node_reach` `FOR ALL TO <app role>`: `USING (org_node_id IN (SELECT c.descendant_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node>))` (00 E2) and `WITH CHECK (EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.ancestor_id = <node> AND c.descendant_id = org_node_id))` (00 E1, C7). For standard node tables, the read policy renders the equivalent point probe with the stable node setting visible to the planner, allowing point statements to use the index and larger reads to hash the reach. It is `TO` the application role only, so a root binding reads with `tenant_isolation` alone (00 C10). | — |
| R8 | The same table carries two restrictive policies `TO kn_org_root`: `org_node_root_insert` `FOR INSERT WITH CHECK (<E1>)` and `org_node_root_update` `FOR UPDATE USING (true) WITH CHECK (<E1>)`. With the root bound, E1 holds for every node of the tenant and for no node of another tenant or none: a root writer cannot write an `org_node_id` that is not a node of its tenant. | — |
| R9 | A `node`-scoped table with `treeReads: down-and-up` has `org_node_reach`'s `USING` widened to the reach **or** an ancestor of the bound node: `… OR org_node_id IN (SELECT c.ancestor_id FROM public.org_node_closure c WHERE c.tenant_id = <tenant> AND c.descendant_id = <node>)`. Its `WITH CHECK` stays E1 (down only), and two more restrictive policies `TO <app role>`, `org_node_reach_update` `FOR UPDATE USING (<E1 with the stable node setting visible to the planner>)` and `org_node_reach_delete` `FOR DELETE USING (<E2>)`, keep an ancestor's rows read-only. | — |
| R10 | A `tenant`-scoped user table (R13) carries no `org_node_reach`; it carries `org_node_shared`, restrictive `TO <app role>`, `FOR INSERT WITH CHECK (false)`, plus `org_node_shared_update` `FOR UPDATE USING (false)` and `org_node_shared_delete` `FOR DELETE USING (false)`: every binding reads it, only a root binding writes it. Its rows sit at the root by a table constraint, `ck_<t>_root` `CHECK (org_node_id = tenant_id)` (the root's id is the tenant's), which the DDL session adds with the policy set; `TO kn_org_root`, `org_node_root_insert` and `org_node_root_update` keep E1. | — |
| R11 | Each table's policy set is a function of its `(treeScope, treeReads)` (`policy::tree_policies(scope, reads)`), and kn-db renders it; no service writes a policy text. A policy change is a DDL session op (`ReplaceTreePolicies`, C9), so a `treeScope` or `treeReads` change swaps the set under the tenant's DDL lock. | — |
| R12a | Every tree policy names exactly the current application role or `kn_org_root` (`pg_policy.polroles`). `serve`'s schema check and the role contract refuse a database where one does not: a changed `DATABASE_URL` login would otherwise run with no reach policy at all. Spec p8/01's login rotation must re-target the policies (`ALTER POLICY … TO`) before the old login goes; that spec gains the step. | — |
| R12 | `check_catalog` gains convention 8, `TreeScoped`: every tenant table either has `org_node_id uuid NOT NULL`, its `no_<t>` index and exactly one of R7–R10's policy sets, or is an `Exception` with convention `TreeScoped` and a reason. Convention 4 (`OnePolicyForm`) accepts these policies beside `tenant_isolation` and still refuses any other. kn-core passes one generated exception per system collection with `treeScope: root` ("refused to a non-root binding at the API, R36") and a hand-written list for its other tables (closure, queues, outbox, settings, search, history, …), each with its reason; kn-identity, kn-notify and kn-files list theirs. | — |

### Collections and the `orgNode` field

| # | Rule | Reference |
|---|---|---|
| R13 | A collection definition has `treeScope`: `node` (the default for a user collection: rows belong to nodes), `tenant` (shared reference data: every binding reads it, a root binding writes it, every row sits at the root) or `root` (system collections only: only a root binding reaches it through the API); spec 05 R26 adds `root-write` (system collections only: every binding reads it, a root binding writes its shared rows). A user collection never takes `root` (`400 enum` at `/data/attributes/treeScope`); a system collection's value comes from its package and cannot be changed through the API (`400 immutable`). Every packaged system collection is `root` in this slice. | — |
| R14 | A collection definition has `treeReads`: `down` (default) or `down-and-up` (descendants also read an ancestor's records, read-only). It applies only to `treeScope: node`: on a `tenant` or `root` collection it is `null`, and a value is `400 notApplicable` at `/data/attributes/treeReads`; a change to `tenant` sets it `null`, a change to `node` sets it `down`. | — |
| R15 | Every user table has the system column `org_node_id uuid NOT NULL` with no default, and the index `no_<t>` on `(tenant_id, org_node_id, created_at, id)` (00 → node-order index). It has no foreign key (spec p2/12's reason: a key from every data table into `public` makes `public` DDL wait on every tenant's writes); R24 and R25 keep it pointing at a node. | — |
| R16 | Every record of a user collection serves the to-one relationship `orgNode` (`{type: "org-nodes", id}`), to every caller that can read the record. It is a reserved field name (`400 reserved` on a field named `orgNode`, `orgNodeId` or `org_node_id`). The list route filters on it with `filter[orgNode][eq]`, `[neq]` and `[in]`; any other operator is `400 INVALID_QUERY`, and `sort=orgNode` is `400 INVALID_QUERY`. `include=orgNode` is refused (`400 INVALID_QUERY`): `org-nodes` is a `root` collection (R13). The store's image of a record carries `org_node_id`. | — |
| R17 | A changed `treeScope` from `node` to `tenant` while any record of the collection sits at a node other than the root answers `409 TREE_SCOPE_IN_USE` (`meta.records`: how many) and changes nothing (§5 Q3, decided). It is decided by the swap itself: the DDL session adds R10's `ck_<t>_root`, which Postgres validates under the table's `ACCESS EXCLUSIVE` lock, so a create that commits at A1 during the change either lands before (and the check fails) or waits; the failure is mapped to `TREE_SCOPE_IN_USE` and counted for `meta.records`. `tenant` to `node` is allowed: every record stays at the root. A change of either side's `treeScope` or `treeReads` that would leave an existing reference breaking R28 answers `409 TREE_SCOPE_IN_USE` with `meta.references` (each field and its count) and changes nothing; otherwise a `treeReads` change is allowed. Each change swaps the table's policies in the definition's own transaction (R11). | — |
| R18 | When this slice is applied, every existing user table gets `org_node_id` set to its tenant's root for every row, the `no_<t>` index and the policies of its collection's `treeScope` (`node` for every existing user collection, `treeReads: down`), through `reconcile-collection-tables` (C10). Records that were tenant-wide stay visible exactly to root bindings, which is every binding that exists before this slice (fail closed, design call 5). | — |

### Reading

| # | Rule | Reference |
|---|---|---|
| R19 | A non-root binding lists, counts and gets only the records of its reach in a `node` collection (and, with `down-and-up`, its ancestors' records too); a record of a sibling subtree or an ancestor (with `down`) answers as missing: absent from lists and counts, `404 NOT_FOUND` by id. A root binding reads every record of the tenant. | `CerbosAuthorizationService` (profile and owner only) |
| R20 | Every `ReadScope` of a non-root binding carries a reach condition, `Condition::Reach`, intersected with every other row condition (Cedar's residual, owner scope, personal and removed rows, approvals, read-through). It is `Reach::Nodes(ids)`, rendered `org_node_id = ANY($ids)`, when the reach (with `down-and-up`, plus its ancestors) holds at most `org-tree.reach-array-max` nodes (a platform setting, default 2048, 00 A2); above that `Reach::Subtree { node, up }`, rendered as R7's (or R9's) subquery (00 A1). The ids are read in the request's own transaction. A root binding adds no condition at all: its `rows` stay as they are (`None` when nothing else narrows), so `ReadScope::is_all()` and the cascade's narrowed check are unchanged for root (R37). | — |
| R21 | A by-id statement (get, update, delete, the write's lock and re-read, an include's fetch by ids) of a non-root binding carries the point probe `EXISTS (SELECT 1 FROM public.org_node_closure c WHERE c.tenant_id = $tenant AND c.ancestor_id = $node AND c.descendant_id = org_node_id)` (with `down-and-up`, also its reverse for reads), not the array. Reach is decided in SQL only: in-memory evaluation (`eval`, `scope::in_scope`) answers a `Reach` condition as satisfied for an image that a reach-scoped statement returned, and every write path gets its image that way (the lock statement carries the probe), so a reach above K updates and deletes as one below it. kn-db's `TenantTx::node_predicate` (beside `tenant_predicate`, `predicate.rs`) gives the same probe to `core-metadata`'s `store.rs` (`push_where`), so the pipeline's own reads (`find`, `find_by`, `find_in`, `exists`, `unique_taken`, `lock_no_key`, `count_matching`, `list`, the cascade plan, hierarchy walks) carry it too; a root binding adds nothing. Under `predicate_only_tx` (RLS off) every statement of the record engine and the pipeline still returns only the reach. | — |
| R22 | The record list, count and include statements of a `node` collection are sent unnamed (sqlx `persistent(false)`, 00 C8), for every binding: a cached generic plan would freeze one reach's estimate for every other. | — |
| R23 | `include` follows the same scope: an included record outside the reach is left out as it is today for a record the caller cannot read (the relationship's `data` keeps the id; by R28 such an id can only be one a reader of the record may know, a target the record's readers all read, so the case is a record moved since or a node that moved); an include path through a `root` collection is `400 INVALID_QUERY` for a non-root binding, as for a collection the caller's profile cannot read. | p2/03 include rules |

### Writing

| # | Rule | Reference |
|---|---|---|
| R24 | A create in a `node` collection without `orgNode` is placed at the bound node. A create that names `orgNode` must name a node of the writer's reach (down only, even with `down-and-up`); otherwise `400 orgNodeNotInReach` at `/data/relationships/orgNode`. A node that does not exist, is in another tenant or is out of reach gets the same answer. A create in a `tenant` collection is placed at the root, and an `orgNode` other than the root is `400 orgNodeNotInReach`. | — |
| R25 | A create or a move locks the target node row (`SELECT … FROM public.org_node WHERE … FOR KEY SHARE`) before it writes, so a node delete running at the same time either sees the record (R30) or waits; a lock that finds no row (the node was deleted first) answers `400 orgNodeNotInReach`. A suspended node (01 R14) is a valid target. | — |
| R26 | A move is an update that changes `orgNode`. The new node must be in the writer's reach (`400 orgNodeNotInReach`); the record itself must be in reach (else `404`, R19), so both ends are within reach (design call 6). A record of a sibling subtree or out of reach answers `404` to `PATCH` and `DELETE`. | — |
| R27 | A write of a record a non-root binding reads only through `down-and-up` (an ancestor's) answers `403 ORG_NODE_READ_ONLY` to `PATCH` and `DELETE`; a write of a `tenant` collection by a non-root binding answers `403 ORG_NODE_READ_ONLY` too. The RLS policies (R9, R10) refuse the same writes if the pipeline missed them. | — |
| R28 | A reference (a `LOOKUP` or `MASTER_DETAIL` value, and a derive lookup, p8/16) must name a record that **every node that can read the referencing record** can read, so neither the id nor a value copied through it reaches a reader who cannot see the target. For a referencing record at N: in a `down` collection the target is a `down` or `down-and-up` record in N's reach, a `down-and-up` record at an ancestor of N, or a `tenant` record; in a `down-and-up` collection the target is a `down-and-up` record at N or an ancestor of N, or a `tenant` record; in a `tenant` collection the target is a `tenant` record. A reference to a `root` collection's record (an owner lookup to `users`) is checked as today. The write pipeline probes it in the write's transaction; the foreign key alone does not, because Postgres's referential checks ignore row-level security. A target outside the writer's reach answers `400 reference` at `/data/relationships/<field>` (the same detail and meta as a missing record, p1/03 R16). A target the writer reads but the rule refuses (a writer at A placing a record at A1 with a reference to A2's record) answers `400 referenceNotInReach` at `/data/relationships/<field>`, with `meta.field`. A move re-checks the record's outgoing references from the new node. | `DefaultValidationEngine` (existence only) |
| R29 | A `MASTER_DETAIL` field is accepted only between collections with the same `treeScope` and `treeReads` (`400 treeScopeMismatch` at `/data/attributes/fieldType` on the field write otherwise; a `MASTER_DETAIL` to a `root` collection is refused the same way), so a rollup's master and children have the same readers. A child sits at its master's node: a create takes the master's node, and a direct move of a child is `400 orgNodeFollowsMaster` at `/data/relationships/orgNode`. A create's `master` reference is judged first (`400 reference` when it is missing or out of the writer's reach); then an `orgNode` that differs from the master's is `400 orgNodeFollowsMaster`; a create under an ancestor's `down-and-up` master is `403 ORG_NODE_READ_ONLY` (the writer could not place a record at that node, R24, R27). A master's move moves its children (and theirs) in the same transaction as pipeline updates (history, events and hooks as any update), collected like the delete cascade and bounded by the same setting, `query.cascade.max-records` (`409 CASCADE_TOO_LARGE`, nothing moved). | — |
| R30 | A delete of an org node (01 R13) while a record of any `node` collection sits at it answers `409 IN_USE`, judged after `ORG_NODE_ROOT` and `ORG_NODE_HAS_CHILDREN` and after the node row's lock, together with 02 R6's assignments in one answer (assignments first): one probe per `node` table (`LIMIT 50` on `no_<t>`, stopping once 50 dependants are found), `meta.dependants` naming up to 50 as `{type: <collection>, key: <id>, path: "/orgNode"}` and `meta.dependantCount` the number found. Nothing is deleted, and `confirmDestructive` does not override it. | — |
| R31 | A unique key of a `node` collection has a scope: `node` (the default, §5 Q1 as decided: the index is on `(tenant_id, org_node_id, <columns>)`, so two nodes may hold the same value) or `tenant` (the index is on `(tenant_id, <columns>)`, today's). `uniqueConstraints[].scope` names it; a field's `uniqueConstraint: true` (the `fields` attribute; a field type entry's `unique` the same) is scope `node` (`DdlOp::CreateIndex { unique }` carries the scope, and its `uq_<t>_<c>` index includes `org_node_id`), and a field that must be unique tenant-wide is declared as a one-field `uniqueConstraints` item with `scope: tenant`. The validator (`store::unique_taken`, `key_taken`) filters by the key's scope, at the record's node (the target node on a move, which re-checks every `node`-scoped key): a duplicate it sees is `400 unique` at the field, and only a race reaches the index (`409 UNIQUE_VIOLATION`). On a `tenant` collection every row sits at the root, so the scope changes nothing. With `scope: tenant`, a non-root writer's validator sees only its reach (RLS), so a duplicate in reach is `400 unique` and one out of reach is `409 UNIQUE_VIOLATION`: the opt-in tells the writer that the value exists elsewhere, which its documentation says (§5 Q1, decided). | `DefaultValidationEngine` (tenant-wide only) |
| R32 | A delete's application cascade (`core-query` `cascade.rs`) sees only the rows of the deleter's reach. A `MASTER_DETAIL` child is always at its master's node (R29), so a cascade never leaves one node. The database's `ON DELETE SET NULL` of a `LOOKUP` clears referencing rows at any node, out of the deleter's reach included: it writes nothing of theirs but a reference to a record that no longer exists, and reads nothing (C17). | cascade (spec p2/08) |
| R33 | A write's hooks, validation rules, formula and derive reads, rollups and wasm extensions (`records::get`, `records::find`) run in the write's own transaction, under its binding: they read only the reach (RLS, and R21's predicate in `store.rs`). | — |

### The surface

| # | Rule | Reference |
|---|---|---|
| R34 | (Replaced by slice p9/04 R11, R12: the edge decides by the tag table, and the list is deleted.) kn-edge's `NON_ROOT_ROUTES` (02 R28) gains, for `Base::Root` routes whose target is `kn-core` only: `GET /api/*`, `POST /api/*`, `GET /api/*/*`, `PATCH /api/*/*` and `DELETE /api/*/*`, each with `slice: "p9/03"`. A `*` segment never matches a segment that starts with `_` (`_aggregate`, `_search`, …), and an entry with a target matches only a route of that target. | — |
| R35 | (Replaced by slice p9/04 R14, R15: core's tree gate decides by the tag, `Authenticator::tenant` refuses a non-root binding outside its admission, and `signed_in_at_node` and its scan are deleted.) kn-core refuses a non-root binding on every route except the record routes of R34 and 02 R28's core entries (`/api/me`, `/api/me/settings`, the shell's boot loads, `/api/me/org-assignments`): `Authenticator::signed_in` answers `403 ORG_NODE_NOT_ENFORCED` for a non-root binding, and only `Authenticator::signed_in_at_node` admits one. This is new in core (today only the edge refuses); a scan test lists every caller of `signed_in_at_node` (C13). | — |
| R36 | On the record routes, a non-root binding on a `root` collection (`/api/users`, `/api/profiles`, `/api/org-nodes`, …) answers `403 ORG_NODE_NOT_ENFORCED`, before any read; so do the record routes' subresources and query forms that a later slice scopes: `_aggregate`, `_search`, `_history`, `_diff`, `_revert`, record exports and list views' saved queries. Spec 05 opens `_aggregate`, `_search`, a record's `_history` and `_diff` (C6) and moves the `root` collection refusal into the access stage (05 A1); the collection's `_history` and `_revert` stay refused. | — |
| R37 | A root binding is unchanged everywhere: every route, every collection, `platform_admin` (02 R25). Every existing test that runs as a root binding passes unchanged, apart from the new `orgNode` relationship in records. | — |

### Paths with no caller

| # | Rule | Reference |
|---|---|---|
| R38 | A transaction with no verified caller binds the root with a label: jobs (`kn-jobs` worker), NATS consumers, outbox and migrate steps, internal routes that act for no user, flow runs, the guest (unauthenticated) routes (§5 Q2, decided: the root until slice 10), `Authenticator::signed_in`'s own lookup before the `Caller` exists, and kn-identity's, kn-notify's and kn-files' transactions on their own tables. Each service's scan test lists every `NodeBinding::root` label and every `NodeBinding::node` call site with its reason (`ROOT_BINDINGS`), and fails on an unlisted one. Slice 06 gives jobs, flows and consumers a node and shrinks the list. A root-labelled binding is an "all nodes" path that design call 2 did not foresee; it is listed in the README as a departure (§8). | — |
| R39 | A request that verifies a user's assertion binds that user's node: every `TenantTx` a request handler opens takes `NodeBinding::node` from the `Caller`, and so does an internal route that answers for a user's assertion (`/internal/modules/record-access`, which then answers `allowed` only inside that user's reach). A handler that opens one with `NodeBinding::root` while it has a caller is a scan-test failure unless the label is listed with its reason (the module service principal's calls bind its own root assignment through its `Caller`, not a label). | — |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | `TenantTx` carries a node; `begin_tenant`/`begin_tenant_read` take a `NodeBinding` (R1, R2). Every call site in kn-core, kn-identity, kn-notify, kn-files, kn-jobs and kn-audit changes in this PR. `predicate_only_tx` and `begin_tenant_as_platform` (tests) take a node too. | No | Design call 2: no transaction without a node, so no path forgets one. |
| C2 | The root role `kn_org_root` (R3, R5): provisioned beside `kn_platform` and the application role in every provisioning path, never by a migration (p1/02 C18); its grants mirrored by the post-migrate step `mirror-app-grants` (R6). | No | 00 C10, allowed by Craig on 2026-12-12: the root reads with no reach predicate, which a non-root role cannot. |
| C3 | **CLAUDE.md rule 4, amended** in this PR to read: "**Tenant isolation by type.** Tenant DB access takes a `TenantTx` (a transaction that ran `SET LOCAL app.current_tenant_id` and `app.current_org_node` in one message). There is no `TenantTx` without a node, and no sentinel tenant or node. Platform paths take a distinct `PlatformTx`. Cross-tenant work loops tenants, one `TenantTx` each; only platform infrastructure (`migrate`, the outbox relay, the job queue's claim) runs across tenants in one labelled `PlatformTx`, and a claimed job runs in its tenant's `TenantTx` (spec p3/01). A path with no verified caller binds the tenant's root with a labelled `NodeBinding::root`, listed with its reason in its service's scan test (spec p9/03 R38). Two scoped elevations set a role, both in kn-db and nowhere else: the DDL session (`TenantTx::ddl`, spec p1/07 Q4), and the root binding's `kn_org_root` (spec p9/03 R3), which kn-db picks from the bound node alone and which keeps its write checks." | No (agent guide) | Design call 2 names this the second closed exception; the rule must say so, or the next reader takes the role for a "run as platform" helper. |
| C4 | Reach is a row condition in `read_scope`, **not** a Cedar `OrgNode` entity (design call 3 said both). The profile is already the assignment's (02 R25), so Cedar already decides per node; what Cedar would add is "the resource's node is in the principal's reach", which is a row condition the database evaluates (R20) and the closure changes with every move. Putting the closure into Cedar's entity store would copy a moving table into every decision. Cedar's schema and bundle are unchanged. | No | The simplest sound design; design call 3's intent (intersection with the profile's grants) holds by R20. |
| C5 | A by-id statement carries a point probe (R21), not spike 00 C9's "no app predicate". 00 C9 relied on RLS alone for by-id; design call 3 requires the app predicate to hold alone under `predicate_only_tx`. One probe on the closure's primary key per row costs microseconds on a by-id statement. The same probe goes into `store.rs`'s `push_where`, and reach is never decided in memory (R21). | No | Defense in depth is a stated rule (design call 3); C9 was a timing choice for lists, which keep the array. |
| C6 | `org-tree.reach-array-max` is a platform setting (default 2048), not a constant: the spike measured 2048 on its hardware. | No | Rule 1: an operator may tune it without a deploy. |
| C7 | `treeScope` gains a third value, `root`, for system collections (R13). The README named `node` and `tenant` only, for user collections. System tables are read by core's own machinery inside every request (profiles, permissions, settings, metadata), so they cannot carry a reach policy without breaking core for a non-root binding; `root` makes them unreachable through the API instead, and slice 04's `x-kn-tree` and slices 05–07 open them one by one. | Yes: `treeScope` in collection definitions | Fail closed without breaking the platform's own reads. |
| C8 | The `orgNode` relationship on every record (R16). | Yes | Root and higher nodes need to see where a record sits; it is also the move's write. |
| C9 | New `DdlOp`s: `AddOrgNodeColumn` (the column, `NOT NULL` with a constant default of the tenant's root, then `DROP DEFAULT`, both in one session: a fast default, no rewrite), `CreateNodeOrderIndex` (`no_<t>`, `names::node_order`), `ReplaceTreePolicies { scope, reads }` (drops the table's tree policies and `ck_<t>_root`, then creates R7–R10's set) and `CreateUniqueKey`/`DropUniqueKey` and `CreateIndex { unique }` with a `scope` (`uc_<t>_<h>` hashes the scope too; `uq_<t>_<c>` with scope `node` includes `org_node_id`). | No | DDL stays the closed set (CLAUDE.md rule 4). |
| C10 | `reconcile-collection-tables` adds the column, the index and the policies to a table without them (R18), and rebuilds each unique key whose index differs from its scope; it is the step that runs this slice on existing tenants. Its report lines gain the actions `UPDATE` (a policy set or unique key rebuilt) beside `CREATE`, `ORPHANED` and `FAILED` (kn-protocol `reconcile-report-line.v1`). It refuses to finish, naming them, on an existing `MASTER_DETAIL` field R29 refuses (none exist: every existing collection is `node`/`down`, and a `MASTER_DETAIL` to a system collection is not allowed today). | No | One path for new and existing tables. |
| C11 | `OnePolicyForm` (convention 4) accepts the tree policies; convention 8 `TreeScoped` is new (R12). | No | Definition of done: every new tenant table is tree-scoped or says why. |
| C12 | The `Condition::Reach` variant in `core-query`'s grammar (`Nodes`, `Subtree { node, up }`), present only for a non-root binding. It is decided in SQL; `eval` treats it as satisfied for an image a reach-scoped statement returned (R21). Realtime, which evaluates events it did not read, gets no such image and stays refused to a non-root binding until slice 05 gives it its own check (spec 05 R19: the closure probe per event). | No | One condition type for SQL and memory. |
| C13 | `Authenticator::signed_in_at_node`, beside `signed_in`, which now refuses a non-root binding (R35). | No | Core is the backstop behind the edge's list: a route a later slice forgets stays closed. |
| C14 | kn-edge's guard entries gain an optional target (`Option<Service>`), and `*` no longer matches a `_`-prefixed segment (R34). | No | The record route shapes match kn-notify's and kn-files' `/api/…` routes too. |
| C15 | Unique keys of `node` collections default to per node (R31), and `uniqueConstraints[].scope` is new. Existing keys are rebuilt per node by C10 (every row is at the root, so no existing pair changes meaning). The README said "an optional `perNode` scope" (tenant by default); Craig decided per node by default (§5 Q1, 2026-12-13). | Yes | A tenant-wide `409` tells a writer at A1 that A2 holds the value: an existence leak across siblings. |
| C16 | New error codes: `TREE_SCOPE_IN_USE` (409), `ORG_NODE_READ_ONLY` (403); field codes `orgNodeNotInReach`, `referenceNotInReach`, `orgNodeFollowsMaster`; `IN_USE` and `ORG_NODE_NOT_ENFORCED` descriptions extended (§7). | Yes | One code per refusal a client can act on. |
| C17 | The database's `ON DELETE SET NULL` of a `LOOKUP` runs past the deleter's reach (R32): referential actions ignore row-level security. The alternative, clearing out-of-reach references through the pipeline, would need the deleter to see them. A dangling reference has no reader to protect. | No | Stated, not hidden: the only write across reach the platform makes. |
| C18 | A `node` → `tenant` change with records off the root is refused (R17; §5 Q3, decided). | Yes | It would widen every node's reads to every record. |
| C19 | Reach ids are read once per request transaction (`core_org_tree::reach(tx)`), not cached across requests: a move commits closure rows that the next transaction must see (01 C3). | No | No cache to invalidate (rule 3). |
| C20 | The spike's folder `spikes/p9-00-closure-rls/` is deleted in the implementation PR (spec 00 §2.8); `RESULT.md`'s numbers move into this spec's §6 citations by name. | No | The spike's code is not production code. |
| C21 | `MASTER_DETAIL` needs equal tree settings on both sides, and references follow "every reader of the record reads the target" (R28, R29), not design call 6's "visible from its own node". | Yes | Design call 6's rule lets a `down-and-up` or `tenant` record carry a sibling's id or derived values to readers who cannot see the target (reviewer bot B2). |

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

**kn-core.** `core_org_tree::reach(tx, up) -> Reach` (`SELECT descendant_id … LIMIT K+1`; `up` adds the ancestors, at most `quota.max-tree-depth`, 01 R16). `Caller::node()`. `read_scope` and `cedar_access` add `Condition::Reach`. The write pipeline gains a placement step after authorization and before validation: stamp or check `orgNode` (R24, R29), lock the node (R25), and after validation the reference probe (R28). The collection definition writer handles `treeScope`/`treeReads` (R13, R14, R17) and calls `ReplaceTreePolicies`. The node delete guard (R30) runs in `core-org-tree`'s delete, after its existing checks.

**Roles and migrations.** The provisioning scripts create `kn_org_root` and grant it to the application role (R5); no migration creates or grants a role. Each service's migration set adds the default privileges for `kn_org_root` (R6), and each service's `migrate` appends kn-db's step `mirror-app-grants`, kn-identity's, kn-notify's and kn-files' included: their transactions bind root (R38), so `kn_org_root` needs their schemas' grants. kn-core's `create-org-tree-roots` and `create-root-assignments` are unchanged; `reconcile-collection-tables` (C10) runs after them. kn-identity's, kn-notify's and kn-files' tables are `TreeScoped` exceptions (R12).

## 4. Not in this slice

| Item | Where |
|---|---|
| `x-kn-tree` on every operation, the lint, core's refusal on `root-only` by tag | slice 04 (C13's scan test is the interim) |
| Search documents' node, realtime's reach check, `_aggregate`, metrics, history, list views, exports for a non-root binding | slice 05 (refused until then, R36) |
| A node on jobs, flows, approvals, consumers, events, the outbox, kn-files attachments, kn-mcp, the audit log | slice 06 (root-labelled until then, R38) |
| Users, profiles and assignments managed from a node; `org-assignments` with a reach policy | slice 07 (`root` until then) |
| Domains mapping a guest to a node | slice 10 (§5 Q2, decided: a guest reads at the root until then) |
| A filter for "records under node X" (`filter[orgNode][under]`) | not planned: a root caller switches to X (design call 12) |
| Re-checking incoming references when a record moves (a record at A that another record at A1 references, moved to A2) | not checked: the referencing record keeps a reference its node no longer sees, which reads as a missing record. Node moves (01 R11) never touch records. Stated as a limit. |
| Auto-number gaps across nodes | an auto-number sequence is tenant-wide (spec p2/05): a writer sees that numbers were used elsewhere, not by what. Stated as a limit. |
| An owner lookup to `users` reveals whether a user id exists | R28 checks `root` targets as today; slice 07 limits the user directory. |
| Record-triggered flows and jobs act with the root's reach | A flow or job a non-root write starts runs root-labelled (R38) until slice 06 gives it the trigger's node: an automation that reads records by ids a user supplies could read past that user's reach. README wave 4 covers it: no non-root assignment holds real data until slices 05–07 are built. |

## 5. Open questions

For Craig: product calls only, each with a recommendation. Design calls are made above. All three
are decided as recommended: Craig, 2026-12-13, "accept all seven" (with slice 08's Q1–Q4).

1. **Q1 — Unique keys on tree-scoped collections: per node or tenant-wide by default?** ✅ Decided
   as recommended (Craig, 2026-12-13): per node by default, tenant-wide an opt-in per key (R31).
   Per node (C15, R31): two customers may each hold invoice number 1001, and a writer at A1 is never
   told that A2 holds a value. Tenant-wide stays available per key (`scope: tenant`), documented as
   telling every writer that the value exists somewhere in the tenant: a duplicate out of the writer's
   reach answers `409 UNIQUE_VIOLATION`, one in reach `400 unique` (R31). The README's design call 5
   said "an optional `perNode` scope", that is tenant-wide by default. **Recommendation: per node by
   default.**
2. **Q2 — Which node does a guest (an unauthenticated caller of a `guest` route, spec p2/25) read
   at?** ✅ Decided as recommended (Craig, 2026-12-13): the root until slice 10 (R38). The root, as today, through `NodeBinding::root("guest")`, until slice 10 maps a domain to a
   node. Guest routes stay what each tenant published for its whole tenant. **Recommendation: the
   root until slice 10.**
3. **Q3 — May a collection change from `treeScope: node` to `tenant` while records sit at other
   nodes?** ✅ Decided as recommended (Craig, 2026-12-13): refused with `409 TREE_SCOPE_IN_USE`
   (R17). It would make every record readable by every node. **Recommendation: refuse with `409
   TREE_SCOPE_IN_USE`** (R17); the admin moves the records to the root first, which is a deliberate
   act per record.

## 6. Test map

DB tests are `#[sqlx::test]` against the test cluster (`scripts/test-db.sh up`); kn-db's in
`crates/kn-db/src/tests.rs`, kn-core's in the crate that owns the code. Black-box cases are in
`acceptance/org-tree/tests/reach.spec.ts`, `placement.spec.ts` and `surface.spec.ts`, tagged
`forSlice('p9/03')`.

| Rule | Test |
|---|---|
| R1 | kn-db `tests::binding::node_is_set_in_the_binding_message`, `begin_is_one_message` (updated), `empty_node_matches_no_row`, `unparsable_node_fails_the_statement`, `tests::binding::preparation_and_export_bind_a_node`; the trybuild fixture `tests/ui/fail/tenant_tx_without_node.rs` (no `TenantTx` without a node) |
| R2 | kn-db `tests::binding::node_and_is_root_answer_the_binding`; kn-core `core_authz::caller::tests::node_binding_comes_from_the_assertion`; `scans::root_bindings` (R38) lists `NodeBinding::node` call sites |
| R3 | kn-db `tests::binding::root_binding_takes_the_root_role`, `other_binding_keeps_the_app_role`, `role_is_picked_from_the_ids_alone` |
| R4 | kn-db `tests::binding::ddl_finish_restores_the_root_role`, `narrow_restores_the_bound_role`, `narrow_for_apply_restores_the_bound_role`, `reset_to_tenant_restores_the_bound_role`, `export_narrow_restores_the_bound_role`, `narrow_check_compares_the_bound_role` |
| R5 | kn-db `migrate::tests::role_contract_refuses_a_missing_root_role`, `…_a_root_role_with_bypassrls`, `…_that_is_a_member_of_the_app_role`, `…_with_another_member`; `migrate::tests::serve_refuses_a_bad_root_role`; CI's provisioning (every stack's `kn migrate` passes the contract) |
| R6 | kn-db `tests::migrate::mirror_app_grants_grants_and_revokes`, `mirror_keeps_a_revoked_write_revoked`, `protect_history_revokes_both_roles`; `migrate::tests::role_contract_refuses_a_root_role_with_missing_grants`, `…_with_extra_grants` (unequal grants); `tests::reach::new_data_schema_tables_are_granted_to_the_root_role`; kn-identity, kn-notify and kn-files `migrate` runs (root-bound reads of their tables) |
| R7 | kn-db `tests::reach::sibling_rows_are_hidden`, `ancestor_rows_are_hidden`, `write_outside_reach_is_refused`, `move_out_of_reach_is_refused`; spike 00 R1–R16 repeated as `tests::reach::spike_r<n>_…` against kn-db's policy texts (each spike case by its number) |
| R8 | kn-db `tests::reach::root_reads_every_node`, `root_cannot_write_a_node_of_another_tenant`, `root_cannot_write_a_missing_node` |
| R9 | kn-db `tests::reach::down_and_up_reads_ancestors`, `down_and_up_cannot_update_or_delete_an_ancestors_row`, `down_and_up_writes_down_only`; case `reach.spec.ts` "down-and-up reads the ancestor's record, read-only" |
| R10 | kn-db `tests::reach::tenant_table_is_read_by_every_node`, `tenant_table_is_written_only_by_root`, `tenant_table_rows_sit_at_the_root` (the `ck_<t>_root` constraint); cases `reach.spec.ts` "a tenant collection is read by every node and written only at the root" |
| R11 | kn-db `ddl::tests::replace_tree_policies_renders_each_set`; `tests::reach::replace_tree_policies_swaps_under_the_lock` |
| R12a | kn-db `migrate::tests::role_contract_refuses_a_policy_for_another_role`; `migrate::tests::serve_refuses_a_policy_for_another_role` |
| R12 | kn-db `tests::check_catalog_names_every_violation` (cases for convention 8 and the widened 4); kn-core `schema::tests::catalog_follows_conventions` and `collections::it::user_table_passes_check_catalog` (every table tree-scoped or excepted: `testing::tree_scope_exceptions`), kn-outbox's `testing::catalog_exceptions_in`, kn-identity, kn-notify, kn-files' catalog tests |
| R13 | kn-core `core_metadata::tree_scope::tests::user_collection_refuses_root`, `system_scope_is_immutable`; DB `records_it::tree_scope::packaged_system_collections_are_root`; case `surface.spec.ts` "a collection's tree settings default to node and down" |
| R14 | kn-core `core_metadata::tree_scope::tests::tree_reads_needs_node_scope`, `change_to_tenant_clears_kept_reads`; DB `authz_it::config_items::tree_settings_apply_and_converge`; case `surface.spec.ts` "a collection's tree settings default to node and down" |
| R15 | kn-core DB `records_it::org_node::column_and_index_on_every_user_table`; kn-db `ddl::tests::add_org_node_column_renders` |
| R16 | case `reach.spec.ts` "the root sees each record's orgNode"; kn-core `core_query::grammar::tests::org_node_operators`, `org_node_is_reserved` (all three names), `core_query::include::tests::include_org_node_is_refused` |
| R17 | case `surface.spec.ts` "treeScope node to tenant is refused while records sit off the root"; kn-core DB `records_it::tree_scope::changing_swaps_the_policies`, `change_to_tenant_with_records_off_the_root_is_refused`, `concurrent_create_cannot_slip_past_the_change`, `change_that_breaks_a_reference_is_refused` (`meta.references`) |
| R18 | kn-core DB `collections::it::existing_tables_get_the_root_node`, `collections::it::reconcile_is_rerunnable` |
| R19 | cases `reach.spec.ts` "a node reads its subtree", "a sibling subtree is invisible", "a descendant does not read its ancestor", "a get by id outside reach is 404" |
| R20 | kn-core `core_authz::read_scope::tests::reach_is_intersected_with_owner_scope`, `reach_above_k_is_a_subquery`, `root_adds_no_condition` (`is_all()` stays true); DB `records_it::reach::array_and_subquery_agree` |
| R21 | kn-core DB `records_it::reach::predicate_alone_isolates` (every record statement and every `store.rs` read of the pipeline under `predicate_only_tx` with a non-root node: list, count, get, update, delete, include, the reference, unique and rollup probes, hooks), `records_it::reach::write_above_k` (K set to 64: a 100-node reach updates and deletes); `core_query::eval::tests::reach_is_satisfied_by_a_scoped_image` |
| R22 | kn-core DB `records_it::reach::collection_statements_are_unnamed` (no `pg_prepared_statements` row after a list) |
| R23 | case `reach.spec.ts` "an include leaves out-of-reach records out"; kn-core `core_api::records::tests::root_collection_include_is_refused_off_root` |
| R24 | cases `placement.spec.ts` "a create is stamped with the active node", "a create below the active node", "a create outside reach is refused"; `reach.spec.ts` "a tenant collection is read by every node and written only at the root" |
| R25 | kn-core DB `records_it::placement::create_waits_for_a_node_delete`, `node_delete_sees_a_concurrent_create`, `create_after_the_node_is_deleted_is_not_in_reach` |
| R26 | cases `placement.spec.ts` "a move within reach", "a move out of reach is refused", "a sibling's record cannot be changed or deleted", "a sibling's record cannot be pulled into reach"; `reach.spec.ts` "an ancestor's record cannot be changed or deleted" |
| R27 | cases `reach.spec.ts` "down-and-up reads the ancestor's record, read-only", "a tenant collection is read by every node and written only at the root" |
| R28 | cases `placement.spec.ts` "a reference outside the writer's reach is a missing record", "a reference the record's node cannot see is refused", "a reference to an ancestor's record"; `reach.spec.ts` "a down-and-up record cannot carry a descendant's reference"; kn-core DB `records_it::placement::fk_does_not_see_rls` (the probe is the check), `reference_rule_per_tree_settings` (every row of R28's table), `derive_lookup_follows_the_rule` |
| R29 | kn-core DB `records_it::placement::child_takes_the_masters_node`, `child_cannot_move_alone`, `master_move_moves_children`, `master_move_is_bounded`, `master_detail_needs_equal_tree_settings`, `child_errors_in_order` |
| R30 | case `placement.spec.ts` "a node holding records cannot be deleted"; kn-core DB `records_it::placement::guard_names_dependants`, `guard_lists_assignments_first` (one guard answers assignments and records, `core_org_tree::assignments::NodeInUse`) |
| R31 | case `placement.spec.ts` "unique per node"; kn-core DB `records_it::unique::tenant_scope_is_tenant_wide`, `move_into_a_holding_node_is_refused`, `validator_filters_by_scope`, `race_reaches_the_index`; kn-db `ddl::tests::unique_key_scope_renders` (the key and the index forms) |
| R32 | kn-core DB `records_it::cascade::cascade_stays_in_reach`, `lookup_set_null_crosses_reach` |
| R33 | kn-core DB `records_it::hooks::hook_reads_see_only_reach`; `authz_it::module_installs::wasm::records_get_is_scoped` (a capability's read runs in the write's transaction); `records_it::rollups::rollup_reads_its_node` |
| R34 | kn-edge `tree_guard::tests::record_routes_open_for_core_only`, `underscore_segments_stay_closed`; cases `surface.spec.ts` |
| R35 | kn-core `core_authz::caller::tests::signed_in_refuses_a_non_root_binding`, `scans::signed_in_at_node_callers`; case `surface.spec.ts` "root collections are refused off the root" (`collection-definitions`) |
| R36 | cases `surface.spec.ts` "root collections are refused off the root", "_aggregate is refused off the root" (the edge answers); kn-core `core_api::records::tests::non_root_refused_on_subresources` (since spec 05: the collection's `_history` and `_revert`, a system collection's history, `root-write` writes; `system_history_refused_off_root`) |
| R37 | kn-core's existing suites (unchanged apart from `orgNode`); case `reach.spec.ts` "the root sees each record's orgNode" |
| R38 | `scans::root_bindings` in kn-core, kn-identity, kn-notify, kn-files, kn-sdk-rust (`kn-jobs`, `kn-audit`) |
| R39 | `scans::request_handlers_bind_the_caller` in kn-core; DB `authz_it::record_access::answers_within_the_users_reach`; `internal::record_access::tests::a_route_call_names_the_callers_binding`; kn-jose `call::tests::org_binding_only_on_a_native_call` |
| C3 | review (CLAUDE.md diff in the PR) |
| C4 | kn-core `core_authz::compiler::tests::bundle_is_unchanged` (schema snapshot) |
| C6 | kn-core `settings::tests::reach_array_max_is_a_platform_setting` |
| C12 | `core_query::sql::tests::reach_renders_array_and_subquery`; `core_realtime::hub::tests::non_root_socket_is_admitted` (spec 05 R17 replaced the refusal) |
| C19 | kn-core DB `records_it::reach::a_move_is_seen_by_the_next_request` |
| C9, C10 | kn-db `ddl::tests::*` per op; kn-core DB `collections::it::existing_tables_get_the_root_node`, `reconcile_is_rerunnable` |
| C14 | kn-edge `tree_guard::tests::target_limits_an_entry` |
| C16 | kn-protocol `scripts/org-tree-contract.test.mjs` (the codes and their slices) |
| C20 | the implementation PR's diff |
| C21 | as R28 and R29 |

Timing: spike 00's binding cost, list, count and by-id cells are rerun once against kn-db and core
with the spike's data shape (the `#[ignore]`d `records_it::reach::timing_matches_the_spike`, in the
nightly job); a miss beyond the spike's accepted costs (00 → Q3, Q5) is a finding for Craig, not a
silent pass.

## 7. Contracts touched

- `kn-protocol/schemas/metadata/collection-definition.v1.schema.json`: `treeScope` (`node`,
  `tenant`, `root`; default `node`), `treeReads` (`down`, `down-and-up`; default `down`); the
  system relationship `orgNode`; `orgNode`/`org_node_id` reserved.
- `kn-protocol/schemas/metadata/unique-constraints.v1.schema.json`: `scope` (`node`, `tenant`;
  default `node`, §5 Q1 as decided).
- `kn-protocol/schemas/metadata/package.v1.schema.json`: a system collection's `treeScope`.
- `kn-protocol/openapi/core/` records and collections: the `orgNode` relationship, its filter
  operators, `treeScope`/`treeReads`, and the new errors on the record routes.
- `kn-protocol/errors.yaml`: `TREE_SCOPE_IN_USE` (`meta.records`, `meta.references`),
  `ORG_NODE_READ_ONLY`, field codes `orgNodeNotInReach`, `referenceNotInReach`,
  `orgNodeFollowsMaster`, `treeScopeMismatch`; `IN_USE` (R30), `CASCADE_TOO_LARGE` (a master's move,
  R29), `unique` and `UNIQUE_VIOLATION` (the scope, R31) and `ORG_NODE_NOT_ENFORCED` (R34–R36)
  descriptions.
- `kn-protocol/schemas/metadata/reconcile-report-line.v1.schema.json`: the action `UPDATE` (C10).
- `kn-protocol/scripts/org-tree-contract.test.mjs`: the new codes.
- kn-core's platform settings, `kn-core/metadata/system/platform/setting-definitions.json`:
  `org-tree.reach-array-max` (integer, 64–65536, default 2048; the test of R21 sets it to 64).
- Spec p8/01 (not built): its login rotation re-targets the tree policies before the old login goes
  (R12a), and `scripts/tenant-database-init.sql` provisions `kn_org_root` (R5).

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
  `perNode` by R31 and §5 Q1's answer; design call 6's reference rule by R28 (C21); design call 2
  gains the root-labelled bindings of paths with no caller (R38), a departure from "no all-nodes
  path", with its reason and slice 06 as its end.
- `kn-core/docs/schema.md` → Roles and database, and the provisioning scripts' headers: `kn_org_root`.
- `acceptance/org-tree/README.md`: the new files, environment and inventory rows.
- `CLAUDE.md` → Spec workflow is unchanged.

**Security paths** (`.github/security-paths.yaml`, each with this spec):

- kn-db: `src/tx.rs`, `src/policy.rs`, `src/predicate.rs` (`node_predicate`), `src/ddl.rs`,
  `src/security.rs`, `src/export_snapshot.rs`, `src/migrate.rs` (the role contract,
  `mirror-app-grants`, `protect_history`) and `src/testing.rs` (the catalog check);
- kn-core `core-query`: `scope.rs`, `grammar.rs`, `sql.rs` and `sql/` (render `Reach`), `eval.rs`,
  `engine.rs`, `include.rs`, `get.rs` and `cascade.rs` (decide or scope reach);
- kn-core `core-metadata`: `store.rs` (`push_where`), the tree-scope module, `derive.rs` (R28's
  derive lookups), and the write pipeline's placement and reference steps;
- kn-core `schema.rs` and `testing.rs`'s catalog exception lists (each entry waives the reach
  policy for a table), `internal/record_access.rs`, and each service's `ROOT_BINDINGS` scan test;
- the provisioning scripts that create `kn_org_root`: `compose/postgres/10-kelta-next.sh`,
  `.github/actions/test-services/action.yml`, `kn-identity/conformance/run.sh`;
- `core-org-tree` (listed whole by slice 01), `core-authz/src/read_scope.rs` and kn-edge are listed
  already; `.github/` is code-owned already.

**Deleted in the implementation PR:** `spikes/p9-00-closure-rls/` (C20).

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases at `3068523f9` on the spec's PR
([#1033](https://github.com/kelta-io/kn-dev/pull/1033), "Reviewer bot: spec p9/03"): 3 blockers,
11 should-fix, 9 nits. Each is answered below, in this spec and its cases.

| # | Finding | Disposition |
|---|---|---|
| B1 | `kn_org_root` cannot be created or granted by a migration (`kn_platform` is `NOCREATEROLE`; p1/02 C18); the role contract runs before migrations; no "p8/01 pinned login" exists | **Accepted.** The role is provisioned beside the others in every provisioning path, listed in R5; migrations add only default privileges and the grant-mirroring step (R6, §3 → Roles and migrations). The pinned-login clause and its test are gone: pinned logins never run kn-db's binding. |
| B2 | A `down-and-up` or `tenant` record can carry a sibling's id, derived values or rollups to readers who cannot see the target; the include case asserted the leak | **Accepted.** R28's rule is now "every node that can read the referencing record reads the target", spelled out per tree setting, for derive lookups too; `MASTER_DETAIL` needs equal tree settings so rollups have the master's readers (R29); a tree-setting change that would break an existing reference is `409` (R17). Departs from design call 6 (C21). The include case is now the refused write ("a down-and-up record cannot carry a descendant's reference"), and a separate include case checks what an include can carry; R23 says why an id an include leaves out is one the record's readers may know. |
| B3 | Above K, `Reach::Subtree` is undecidable in memory, so every write's `in_scope` answers `404` | **Accepted.** Reach is decided in SQL only: the write's lock statement carries the point probe and `eval` treats `Reach` as satisfied for an image a reach-scoped statement returned (R21, C12); the image carries `org_node_id` (R16). Test `write_above_k` with K set to 64. |
| S1 | Security preparations and export snapshots have no node; their narrowing checks `current_user = session_user` | **Accepted.** Every constructor that ends in a `TenantTx` takes a `NodeBinding` (R1); narrowing sets the node and the bound role together and its check compares with `binding_role()` (R4); their callers are root-only (R35). |
| S2 | `NodeBinding::node(tenant_id)` gives root with no label; `Binding`'s fields are public | **Accepted, by scan rather than type.** kn-db sits below kn-service and cannot take the verifier's type, so each service's scan test lists every call site of both constructors (R2, R38); `node(` outside the caller module fails it. |
| S3 | "Exactly the app role's privileges" is unmaintainable by hand; identity, notify and files need grants; `protect_history`; `0077`'s revoke | **Accepted.** kn-db's post-migrate step `mirror-app-grants` in every service's `migrate` diffs and mirrors grants both ways, schemas and functions included; default privileges for every object kind; `protect_history` revokes from both roles; §3's "no migration" corrected (R6). |
| S4 | Reach policies `TO` a login role silently stop applying when the login changes | **Accepted.** `<app role>` is defined; the role contract and `serve` refuse a tree policy for any other role (R12a); spec p8/01's rotation gains the re-target step (§7). |
| S5 | The unique validator is tenant-wide; a field's `unique` is `CreateIndex`; the case expected `409` | **Accepted.** The validator filters by scope at the record's (or move's target) node; `CreateIndex { unique }` carries the scope; a seen duplicate is `400 unique`, only a race `409` (R31). Q1 now says what `scope: tenant` tells a non-root writer. The case expects `400 unique`, for a non-root writer too. |
| S6 | R17's count races a concurrent create | **Accepted.** `tenant` tables carry `ck_<t>_root`, added with the policy swap and validated under the table lock; the failure is the `409` (R10, R17). Concurrency test added. |
| S7 | `store.rs`'s reads (reference, unique, rollup, hooks) carry no node predicate | **Accepted.** `TenantTx::node_predicate` in kn-db, used by `push_where`; `predicate_alone_isolates` covers the pipeline's reads (R21); a hook's reads carry it (R33). |
| S8 | `/internal/modules/record-access` answers for a user but would bind root; record-triggered automation acts with root's reach | **Accepted.** R39 covers any route that verifies a user's assertion, record-access included, with a test; the trigger exposure is in §4, under README wave 4. |
| S9 | `MASTER_DETAIL` across tree settings undefined; a master's move unbounded | **Accepted.** Equal tree settings required (`400 treeScopeMismatch`), none to `root` collections; children move as pipeline updates bounded by `query.cascade.max-records` (`409 CASCADE_TOO_LARGE`) (R29). |
| S10 | Missing negatives and tests | **Accepted.** Cases added: an ancestor's record cannot be changed or deleted; a sibling's record cannot be pulled into reach; A1's count; a `tenant` record's `DELETE`; references to an ancestor's `down` and `down-and-up` records; a non-root writer's unique check. Unit tests for core's own R36 refusals, C12, C19 and R25's deleted node. |
| S11 | §8's security paths incomplete | **Accepted.** §8 lists `core-query`'s rendering and deciding files, `store.rs`, `derive.rs`, the exception lists, `record_access.rs`, kn-db `predicate.rs` and the provisioning scripts. |
| N1 | "keeps refusing" is wrong for core; the surface case's comment | Fixed (§1, R35, the case's comment). |
| N2 | An unparsable node errors rather than matching no row | Fixed (R1), tested both ways. |
| N3 | Root's `Reach::All` must leave `rows` as `None` | Fixed: root adds no condition (R20); `Reach::All` is gone (C12). |
| N4 | R30's `LIMIT 1` cannot list 50; order against assignments | Fixed: `LIMIT 50` per table, assignments first in one answer (R30). |
| N5 | Ancestor bound cited as 01 R12 | Fixed: `quota.max-tree-depth`, 01 R16. |
| N6 | Reserve `orgNodeId` | Fixed (R16). |
| N7 | Reconcile report actions; the settings file | Fixed (§7: `UPDATE` in `reconcile-report-line.v1`, `setting-definitions.json`). |
| N8 | Root-labelled bindings are an "all nodes" path | Fixed: stated in R38 and listed as a README departure (§8). |
| N9 | Error precedence in R28 and R29 | Fixed: R29 orders `reference`, `orgNodeFollowsMaster` and `ORG_NODE_READ_ONLY`. |
