# P10.10 — Relationship-based reach: a user's scope over records through a relation

> **Status:** 🟡 Built, awaiting review (2026-12-16; outcomes in Implementation outcomes below). Security slice: it changes who may read and approve which
> records, the row-level-security policy of every tree-scoped table, and a `TenantTx` read path
> (`kn-sdk-rust/crates/kn-db/src/{policy,tx}.rs`, `kn-core/crates/core-authz/`, `core-org-tree/`,
> `core-query/src/scope.rs`: `.github/security-paths.yaml`). Craig reviews the spec; the reviewer
> bot reviews it too.
> **Repos:** kn-protocol, kn-core (`core-org-tree`, `core-authz`, `core-approvals`,
> `core-query`, `core-metadata`, `core-config`), kn-sdk-rust (`kn-db`), kn-sdk-web (generated
> types), kn-shell (setup page), kn-dev (acceptance, inventory) · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec
> workflow).
> **Reference:** none for the feature. Today's Kelta has `users.managerId` and role-hierarchy
> sharing only. This spec reads Kelta Next's own org tree, assignments and approvals
> (specs p9/01–03, p9/06, p2/25, p3/11; code at `origin/main` `2112f4cbd`:
> `kn-sdk-rust/crates/kn-db/src/{policy,tx}.rs`, `kn-core/crates/core-org-tree/src/{lib,hop}.rs`,
> `core-authz/src/read_scope.rs`, `core-approvals/src/{steps,pinned}.rs`).

"Spec pN/NN" names another slice and its terms are used as defined there: p9/01 (the org tree,
closure), p9/02 (assignments, one active per session, the binding), p9/03 (reach, the
`org_node_reach` policy, R7–R9, R20, R21, R27, R28), p9/06 (approvals at a node, R28), p2/25
(owner scope, `OwnerRule`), p3/07 (record triggers), p3/11 (approvals) and p2/48 (range keys, for
the sample relation).

## 1. Scope

Inventory rows: new `core.authz.reach-relations`, `core.authz.assignment-nodes`.

**The job.** A person must see and decide on records of other people they are *related to*, where
the relation is data that changes over time: a manager over a set of reports, a coordinator over
the accounts they look after, a reviewer over the sites in a region. The relation lives in a
collection (a reporting line with a start and an end date, a coordinator list) and changes weekly.
The tree (spec p9) already answers "everything below my node"; it does not answer "these
particular other nodes and records".

**Plainly: this is mostly a module's job, not the platform's.** The *meaning* of a relation (who
is a manager, how reporting lines move, when a line ends) is a tenant's or a module's data model.
Kelta should not know it. What the platform must give is the generic hooks a module cannot build
itself because they sit in the enforcement path. So this slice is scoped to three small hooks and
leaves the relation itself, and the code that keeps reach in step with it, to flows and modules:

| Part | What | Why it is core |
|---|---|---|
| **A. Approval through a relation** | a new config type `reach-relations` names a relation collection (a user field, a subject field, an optional active condition), and a new approver entry `{reach, subject}` in spec p3/11's steps resolves to the users the relation relates to the record's subject. | The approvers are fixed inside the approval engine (`core-approvals/src/steps.rs`); a module cannot add a resolver there. |
| **B. Extra nodes on an assignment** (gap G40, optional) | a data collection `org-assignment-nodes`: an assignment may name a **set of extra nodes** it also reaches, read-only or read-write. The reach of a binding becomes its own subtree plus the subtrees of its assignment's live extra nodes, still one profile and one active assignment. | Reach is enforced twice, in Postgres row-level security and in the query predicate (spec p9/03 R7, R21). Only kn-db and core-authz can widen it. |
| **C. Keeping B in step with a relation** | a record-triggered flow (spec p3/07) writes the `org-assignment-nodes` rows when a relation row changes. Not a platform feature: a recipe (D5) and a module's job. | A tenant's or module's relation, a tenant's or module's flow. |

There is **no arbitrary reach predicate**. A "reach predicate" extension point (a module-supplied
function deciding which records a caller sees) was considered and refused (§5 Q4): reach must
hold in the database's row-level security as well as in the application predicate (spec p9/03
R21), and a predicate a module supplies cannot be enforced in Postgres. Reach stays node-shaped, so
anything a relation grants reduces to **nodes**. A relation whose subjects have no node of their
own (a reporting line between users with no node per person) cannot be reached through B; it
works for approval (A), which needs no node.

A and B are separable. A alone makes a manager an approver of a report's records and, through
spec p3/11 C14, lets the pending approver read the record. B is what a manager needs to list and
open reports' records before there is a request, and what makes A work when the manager's
assignment does not already cover the record's node (R9).

**Gate suites moved:** none. Black-box cases in `acceptance/org-tree/tests/reach-relations.spec.ts`
and `acceptance/approvals/tests/reach-approvers.spec.ts`.

## 2. Behavior

### Part A: relations and approvers

| # | Rule |
|---|---|
| R1 | **`reach-relations`** is a config type with natural key `name` (`^[a-z0-9][a-z0-9._-]{0,99}$`), `moduleWrite: user`, writable with `MANAGE_APPROVALS` or `CUSTOMIZE_APPLICATION`, in the config tree, plans and bundles (spec p2/08, p2/31, p2/36). Attributes: `description`, `active` (default `true`), `collection` (`x-kn-ref` to `collections`, `onDelete: restrict`: the **relation collection**), `userField` (a single-valued `LOOKUP` to `users` on it), `subjectField` (a single-valued `LOOKUP` on it, any target collection), `activeWhen` (optional BOOLEAN formula over the relation row, the formula language of spec p2/26; absent: every row counts). |
| R2 | **Checks on save.** `collection` is a user collection (`400 systemCollection` otherwise); `userField` and `subjectField` are distinct fields of it, not protected, not computed, not many-valued (`400 reference` at the attribute); `activeWhen` compiles (`400 FORMULA_INVALID`, `meta.diagnostics`, as a validation rule) and may use the row's fields and `TODAY()` and `NOW()`, which read the **tenant's** zone (spec p2/16 C5), not the server's. `subjectField` must carry an index (`indexed: true`, `kernel.rs` `fields.indexed`) or the save is `400 reachIndexRequired`: resolution looks rows up by subject. A field a relation names cannot be deleted (`409 IN_USE`). At most `reach.relations.max` relations per tenant (a setting, seeded default 20, spec p2/40). |
| R3 | **A new approver entry** in a process step (spec p3/11 C2): `{reach: <relation name>, subject: <field>}`. `subject` names a single-valued field of the **process's collection** whose target is the relation's `subjectField` target (`400 reachSubjectMismatch` at the entry's pointer otherwise); a missing relation is `400 reference`. A relation is `onDelete: restrict` from the process (`409 IN_USE`). |
| R4 | **Resolution.** When a step starts (spec p3/11 C5, D6: approvers are fixed when their step starts), a `reach` entry resolves, read as the platform, to the distinct users `u` for which the relation collection holds a row with `userField = u`, `subjectField = record[subject]` and `activeWhen` true **now**. Zero rows is no approver from that entry. The entry may resolve to several users; the step's `requireAll` then reads as spec p3/11 C5 for any entry: without it, one decision of any resolved user decides the step; with it, every resolved user must approve, and an entry that resolves to nobody is `409 APPROVER_UNAVAILABLE` (meta `step`). |
| R5 | **The existing rules still hold.** The submitter is excluded unless the pinned process allows self-approval (p3/11 D4); an approver must be available (an active user with `API_ACCESS` who may read the collection); a step with no available approver is `409 APPROVER_UNAVAILABLE`. The approver's profile is judged as for any approver. |
| R6 | **A relation row changed while a step is pending** changes nothing for that step: its approvers are the ones fixed at start (p3/11 D6). The next step re-resolves. An operator who must replace an approver uses the existing approvals-admin reassignment. |
| R7 | **A pending approver reads the record** (spec p3/11 C14) whether it became an approver through `user`, `field`, `submitterManager` or `reach`; no change to `OwnerRule::PendingApprover`. |
| R8 | **The resolution query** is one statement per entry, `SELECT DISTINCT <userField> FROM <relation table> WHERE <subjectField> = $1 AND (<activeWhen lowered to SQL>)`, using the formula-to-SQL lowering the validation rules already have if `activeWhen` is within it, else the formula is evaluated in the application over at most `reach.resolve.max-rows` rows (a setting, seeded default 1000; more is `409 REACH_TOO_WIDE` at submit, nothing written). The implementer picks the lowering after reading `core-formula`; the rule is the result, not the technique. (To confirm: whether `core-formula` can lower `TODAY()` conditions to SQL.) |

### Part B: extra nodes on an assignment (gap G40)

| # | Rule |
|---|---|
| R9 | **The approver's context must cover the record's node** (spec p9/06 R28: `core_org_tree::hop::covering` finds the user's live assignment at the node or an ancestor). Under B, an approver resolved through a `reach` entry also counts as covering when a **live assignment of the user has an extra node (R10) whose subtree holds the record's node** with access `read` or `write`. `covering` for `runAs` (spec p9/06 R14: acting as a user at a node) is **unchanged**: an extra node lets a person see and decide, never lets a run act as them. Without B, a relation's subject whose node is outside the approver's own subtree makes the approver unavailable. |
| R10 | **`org-assignment-nodes`** is a system data collection (`kind: data`, `treeScope: node`, `treeReads: down`, `fieldGrants: false`, `idPrefix` `oan`, spec p10/09), table `org_assignment_node`, not in the config tree, plans or bundles (as `org-assignments`). Attributes: `assignment` (`LOOKUP` to `org-assignments`, required, immutable, `onDelete: cascade`), `node` (`LOOKUP` to `org-nodes`, required, immutable, `onDelete: restrict`), `access` (`read` or `write`, default `read`, mutable), `source` (string ≤ 100, optional: a label such as the relation or flow that wrote the row, never interpreted), `expiresAt` (datetime, optional). Unique `(assignment, node)` (`409 UNIQUE_VIOLATION`). Writes need `MANAGE_USERS` or `MODIFY_ALL_DATA` (as assignments, spec p9/02 R7); reads need what reading assignments needs. A row sits at its assignment's node. |
| R11 | **Create checks.** `assignment` is a live assignment of the tenant (`400 reference`); `node` is a node of the tenant that is **not** the assignment's own node and not already inside its subtree (`400 nodeAlreadyReached` at `/data/relationships/node`: the row would add nothing); the writer must reach `node` themselves (spec p9/03 R24: `400 orgNodeNotInReach`): nobody can grant what they cannot reach. A node admin (spec p9/07) is bounded by the same rule and by `assignableProfiles`. At most `org-tree.assignment-nodes.max` rows per assignment (a setting, seeded default 5000). |
| R12 | **The reach of a binding** (spec p9/03 R7, R20) is the closure of its bound node **union** the closure of every extra node of the bound assignment with `expiresAt` null or in the future, whose node is not under a suspended node (spec p9/01 R14's effective status). A binding with no assignment (a job's hop with only a node, a root label) has no extras. A root binding is unaffected: it reads the tenant. The reach of `treeReads: down-and-up` collections adds ancestors of the **bound node only**, as today. |
| R13 | **Read-only by default.** A row with `access: read` lets the binding read, list, count, aggregate, include, search and subscribe to records in its subtree, and nothing more. A write (`PATCH`, `DELETE`, a move into or out of it) of such a record answers `403 ORG_NODE_READ_ONLY`, as a write of an ancestor's record does (spec p9/03 R27). A row with `access: write` gives write on a record in the extra subtree. A create names a node in the writer's **write** reach only: own subtree plus `write` extras (spec p9/03 R24, `400 orgNodeNotInReach` otherwise). |
| R14 | **Row-level security.** For every `treeScope: node` table the policy set of spec p9/03 R7 and R9 gains the extra branch, rendered by `kn-db`'s `policy::tree_policies` and the shared predicate text (p9/03 C5): `org_node_reach` `USING` is widened to `<own reach> OR org_node_id IN (SELECT c.descendant_id FROM org_node_closure c JOIN org_assignment_node x ON x.tenant_id = c.tenant_id AND x.node_id = c.ancestor_id WHERE c.tenant_id = <tenant> AND x.assignment_id = <assignment> AND (x.expires_at IS NULL OR x.expires_at > now()))`, where `<assignment>` is `app.current_org_assignment` (`policy::ASSIGNMENT_SETTING`, already set by the binding message below the root, `tx.rs` `NodeBinding::assigned`). Its `WITH CHECK` and two restrictive update and delete policies, as R9 does for the ancestors, admit only the own reach plus the `access = 'write'` extras. The policy set is a function of `(treeScope, treeReads)` only (R11 of p9/03 is kept): no per-tenant policy text. `org_assignment_node` itself has the read policy of `org_assignment` (a binding reads the rows of its own assignment wherever they sit, p9/02 R3) and writes by reach. |
| R15 | **The application predicate.** `core_org_tree::reach` (the read of the binding's node set, `LIMIT max + 1`) reads the extras in the same statement or one more in the request's transaction; `Reach::Nodes` carries the union (at most `org-tree.reach-array-max`, spec p9/03 R20), and above it `Reach::Subtree` gains a `with_extras: bool` variant that renders the policy's text of R14, as the `up` flag does today. The by-id probe (R21 of p9/03) gains the same `OR EXISTS` branch. Reads in the pipeline (`store.rs`, `predicate.rs`, hooks, validation, formulas, rollups) carry it through `TenantTx::node_predicate`, so no read path sees a different reach from the policy's. In-memory evaluation still answers a `Reach` condition as satisfied for an image a reach-scoped statement returned. |
| R16 | **Binding and tokens are unchanged.** The token names the assignment and its node; extras are read per request from the database, never carried in a claim, so adding or removing a row takes effect on the next request with no token change (the principal cache entry is dropped by `kn.inval.principal.<userId>`, enqueued in the row's write transaction, spec p9/02 C7). A realtime socket re-evaluates its reach on that invalidation (spec p9/05, `core-realtime`). |
| R17 | **A node a row names cannot be deleted** (`409 IN_USE`, `meta.dependants` `{type: "org-assignment-nodes", key: <id>, path: "/node"}`, joined to spec p9/02 R6's and p9/03 R30's answer); deleting an assignment deletes its rows (cascade); suspending an assignment or its user ends its credentials, which ends its extras with them. Suspending the extra node removes it from R12's reach. |
| R18 | **References (spec p9/03 R28).** R28 judges a reference by the **tree readers** of the referencing record. Extras are explicit grants by an administrator, so they are not part of that judgment: a manager who reads a record through an extra node and cannot read a record it references sees the reference's id with the target missing, as a reader after a node move does (spec p9/03's limits table: references are not re-checked when a record moves). Stated as a limit; it never reveals the target. |
| R19 | **Audit.** Every write of a row emits its record event and, in its transaction, one security audit event (spec p2/11): `org-assignment-node.created`, `.updated` (`meta.fields`), `.deleted`, naming the assignment, the node and the access. A read through an extra node is not audited separately (a read of a record in reach is not today). |
| R20 | **Limits.** The row count per assignment (R11) and the reach-array switch (R15) bound the cost; a reach larger than `org-tree.reach-array-max` nodes uses the subquery form. The query shape is checked by an `EXPLAIN` test against the spike-00 volumes (`reach_with_extras_uses_the_closure_index`). |

### Part C: keeping B in step (not a platform feature)

| # | Rule |
|---|---|
| R21 | **A record-triggered flow does it** (spec p3/07, p3/06 record tools). Recipe D5 is the whole design: on create, update or delete of a relation row, the flow creates, updates or deletes the `org-assignment-nodes` row for `(the user's assignment holding the manager profile, the subject's node)`, with `source` set to the relation's name so a re-run finds its own rows. The platform adds no sync code, no new trigger and no new tool. |
| R22 | **What the flow needs from the platform, all existing.** A run as a purpose with `MANAGE_USERS` (spec p9/06 R14, bounded `runAs`); the record tools writing `org-assignment-nodes` through the ordinary pipeline, so R11's checks and R19's audit apply to the flow as to a person; a scheduled job (spec p3/01) for rows that carry `expiresAt`-like dates the relation expresses (the flow also writes `expiresAt`, so the row expires on its own even if the job fails). |
| R23 | **If a tenant has no flow, nothing happens.** A relation row with no `org-assignment-nodes` row grants nothing but approval (A). A relation is never a grant by itself: only an administrator, or a flow they authorised, widens reach (R10). |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A new config type `reach-relations`** and a new approver entry. | yes | The relation is data (rule 1): which collection, which fields and when a row counts are tenant choices. |
| C2 | **A new system data collection `org-assignment-nodes`** and a wider reach policy. | yes | G40: a person who looks after many nodes holds one context, not one per node. |
| C3 | **Reach is a function of the bound assignment, not only the bound node.** | yes (reads) | R12: the assignment id already rides every binding below the root (`app.current_org_assignment`), so no new GUC is added. |
| C4 | **`hop::covering` has a second form for approvals** that counts extras. | no | R9, and the `runAs` form stays narrow so an extra node never lets a run act as a user. |
| C5 | **No reach predicate extension point.** | no | §5 Q4: it cannot be enforced in Postgres. |
| C6 | **New settings** `reach.relations.max`, `reach.resolve.max-rows`, `org-tree.assignment-nodes.max`; new error codes `reachIndexRequired`, `reachSubjectMismatch`, `nodeAlreadyReached` (400) and `REACH_TOO_WIDE` (409). | yes | One code per refusal a client can act on; no constants a tenant could want different. |

## 4. Not ported

Nothing. Today's Kelta has `users.managerId` and role-hierarchy sharing; `submitterManager`
(spec p3/11 R15, kept) is its one use here and stays.

## 5. Open questions

For Craig. Each has my recommendation.

1. **Build B (G40) now, or only A?** A alone serves "managers approve their reports' requests".
   B serves "managers list and open their reports' data" and fixes R9's availability limit.
   *Recommend both in this slice*: A without B fails for any tree where a person's reports sit at
   nodes the manager's own assignment does not cover, which the agreed tree (an employee node
   under an operating-country node, the manager's assignment at their own node) is. If the tree
   keeps managers at a common parent node, A alone is enough and B can wait.
2. **Extras per assignment or per user.** A user with two assignments (one active at a time) may
   need the same extras under both. *Recommend per assignment* (R10): the assignment is what a
   token binds, the profile belongs to it, and a per-user set would apply one profile's powers
   under another. The flow of R21 writes one row per assignment that holds the manager profile.
3. **Read-only extras by default.** R13 makes `read` the default so a manager sees without editing.
   *Recommend as written*; a manager who must edit gets `write` row by row.
4. **A reach-predicate extension point for modules.** *Recommend no* (C5): a module-supplied
   predicate is outside Postgres's row-level security, so it would make reach enforced in one of
   its two places only. A module that needs another notion of reach writes `org-assignment-nodes`
   rows (R21) or approvers through a relation (A).
5. **Declarative sync.** R21 leaves the relation-to-extras sync to flows. *Recommend flows first*;
   if every tenant writes the same flow, a `sync` attribute on `reach-relations` (kn-core writes
   the rows) is a later slice with a fixed shape, not a guess made now.
6. **Which date decides a relation row.** R2 reads `TODAY()` in the tenant's zone; a relation that
   must be judged at the *request's* date (a leave request dated next month, approved by the
   manager of next month) needs `activeWhen` to read a record field, which the formula cannot (it
   sees the relation row only). *Recommend v1 as written* and a follow-up `asOf: <field>` on the
   approver entry if a tenant needs it.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2 | `reach-relations.spec.ts › a relation is checked on save: collection, fields, formula, index`; `core_config::reach_relations::tests::schema_and_checks` | black-box; unit |
| R2 | `reach-relations.spec.ts › a field a relation names cannot be deleted` | black-box |
| R3 | `reach-approvers.spec.ts › a reach approver names a relation and a subject field of the right target` | black-box |
| R4 | `reach-approvers.spec.ts › a step resolves the manager of the subject; two managers both approve under requireAll`; `core_approvals::steps::tests::reach_entry_resolves_distinct_users` | black-box; unit |
| R4 | `reach-approvers.spec.ts › an inactive row (ended line) resolves nobody` | black-box |
| R5, R7 | `reach-approvers.spec.ts › the submitter is excluded; a pending approver reads the record` | black-box |
| R6 | `reach-approvers.spec.ts › a relation change mid-step changes nothing until the next step` | black-box |
| R8 | `core_approvals::reach::tests::resolution_is_one_statement`; `…::too_wide_is_409_and_writes_nothing` | unit; DB test |
| R9 | `core_org_tree::hop::it::approval_covering_counts_extras_and_run_as_does_not` | kn-core DB test |
| R10, R11 | `assignment-nodes.spec.ts › the row is unique per assignment and node`; `› a writer cannot grant what it cannot reach`; `› a node already inside the subtree is refused` | black-box |
| R12 | `core_org_tree::tests::reach_is_own_subtree_plus_live_extras`; `assignment-nodes.spec.ts › an expired or suspended extra node reaches nothing` | unit; black-box |
| R13 | `assignment-nodes.spec.ts › a read extra lists and opens but cannot write (403 ORG_NODE_READ_ONLY)`; `› a write extra edits; create outside the write reach is 400` | black-box |
| R14 | `kn_db::policy::tests::extra_branch_policy_text`; `kn_db::tests::reach::extras_widen_read_only_and_check_write`; `kn_db::tests::catalog::policy_set_is_a_function_of_scope_and_reads` | kn-sdk-rust unit and DB tests |
| R15 | `core_authz::read_scope::tests::reach_union_and_subtree_variant`; `core_query::sql::tests::probe_has_the_extras_branch`; `core_org_tree::it::extras_above_array_max_use_the_subquery` | unit; DB |
| R16 | `assignment-nodes.spec.ts › a new row applies to the next request without a new token` | black-box (needs a member token) |
| R17 | `assignment-nodes.spec.ts › a node an extra row names cannot be deleted`; `› deleting an assignment deletes its rows` | black-box |
| R18 | `assignment-nodes.spec.ts › a reference to an unreadable target reads as missing` | black-box |
| R19 | `core_org_tree::audit::tests::extra_row_writes_emit_security_events` | unit |
| R20 | `core_org_tree::it::reach_with_extras_uses_the_closure_index` (`EXPLAIN`) | DB test |
| R21–R23 | `reach-relations.spec.ts › the recipe flow keeps extras in step with a relation (create, move, end)`; `› no flow, no grant` | black-box |
| C6 | `errors.yaml` entries; settings seed test | protocol job; unit |

Every rule and change above has a test before the slice is built. The scan test `scans::root_bindings`
(spec p9/03 R38) must not gain a root label for the resolution of R4 beyond the one it already has
for approver resolution.

## 7. Contracts touched

kn-protocol: `schemas/config/types/reach-relations.v1`, the approval process's step schema (the
`reach` approver entry), `org-assignment-node.v1.schema.json` (new), `errors.yaml` (C6), the
settings seed entries; the OpenAPI for the new collection and config type; generated types
(`pnpm generate`, `kn-sdk-web/packages/sdk/src/generated/core.ts`). kn-core: a migration adding
`org_assignment_node` with its policies, the config type and collection declarations
(`metadata/system/collections/org-assignment-nodes.json`, listed in `.github/security-paths.yaml`
beside `org-assignments.json`), `core-approvals` (`pinned.rs`, `steps.rs`), `core-org-tree`
(`lib.rs::reach`, `hop.rs`), `core-authz/src/read_scope.rs`, `core-query` (`grammar.rs::Reach`,
`sql.rs`), the config plan lines. kn-sdk-rust: `kn-db` (`policy.rs`, `predicate.rs`).
kn-shell: the setup editors are schema-driven (spec p2/19); the implementer confirms both appear.

## 8. Docs to update

`kn-core/docs/authorization.md` (reach, extras), `config-types.md`, `system-collections.md`,
`flows.md` (recipe D5 as a worked example), `errors.md`; `kn-core/CLAUDE.md`;
`specs/p9/README.md` (the reach definition gains "plus the assignment's extra nodes"; **no p9
decision is reversed**: one assignment, one active context, one profile per node stay);
`.github/security-paths.yaml` (the new collection and the new files, with this spec and the reason);
`inventory/features.yaml` (the two rows); `specs/p10/README.md` index; this status line. A
**security PR**, so it waits for Craig's review.

### D5. The recipe (not code)

Relation collection `reporting-lines` `{manager (users), employee (an org-node reference),
from (DATE, required), to (DATE)}` with a range key (spec p2/48) so one employee has one manager
at a time. A record-triggered flow on create, update and delete: find the manager's assignment
holding the `Manager` profile; create, update (the `to` date becomes `expiresAt`) or delete the
`org-assignment-nodes` row for `(assignment, employee's node)` with `access: read`,
`source: reporting-lines`. A reporting-line approver on the leave-request process:
`{reach: "reporting-line", subject: "employee"}`. Everything above the flow is in this spec; the
flow and the collection are the tenant's.

## Implementation outcomes

Resolved "to confirm" items and deviations found while building (kn-core on `feature/reach`):

- **R8, no SQL lowering.** `core-formula` has none: `activeWhen` is evaluated in the application
  by `rules::evaluate_conditions` over at most `reach.resolve.max-rows` rows read with
  `store::find_by_limit`; one more row is `409 REACH_TOO_WIDE`. A condition that does not evaluate
  counts the row out.
- **Relation collection scope (deviation).** Approvals hold no root-labelled read, and a node-scoped
  relation would resolve differently per binding. A relation's collection must be `treeScope:
  tenant`: any other is `400 reachRelationScope` at `/data/attributes/collection`; a system
  collection is `400 systemCollection`. The claimed existing root label for core-approvals does not
  exist in `scans::ROOT_BINDINGS`; none was added.
- **`reachIndexRequired` dropped.** Every `LOOKUP` field is indexed (fields.rs C17), so it cannot
  fire; the error code is not defined.
- **Hook home.** The relation validator lives in `core-approvals/src/reach.rs` (not
  `core_config`), its tests are `core_approvals::reach::tests::*`. `NodePredicate::probe_on` is a kn-db
  facility: the extras branch is covered by `kn_db::tests::reach::extras_widen_read_only_and_check_write`
  and the `core_query` render test of `Reach::Subtree { assignment }`.
- **Approval covering.** `core_org_tree::hop::covering_with_extras` is used by `reach` approver
  entries only; `runAs` keeps `hop::covering`.
- **Policies.** Every `treeScope: node` table gets `org_node_reach` (extras in USING and CHECK) and
  new `org_node_reach_update` / `org_node_reach_delete` (migration 0302 for the packaged tables,
  `ReplaceTreePolicies` for user tables). `org_assignment_node` has its own set with no extras
  branch (no recursion). `org_assignment` is not widened: assignments are read in the bound
  subtree only.
- **Node admin.** System collections below the root are refused (p9/03 R36), so
  `org-assignment-nodes` is written by root-bound callers only; no node-admin surface was added.
- **Write reach.** `placement` counts live `write` extras (kn-db `TenantTx::writes_node_by_extra`); a record
  reached only through a `read` extra is `403 ORG_NODE_READ_ONLY`.
- **Acceptance.** The approvals cases are in `acceptance/automation/tests/` (there is no
  `acceptance/approvals` suite): `reach-relations.spec.ts`, `reach-approvers.spec.ts`;
  `acceptance/org-tree/tests/assignment-nodes.spec.ts`. Cases that sign a person in through extras
  are covered below HTTP by kn-db tests; they are not written as HTTP cases.
- **DB tests.** `kn-core` `org_tree_it::reach::{reach_is_own_subtree_plus_live_extras,
  extras_above_array_max_use_the_subquery, reach_with_extras_uses_the_closure_index (EXPLAIN with
  sequential scans off, not spike-00 volumes), approval_covering_counts_extras_and_run_as_does_not,
  extra_row_writes_emit_security_events}` (the spec's `core_org_tree::it::` names live there).
  They found a real bug: the three `org-assignment-node.*` audit events were missing from
  `kn-audit`'s `catalog.rs` and `details.rs`, so every row write failed `not an audit entry`; fixed.
- **Realtime (R16, deviation).** A socket is bound to a node, not an assignment, and the per-event
  check (`reach_pairs`) reads the node's closure only: extras never widen a socket's reach. That
  under-delivers and fails closed; widening it needs the socket's assignment in the target. Not
  built; no re-evaluation test.
- **Not built in this PR.** `idPrefix` of the new collection (needs p10/09) and the D5 flow-recipe
  test (the recipe uses only existing record tools; acceptance `reach-relations.spec.ts` covers it black-box).
