# P9.12 — Node lifecycle

> **Status:** 🔵 Implemented (2026-12-14, PR `feat(p9): p9/12 node lifecycle`), in review. Amended by p10/08 (2026-12-16): R40's blockers gain `legalHold` (R45) and `records.erased` carries `mode`, `attachments`, `request` and `policy` (R15). §5 Q1–Q6
> are decided as recommended (Craig's standing approval, 2026-12-13). The reviewer bot's 36
> findings are answered in §9 (kelta-io/kn-dev#1049). Rule numbers were kept through the review;
> R57 and R58 were added by it and sit with the offboarding rules. The gaps the implementer decided
> are in §10.
> **Security slice:** it creates nodes, settings, records and invitations in one step, ends work
> across a subtree, and erases a subtree's data for good: its records, history, search documents,
> files, assignments and the accounts only it held. Every one of these runs on a security path or
> adds one (CLAUDE.md rule 10; §8 lists the new ones). Craig reviews this spec and the
> implementation PR.
> **Repos:** kn-core, kn-protocol; one consumer branch in kn-files (R47) and one credential sweep
> in kn-identity (R50); tests in kn-dev `acceptance/org-tree/` · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> It starts once slices 05, 06 and 07 are built (README → Slices, row 12).
> **Reference:** none for the tree ([`README.md`](README.md)): today's Kelta has no node inside a
> tenant. It was read for the jobs this slice keeps: a sandbox is provisioned from its parent's
> configuration (`core.tenancy.sandboxes`, spec p6/03), a tenant is set up from a template
> package with seed rows (`core.tenancy.tenant-templates`, spec p2/36), a tenant is suspended and
> decommissioned (spec p1/06 C3, C4), and a user is anonymized (`core.identity-data.anonymization`,
> `later`). Every claim about kn-dev was checked at `264bcfd09`.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "01
R<n>" … "10 R<n>" are those slices' rules. A **binding** is the `(node, assignment)` a credential
carries (02 R25). In this spec:

- **template**: an `org-node-templates` config item (R1);
- **provision**: creating a node from a template in one request (R7);
- **offboarding**: an `org-node-offboardings` row for one node N, the **offboarded node**; its
  **subtree** S is N and every node below N when the offboarding starts (R23);
- **frozen**: a node whose ancestor-or-self has an `offboarding_id` (R24);
- **export**: the files an offboarding builds from S (R30–R37); **the requester**: the user and
  assignment that started the offboarding;
- **purge**: erasing S's data and nodes (R39–R51); **tombstone**: what is kept of a purged node
  (R53).

## 1. Scope

Inventory row: `core.tenancy.org-node-lifecycle` (turns green when this slice is built).

A provider signs a customer up, suspends it when it stops paying, and hands its data back and
erases it when it leaves. Slices 01–08 give each of these a piece: a node is created and
suspended by a `PATCH` (01 R10, R14), a suspension ends credentials (02 R30) and queued work at its
next hop (06 R3), node admins act below their node (07), and a node has settings (08). This slice
joins them into three jobs:

- **Provision** (R1–R15): a config type `org-node-templates` (a node type, node settings, an
  optional first-admin profile and seed records in p2/36's seed shape), and
  `POST /api/org-node-provisions`, which creates the node, writes its settings and seed records,
  and invites its first admin, in one transaction.
- **Suspend** (R16–R19): suspension stays 01's `PATCH`. This slice ends the subtree's unfinished
  flow runs and bulk jobs at once, instead of at their next hop (06 §4).
- **Offboard** (R22–R54, R57, R58): `org-node-offboardings` freezes a suspended subtree, builds an export
  the requester fetches, and, once the requester confirms the export's digest and a grace period
  passes, purges the subtree and leaves tombstones.
- **Flow tools** (R20–R21) for provisioning, suspending, resuming and starting an offboarding.

Black-box cases go in `acceptance/org-tree/tests/provisioning.spec.ts` and
`offboarding.spec.ts`, every case `forSlice('p9/12')`, with helpers in `support/lifecycle.ts`. They move no gate list (Phase 9's gate is
slice 14).

### What this slice assumes

| # | Assumption | From |
|---|---|---|
| A1 | Slice 03 is built: records carry `orgNode`, `TenantTx` carries the binding, the reach policies and `NodeBinding`, `ROOT_BINDINGS` and its scan test, and 03 R30's delete guard. | 03 |
| A2 | Slice 05 is built. Its R27 sets the rule an export follows: it reads through the record read path at the requester's binding, and its output is readable only by its requester at that binding. Search keeps no node (05 R7), so search documents are found by record id. | 05 R7, R27 |
| A3 | Slice 06 is built: `NodeContext` and the hop check (06 R2, R3), the one function that ends a piece of work with its reason (06 R4), the run identity at a stored assignment (06 R18), the envelope's `orgNodeId` (06 R36), and the ancestor-read audit (06 R57). Flow runs, steps, signals, bulk jobs, approvals and documents carry `org_node_id` (06 R9, R26, R30, R32). | 06 |
| A4 | Slice 07 is built: node admins create, suspend and resume nodes below their node, a suspension stamps `suspended_by_node` and is undone only from that node or above (07 R11), invitations to a node (07 R20–R23) and the ceiling (07 R6). | 07 |
| A5 | Slice 08 is built: node values are `setting-values` rows of scope `org-node` (08 R3), and a node with values cannot be deleted (08 R4). | 08 |
| A6 | Slice 10 is built: a node a domain names cannot be deleted (10 R7). If 10 is not built first, R39's blocker for domains is added when it is. | 10 |
| A7 | Slices 09 and 11 were specified beside this one and add tables with an `org_node_id` (09's `org_node_email_domain` and its node identity rows, 11's `org_node_usage`, `org_node_period_usage` and node quotas). Whichever of 09, 11 and 12 is built later classifies the others' tables in R27's and R46's lists (`PURGED`, `BLOCKING` or `KEPT`, each with its reason; both tests read the catalog and fail otherwise). | 09, 11 |

## 2. Behavior

The reference has no node, so the Reference column names where each rule comes from: the README's
design calls (DC n), the earlier slices' rules and the specs whose jobs this slice extends.

### Templates

`org-node-templates` is a config type (`kind: config`): it travels in the config tree, exports,
plans and bundles, and its writes broadcast `ConfigChanged` (rule 3). So a bundle (p2/36) can ship
a template, and a template's seed records are p2/36 seed records placed at a node instead of the
root.

| # | Rule | Reference |
|---|---|---|
| R1 | **The type.** Fields: `name` (the natural key, `^[a-z][a-z0-9-]{0,62}$`, immutable), `displayName` (1–100), `description` (≤ 500), `nodeType` (required, an `x-kn-ref` by key to `org-node-types`, `onDelete: restrict`), `settings` (an object of 0–50 setting keys to values, default `{}`), `adminProfile` (optional, an `x-kn-ref` by key to `profiles`, `onDelete: restrict`) and `seed` (an array of 0–200 seed records, default `[]`, kn-protocol `org-node-template-seed.v1`). Deleting a node type or a profile a template names is `409 IN_USE` (spec p2/08 G2). | rule 1; p2/36 R13 |
| R2 | **`nodeType` is not `root`:** `400 rootTypeReserved` at `/data/attributes/nodeType` (01 R10's code). A template names no parent: where its node may sit is its type's `allowedParents`, judged at each provision (R9). | 01 R1, R10 |
| R3 | **`settings` holds node values only.** Each key names a setting definition whose allowed scopes include `org-node` and that is not `protected`; otherwise `400 settingNotNodeScoped` at `/data/attributes/settings/<key>`. Each value passes the definition's schema and reference checks (08 R3) at save; a failure answers that check's code at `/data/attributes/settings/<key>`. A key the root may not hold at a node (08 R2) cannot occur: a provision never creates the root. **The writer must be allowed to write each value:** a template save (and a plan, an apply or a bundle that carries one) runs the settings write-access check for each key as its writer, as a write of that value at a node would (spec p2/31's setting checks, 07 R29's marks do not widen it at the root); a key the writer may not write is `403 FORBIDDEN` at `/data/attributes/settings/<key>`. So a template never writes a value its author could not. | 08 R1–R3, R9; p2/31 |
| R4 | **`seed` holds p2/36 seed records, with their collection.** Each item is `{collection, key, attributes, references}` (D16): `collection` an `x-kn-ref` by name to `collections` (`onDelete: restrict`); `key` 1–200 characters, unique per collection in the template (`400 uniqueItems` at `/data/attributes/seed/<i>/key`); `references` values `{collection, key}` naming another seed of the same template (`400 seedReference` at `/data/attributes/seed/<i>/references/<field>` otherwise: a template holds no ids, p2/36 C7). The collection is a user collection with `treeScope: node` (`400 seedCollectionNotNodeScoped` at `/data/attributes/seed/<i>/collection`): a seed record sits at the provisioned node, and a `tenant` collection's records sit at the root (03 R24). The seeds' references form no cycle (`400 seedCycle` at `/data/attributes/seed`), so R11 can insert them in order. Attributes are validated by the record pipeline at each provision (R11), since field rules change after a save. | p2/36 R13, C7; 03 R24 |
| R5 | **`adminProfile` is assignable.** A service or delegation profile is `400 profileNotAssignable` at `/data/attributes/adminProfile` (07 R5's code). | 07 R5 |
| R6 | **Who writes and reads templates.** Writes need `MANAGE_ORG_TREE` at a root binding (`root-only`: templates are config, 04). Reads need `MANAGE_ORG_TREE` or `VIEW_SETUP`; a node admin with `MANAGE_ORG_TREE` reads them, read-only, as it reads node types (07 R13), since it provisions from them. A caller with neither gets spec p1/08's read refusal. Agent tier `{read: true, write: "plan"}` (01 C10: `MANAGE_ORG_TREE` is not delegation-grantable). | 01 R5, C10; 07 R13 |

### Provisioning

| # | Rule | Reference |
|---|---|---|
| R7 | **`POST /api/org-node-provisions`** creates a node from a template in one `TenantTx` at the caller's binding. Body: `attributes` `name` (required, 1–200), `description`, `externalKey`, and `admin` (optional: `email`, `firstName`, `lastName`, `locale`, `timezone`, `userType`, as 07 R20's invitation takes them); `relationships` `template` (required, an `org-node-templates` item) and `parent` (required, an `org-nodes` node). In order, stopping at the first failure: the template is read `FOR SHARE` (R8); the node is created (R9); its settings are written (R10); its seed records are written (R11); the first admin is invited (R12). | rule 1; README row 12 |
| R8 | **Authority is the node create's.** A provision needs `MANAGE_ORG_TREE` and is judged as `POST /api/org-nodes` with the template's `nodeType` would be at the caller's binding: 01 R10 and R20 at a root binding; 07 R11 and R12 for a node admin (the `parent` in reach, so the new node is below; `externalKey` `403 FORBIDDEN` at `/data/attributes/externalKey`). A template the caller may not read is `400 reference` at `/data/relationships/template`, as an unknown one. Every error of the node create keeps its code and pointer (`/data/relationships/parent`, `/data/attributes/name`, …). | 01 R10, R20; 07 R11, R12 |
| R9 | **The node.** It is created through the pipeline, with every 01 check: the tree lock (01 R17), the parent's type in the template's `nodeType`'s `allowedParents` (`400 parentTypeNotAllowed` at `/data/relationships/parent`), `quota.max-tree-depth` and `quota.max-org-nodes`, `externalKey` unique in the tenant (`400 unique` at `/data/attributes/externalKey`, as 01's create answers it, 01 C12; D17), the record event and 01 R22's `org-node.created`. A provision under a suspended node is allowed, as 01 Q2 allows a create there; under a frozen node it is `409 ORG_NODE_OFFBOARDING` (R26). | 01 R9–R17, R22 |
| R10 | **The settings.** Each of the template's `settings` is written as a `setting-values` row of scope `org-node` at the new node, with 08's checks (definition scope, schema, references). The template is the provider's authority for these values: its author's right to write each one was checked at save (R3), so the provisioning caller's own permission to write setting values is not required, and a node admin's provision writes them although they may not be `nodeAdminEditable` (07 R29). A node admin cannot choose them: they are the template's, written at the root. A value that fails now (a referenced theme deleted since the save) fails the provision with that check's status and code, and `meta.template` `{member: "/settings/<key>"}`. | 08 R3; 07 R29; R3 |
| R11 | **The seed records.** Each seed is created through the record pipeline as the caller, at the new node (`orgNode` = the new node), in an order where every seed comes after the seeds it references (R4). Its id is a UUIDv5 of the namespace `kn-org-node-seed` over `<node id>/<collection>/<key>`, so a seed's references resolve without a lookup and the same template seeded at two nodes makes two distinct rows. Every pipeline stage runs: the caller's create permission on each collection, validation, owner scope's defaults, history, search and the record event (so record-triggered flows run at the new node, 06 R11). A failure fails the provision with the pipeline's status and code, and `meta.template` `{member: "/seed/<i>"}` (and the pipeline's own pointer in `meta.pointer`). | p2/36 R15, R17, R20 |
| R12 | **The first admin.** With `admin`, the caller also needs `MANAGE_USERS` (07 R20), else `403 FORBIDDEN` at `/data/attributes/admin`, and the template must name an `adminProfile`, else `400 adminProfileMissing` at `/data/attributes/admin`. The invitation is 07 R20's, at the new node, with that profile, in the same transaction: for a node admin the profile passes 07 R6's ceiling (`403 PROFILE_NOT_ASSIGNABLE` at `/data/attributes/admin`), it counts against 07 R23's rate limit, and the answer is the same whether the email had a user (07 R21). Without `admin`, nobody is invited. | 07 R6, R20–R23 |
| R13 | **All or nothing.** The node, its closure rows, its settings, its seeds, the invitation and their events and audit rows commit together or not at all. A failed provision leaves no node, value, record or invitation, and enqueues no event or mail. A retry after a lost answer with the same `externalKey` is `400 unique` at `/data/attributes/externalKey` (D17); the client then finds the node by `filter[externalKey][eq]` (01 C12). | rule 8 |
| R14 | **The answer** is `201` with `{type: "org-node-provisions", id: <the node's id>, attributes: {seedCount, settingCount}, relationships: {orgNode, template, invitation}}` (`invitation` null without `admin`), with no `Location` (`x-kn-no-location`, as 07's invitation command). There is no read route: the node is read at `/api/org-nodes/{id}`. | rule 2 |
| R15 | **The tree lock is held for the seeds.** The node create takes the tenant's tree lock and holds it to commit (01 R17), so a provision holds it while its seeds are written (at most 200, R1). A concurrent node write waits up to `org-tree.lock-timeout-ms` and then answers `503 DATABASE_BUSY` (01 C3). The audit event `org-node.provisioned` (template, node, `seedCount`, `settingCount`, `invited`) is written beside 01's `org-node.created`. | 01 R17, C3 |

### Suspension

| # | Rule | Reference |
|---|---|---|
| R16 | **A suspension is still 01's `PATCH` of `status`.** 02 R30 ends the subtree's credentials, 02 R34 stamps the cutoff, 06 R3 ends queued work at its next hop, 07 R11 records who suspended it and who may resume it. This slice changes none of that and adds R17. A frozen node takes no status `PATCH` (R26). | 01 R14; 02 R30, R34; 06 R3; 07 R11 |
| R17 | **A suspension ends the subtree's unfinished work at once.** A node write that makes a node effectively suspended (a status change to `SUSPENDED`, a move under an effectively suspended node; 02 R30's two cases) enqueues one `core.org-node.end-work` job (`NodeContext::system`, label `org-node-end-work`, 06 R2) in its transaction. The job pages the subtree's unfinished flow runs (not `SUCCEEDED`, `FAILED` or `CANCELLED`) and bulk jobs (`QUEUED` or `RUNNING`) in id order, in batches of `retention.batch-size` (p3/04 C4), each batch in its own transaction, and ends each one whose `bound_at` is at or before the effective access cutoff at the work's own node (the latest of its node's and each ancestor's `access_cutoff_at`, 02 R34, compared as 06 R3 (b) compares it) through 06 R4's function, with reason `node-suspended` (a run `FAILED` with `Flow.OrgContextEnded`, its waits closed and signals dropped; a bulk job `FAILED` with `ORG_CONTEXT_ENDED`; the audit event `work.org-context-ended`). A row another transaction holds (a step running) is skipped with `SKIP LOCKED`: its own next hop ends it (06 R3). The job's output counts what it ended and skipped. | 06 §4, R3, R4 |
| R18 | **What a suspension does not end.** Queued jobs end at their hop as today (06 R3). Approval requests at the subtree stay pending: an approver above the node may still decide them (06 R29); approvers bound inside it are revoked (02 R30). Records, settings and assignments stay. A resume restores nothing that R17 ended (02 R34, 06 R4). | 02 R34; 06 R4, R29 |
| R19 | **The end-work job is idempotent.** It reads R17's effective cutoff, never the current status (02 C17), so a job that runs after a resume still ends exactly the work bound before the suspension, and a second job for the same node ends nothing more. | 02 C17 |

### Flow tools

| # | Rule | Reference |
|---|---|---|
| R20 | **Four flow tools** (`flow-tools` catalog, `kind: core`, owner `core`): `org-node.provision` (`template` an `x-kn-ref` by key to `org-node-templates`, `onDelete: restrict`; `parent`, `name`, `description`, `externalKey`, `admin`), `org-node.suspend` and `org-node.resume` (`node`), and `org-node.offboard` (`node`). Each runs in the step's transaction at the run's node as the run's identity (06 R18) and makes exactly the decision its HTTP operation makes for that binding: R7–R15; a status `PATCH` with 01's, 02's and 07's rules (07 R11's stamp is the run's node; a resume is refused where the run's node is not at or above the stamp); R23. `org-node.offboard` runs only at a root binding (R22): in a run below the root it fails with `OrgNode.Forbidden`. It starts an offboarding only (R23): the steps that hand out or erase data need a signed-in session (R58), which a run never has. Its requester is the run's identity (06 R18); a run under a `runAs` identity (06 R19) is refused with `OrgNode.Forbidden`, so the requester is always a person who started the run. 06 R18's `root-collection` refusal does not apply to these tools: they are not record tools, and they apply 07's node-admin checks below the root. | 06 R18, R19; 07 R11; R58 |
| R21 | **Their results and errors.** `org-node.provision` outputs `{orgNode, seedCount, settingCount, invitation}`; the status tools output `{orgNode, status}`; `org-node.offboard` outputs `{offboarding}`. Each commits with its step, so a retried or resumed step never repeats it (`idempotent: true`, as `document.generate`). A refusal fails the step with `OrgNode.Forbidden` (403), `OrgNode.NotFound` (404, or a reference out of reach), `OrgNode.Conflict` (409) or `OrgNode.Invalid` (400, 422), `details.code` the HTTP answer's code and `details.pointer` its pointer. A `503 DATABASE_BUSY` is `OrgNode.Busy`, which a `Retry` may catch. | p6/12 C29 (`document.generate`) |

Implementation notes (R20, R21): `org-node.provision`'s `admin` needs 07 R20's signed-in inviter, which a run never is, so a step that names one fails `OrgNode.Forbidden` at `/data/attributes/admin` (after the template's `adminProfileMissing`). "A run under a `runAs` identity" is read from the run tree's root, `flow_run.actor_source` `RUN_AS` (a child run acts as its root; a root with no row is refused too). A `reference` or `orgNodeNotInReach` answer is `OrgNode.NotFound`. A tree lock not granted within `org-tree.lock-timeout-ms` poisons the step's transaction (kn-db `lock_org_tree`: it has only to roll back), so the tool answers `OrgNode.Busy` but the engine cannot keep the step's savepoint and retries the step's job instead: the step runs again once the lock is free, without a `Retry` (`authz_it::org_node_tools::busy_is_retryable`).

### Offboarding: start, freeze and cancel

| # | Rule | Reference |
|---|---|---|
| R22 | **Who offboards.** Every write of `org-node-offboardings` and every fetch of its export needs the new permission `OFFBOARD_ORG_NODES` (category Application Setup, `setupGrade: true`, `delegationGrantable: false`, `serviceGrantable: false`, held by the packaged System Administrator profile) at a root binding; reads are R29's. `MANAGE_ORG_TREE` alone is not enough. The operations are tagged `root-only` with no `until` (§5 Q1): a binding below the root gets `403 ORG_NODE_NOT_ENFORCED` from the tree gate (04 R14), before any read. A root caller without the permission gets `403 FORBIDDEN` on a write and spec p1/08's read refusal on a read. Agent tier `never` (reason `refused`: an erasure is a person's act). The steps that hand out or erase the customer's data also need a signed-in session (R58). | §5 Q1; 04 R14 |
| R23 | **Start.** `POST /api/org-node-offboardings` with the relationship `orgNode` (N). In one `TenantTx`, under the tree lock (01 R17), in this order: N is not the root (`409 ORG_NODE_ROOT`); neither N nor an ancestor or descendant of N is frozen (`409 ORG_NODE_OFFBOARDING`, `meta.offboarding` the other's id); N's own status is `SUSPENDED` (`409 ORG_NODE_NOT_SUSPENDED`, `meta.status`): a node below a suspended one is already effectively suspended, but the provider suspends the very node it offboards, so the act is explicit. Then N's `offboarding_id` is set (R24), the row is written (status `EXPORTING`, the requester's user and assignment, S's node count), `org-node.offboarding-started` is audited, and the export job is enqueued (R30) with `NodeContext::bound` (the requester's root assignment, 06 R2). It answers `202` with the row. Who suspended N does not matter: a root binding is at or above every stamp (07 R11). A start needs no signed-in session: it hands out and erases nothing, and a flow may start one (R20). | 01 R9, R14, R17; 07 R11 |
| R24 | **Frozen is a column, not a status.** `org_node` gains `offboarding_id uuid NULL` (a foreign key to the offboarding row) and the partial index `ix_org_node_offboarding (tenant_id) WHERE offboarding_id IS NOT NULL`. A node is **frozen** when it or an ancestor has an `offboarding_id`. Only R23 sets it and only R28 (a cancel) and R51 (the node's delete) clear it. N's `status` stays `SUSPENDED` for the whole offboarding, so 01 R14's `effectively_suspended` (which tests `status = 'SUSPENDED'`), 02's live rule, the edge's check (02 R25), the cutoff triggers and 06 R2's constructors are unchanged and hold for all of S: nobody bound in S signs in, refreshes or starts work while it is frozen. A cancel changes no status, so it stamps no cutoff and enqueues no invalidation. `org-nodes` reads gain the read-only relationship `offboarding`. | 01 R14; 02 R25, R30, R34; 06 R2 |
| R25 | **A frozen subtree takes no record write.** For every binding, the root's included: a create or a move that places a record at a frozen node, and an update or delete of a record at a frozen node (a move out of it included), is `409 ORG_NODE_OFFBOARDING`. A write whose reference field (a `LOOKUP`, a `MASTER_DETAIL` or a polymorphic reference) names a record at a frozen node is `409 ORG_NODE_OFFBOARDING` at that field's pointer, so no reference into S can appear after the start (R39); clearing such a reference is allowed. The pipeline checks before its statement, to name the pointer (`/data/relationships/orgNode` for a placement); R27's trigger is the guarantee. A write outside S whose side effect would change a row in S (a `SET NULL` or `CASCADE` from deleting a record S references, a roll-up of a master in S, p2/27) fails the same way, by the trigger. | DC 6; p2/27 |
| R26 | **A frozen subtree takes no other write.** `409 ORG_NODE_OFFBOARDING`, for every binding: any write of a frozen node (rename, move, retype, status, delete) and a node created or moved under one (a provision included); a move that would put a frozen node under another parent; an `org-assignments` create, update or delete at a frozen node; a `setting-values` write at a frozen node; an invitation to a frozen node (07 R20); a domain added to a frozen node (10), and an email domain, OIDC provider or sign-in method bound to one (09). Removing a domain, or one of 09's node-bound sign-in rows, from a frozen node is allowed (R39 needs it). Core's record-access answers `update: false` for a record at a frozen node (p6/04 C6), so kn-files adds and removes no attachment there. | 01 R17; 07 R20; 08 R3; 10 R6; p6/04 C6 |
| R27 | **The freeze is a trigger.** The tables that hold a node's data get the row trigger `kn_org_node_frozen` (`BEFORE INSERT OR UPDATE OR DELETE`): every user collection's table (03 gives each an `org_node_id`), `org_node` (on the row and its parent), `org_assignment`, `setting_value`, `org_node_invitation`, `document`, `document_record`, and `org_node_domain` (`INSERT` only, R26). It probes `ix_org_node_offboarding` for the row's tenant and stops there when no node of the tenant is frozen; otherwise it checks the old and the new `org_node_id` with one closure probe and raises SQLSTATE `KN409` (kn-db maps it to `409 ORG_NODE_OFFBOARDING`) unless the operation is a `DELETE` and the freezing offboarding's status is `PURGING` (R43). Tables of work (`flow_run` and its steps and signals, bulk jobs, approvals, `job_queue`, `outbox`, `personal_access_token`) are not frozen: no new work starts in an effectively suspended subtree (06 R2), work there may still end (06 R4, R17), and the export does not hold them. A trigger fires inside the writing statement, so a writer that passed before R23 committed already holds a transaction id (R30 waits for it). `core_org_tree::lifecycle::{FROZEN, UNFROZEN}` list every table with an `org_node_id` column, `UNFROZEN` each with its reason; the test `freeze_trigger_covers_node_tables` reads the catalog and fails on a table in neither list, or in `FROZEN` without the trigger. | 01 R14; 06 R2, R4; CLAUDE.md rule 4 |
| R28 | **Cancel.** `PATCH /api/org-node-offboardings/{id}` with `status` `CANCELLED`, from `EXPORTING`, `EXPORT_FAILED`, `EXPORTED` or `PURGE_SCHEDULED` (R57), by any caller of R22: in one `TenantTx` under the tree lock, the row is locked, N's `offboarding_id` is cleared (its status stays `SUSPENDED`, R24), the export's parts are deleted, the row keeps its counts with status `CANCELLED`, and `org-node.offboarding-cancelled` is audited. An export page in flight finishes first (it holds the row's lock, R57) and its part is deleted with the rest. From `PURGING`, `PURGE_BLOCKED` or `PURGED` it is `409 INVALID_STATUS_TRANSITION` (spec p1/06 C4's code): once a purge has started, nothing restores what it erased. A cancel needs no signed-in session: it erases nothing of the customer's. | p1/06 C4 |
| R29 | **Reading offboardings.** `GET /api/org-node-offboardings` and `/{id}` list every offboarding of the tenant to a root binding holding `OFFBOARD_ORG_NODES` or `VIEW_SETUP`: `status`, `nodeCount`, the counts R51 fills, `errorCode`, `blockers` (R39), `notBefore`, the times of each step, and the relationships `orgNode` (the id, also once purged), `requestedBy`, `confirmedBy` and `tombstone` (R53, once purged). They are never deleted (R53). The export's files and their digests are not part of the row: they are the requester's alone (R35). | 05 R27 |
| R57 | **Offboarding transitions are compare-and-set.** The only transitions: `EXPORTING → EXPORTED`, `EXPORT_FAILED` (the export job); `EXPORT_FAILED → EXPORTING` (the requester's retry, R34); `EXPORTED → PURGE_SCHEDULED` (the requester's confirm, R39); `PURGE_SCHEDULED → PURGING` (the purge job at `notBefore`, R40); `PURGING → PURGE_BLOCKED`, `PURGED` (the purge job); `PURGE_BLOCKED → PURGING` (the requester's resume, R45); `EXPORTING`, `EXPORT_FAILED`, `EXPORTED`, `PURGE_SCHEDULED → CANCELLED` (R28, and R37's expiry of an unconfirmed export). `PURGED` and `CANCELLED` are final. Each is one `UPDATE … WHERE id = $1 AND status = <from> RETURNING`; no row is `409 INVALID_STATUS_TRANSITION` for a caller and the end of the job for a job. Every export transaction and every purge transaction first locks the row `FOR UPDATE` and stops, writing nothing, unless the status is the one it works under (`EXPORTING`, `PURGING`). A confirm and the purge's start also check that N's `offboarding_id` is this row and that the manifest exists. So a cancel and a page, a cancel and a purge's start, or a confirm and a cancel cannot both win. | p1/06 C4 |
| R58 | **Handing out or erasing needs a signed-in session.** Fetching an export file (R35), erasing it early (R37), confirming a purge (R39) and resuming a blocked one (R45) need a credential whose `amr` holds `oidc`; a PAT, a delegated, service or app token is `403 OFFBOARDING_NEEDS_SESSION`. A leaked PAT can freeze a subtree (R23) or cancel an offboarding, both undone by a person, but cannot fetch the customer's data or erase it. | p6/03 C7 |

### The export

| # | Rule | Reference |
|---|---|---|
| R30 | **The export job.** `core.org-node.export` runs with the requester's root assignment (06 R2, R7) and reads as that assignment (06 R18's run identity), with the new origin `Origin::Export`. Its first step waits until every transaction that held an id when R23 committed has ended: in a fresh read-only transaction that holds no id, it reads `pg_snapshot_xmax(pg_current_snapshot())`, then polls `pg_snapshot_xmin(pg_current_snapshot())`, each poll its own read-only transaction, until it is at least that value, every 100 ms, for at most `org-tree.offboarding.quiesce-timeout-ms` (platform and tier scope, default 60 000, 1 000–600 000); past it the export fails with `errorCode` `EXPORT_BUSY` (retryable, R34). The horizon is database-wide: a long transaction of any tenant delays it, which the runbook covers (§8). With R27's trigger, no write into S can commit after this wait. The job then pages each part in id order and commits each page with its cursor on the row (R57), enqueueing its next page as a new hop of the same context (06 R3: a requester whose root assignment ends meanwhile ends the export, `errorCode` `ORG_CONTEXT_ENDED`). 06 R57's ancestor-read audit applies to its reads as to any read at the root. | 05 R27; 06 R2, R3, R7, R18, R57 |
| R31 | **What it holds,** for S at its start, each part read through its own read path at the requester's binding, so every permission, owner scope, row predicate and field rule of the requester applies: the nodes (the `org-nodes` read: `id`, `parent`, `name`, `description`, `nodeType`, `externalKey`, `status`); the assignments at S's nodes (the `org-assignments` read, with the profile's `name`); the users who hold one of them (the `users` read); the node values at S's nodes (the `setting-values` read); every record of every user collection with `treeScope: node` at S's nodes, as the record `GET` serializes it (`orgNode` included); and the documents at S's nodes with their PDFs (the `documents` read and its `file` route, p6/12). Records of `tenant` collections, record history, flow runs, bulk jobs, approvals, invitations and the audit log are not exported (§5 Q5, R52). Attachments are not copied (R36). | 05 R27; p6/12; §5 Q5 |
| R32 | **The format.** The export is a list of parts in `org_node_export_part` (`offboarding_id`, `n`, `name`, `kind`, `media_type`, `bytes bytea`, `sha256`, `rows`). An `ndjson` part is gzip-compressed JSON Lines, at most 8 MiB compressed: `nodes.ndjson.gz`, `assignments.ndjson.gz`, `users.ndjson.gz`, `settings.ndjson.gz`, `records/<collection>/<k>.ndjson.gz` (k from 1), `documents.ndjson.gz`. A `file` part is one document's PDF, `documents/<id>.pdf`. The **manifest** is a JSON document made when the last part commits: `{formatVersion: 1, offboarding, tenant, node, startedAt, finishedAt, parts: [{n, name, kind, mediaType, bytes, sha256, rows}], contents: [{part, rows, stored, hiddenFields}], complete, blockers}`, serialized once in RFC 8785 canonical form and stored with its `sha256`, so every fetch returns the same bytes. The 8 MiB part size and R30's 100 ms poll are fixed: they shape a file and a wait, not a policy two tenants could want different. | rule 2 (files are not an API) |
| R33 | **Completeness.** For each content (nodes, assignments, users, node values, each collection, documents) the manifest gives `rows` (rows exported), `stored` (rows in S, counted through a root binding under the new `ROOT_BINDINGS` label `offboarding-count`, 03 R38), and `hiddenFields` (the fields the requester's read omitted, masked or did not decrypt on any exported row). The export is `complete` when every content's `rows` equals its `stored` and every `hiddenFields` is empty. An incomplete export can be fetched, but R39 refuses to purge with it (`409 EXPORT_INCOMPLETE`): a purge never erases a row or a field its export left out. | 05 R27 |
| R34 | **Limits and failure.** The tenant's held export parts are bounded by `org-tree.exports.max-tenant-bytes` (platform, tier and tenant scope, `protected`; 1 048 576–68 719 476 736; default 2 147 483 648), counted under an advisory lock on the tenant before each part commits; past it the export fails with `errorCode` `EXPORT_TOO_LARGE` and its parts are deleted. A failed export sets `EXPORT_FAILED` with its `errorCode` and audits `org-node.export-failed`. The requester's `PATCH` `status` `EXPORTING` on an `EXPORT_FAILED` row starts it again from nothing (old parts deleted). An export that ends sets `EXPORTED`, the manifest's times and `blockers` (R39), and audits `org-node.export-ready`. | p6/12 C23 (a tenant byte cap) |
| R35 | **Only the requester fetches it.** `GET /api/org-node-offboardings/{id}/export/manifest` answers the manifest's stored bytes (`200`, `application/json`) and `GET …/export/parts/{n}` a part's bytes (`200`, `application/gzip` or `application/pdf`), each with `Content-Length`, `Content-Disposition: attachment` and the part's name, `Cache-Control: no-store` and `X-Content-Type-Options: nosniff`. Only the requester, bound to the assignment that started the offboarding, in a signed-in session (R58), may fetch them; any other caller of R22 (another System Administrator, the requester at another assignment) gets `404 NOT_FOUND`, as for a missing export. Before `EXPORTED`, or after the export is erased (R37), they are `404`. Each fetch writes `org-node.export-downloaded` (offboarding, part `n` or `manifest`, bytes) before the body; a refused audit enqueue fails the fetch (p2/11, as 06 R58). | 05 R27; p6/12 C26 |
| R36 | **Attachments stay where they are until the purge, then are held for the export.** An export copies no file. Before the purge the requester reads S's attachments through kn-files as today (kn-files asks core at the requester's binding, 06 R50). The purge records each purged record, cascaded ones included, in `org_node_purged_record` (R43), and core's record-access answers for a purged record from that ledger while the export lives: `exists` is true, `read` is true only for the requester at its assignment, `update` is false. So after the purge the requester still lists (`filter[collection]`, `filter[record]`) and downloads each record's attachments, nobody else can, nobody can change them, and kn-files' sweep does not mark them `parent-gone` (p6/04 C12). | p6/04 C6, C12; 06 R50 |
| R37 | **The export's life.** The parts are kept while the offboarding is not `CANCELLED` (R28 deletes them). An export nobody confirms is not kept for ever: an offboarding in `EXPORTED` or `EXPORT_FAILED` for `org-tree.offboarding.unconfirmed-days` (platform, tier and tenant scope; 1–90; default 30) is cancelled (R28, `errorCode` `UNCONFIRMED`). After a purge, the parts are kept until `exportExpiresAt` = `purgedAt` + `org-tree.offboarding.export-retention-days` (platform, tier and tenant scope; 1–90; default 30; §5 Q4). The requester may erase it sooner, in a signed-in session: `DELETE /api/org-node-offboardings/{id}/export` on a `PURGED` row (any other caller `404`, as R35; before the purge, `409 INVALID_STATUS_TRANSITION`: cancel instead). The job `core.org-node.export-expiry` (a seeded `scheduled-jobs` row, hourly, p3/04's job shape, with no dry-run: an erasure the customer was promised is not optional) cancels unconfirmed offboardings and erases expired exports. Erasing deletes the parts and, in batches of `retention.batch-size`, deletes `org_node_purged_record` rows while enqueueing one `records.erased` event per batch (R54): kn-files deletes those parents' attachments (R47). The row keeps `exportErasedAt`, and `org-node.export-erased` is audited. | p3/04 C4; p6/04 R10 |
| R38 | **An export is read nowhere else.** Its parts are not records: no search document, realtime message, history version, metric or list includes them, and kn-mcp has no tool for them (R22's agent tier). | 05 R27 |

### The purge

| # | Rule | Reference |
|---|---|---|
| R39 | **Confirm.** `PATCH /api/org-node-offboardings/{id}` with `status` `PURGE_SCHEDULED` and `confirmExportSha256` (64 lower-case hex): only from `EXPORTED` (R57); only by the requester at its assignment in a signed-in session (R58; another caller of R22 is `403 FORBIDDEN`, `meta.reason` `requester`: only the requester could fetch the manifest); the value equals the manifest's `sha256` (else `400 exportNotConfirmed` at `/data/attributes/confirmExportSha256`); the export is `complete` (else `409 EXPORT_INCOMPLETE`, `meta.gaps` the contents whose counts or fields differ); and nothing blocks it (else `409 ORG_NODE_PURGE_BLOCKED`, `meta.blockers`). The **blockers**, computed through a root binding under the `ROOT_BINDINGS` label `offboarding-blockers`, so no read rule of the requester hides one: a record outside S whose reference field (a `LOOKUP`, a `MASTER_DETAIL` or a polymorphic reference, by its type and id columns) names a record in S (`{kind: "reference", collection, field, count}`); a domain at a node of S (`{kind: "domain", id}`, 10 R7); an `org-node-email-domains`, `oidc-providers` or `auth-methods` item bound to a node of S (`{kind: "config", collection, id}`, 09 R5, R12). The export computes them; the confirm runs the same queries again. Then `notBefore` = now + the larger of `org-tree.offboarding.purge-delay-hours` (platform, tier and tenant scope; 0–720; default 24; §5 Q3) and `org-tree.offboarding.min-purge-delay-hours` (platform and tier scope, `protected`; 0–720; default 0), fixed on the row (a later change of either setting moves no scheduled purge), `confirmedBy` is set, `org-node.purge-scheduled` is audited, and the purge job is enqueued to run at `notBefore`. | §5 Q3; p6/03 C7 |
| R40 | **The grace period, and the purge's start.** While `PURGE_SCHEDULED`, R28's cancel stops it. At `notBefore` the purge job (`core.org-node.purge`, `NodeContext::system`, label `org-node-purge`) takes `PURGE_SCHEDULED → PURGING` (R57) in its first transaction, with `purgeStartedAt`; a cancelled row ends the job. In the same transaction it runs R39's blocker queries once more over all of S and, if any row is found, takes `PURGING → PURGE_BLOCKED` (R45) before anything is erased. From `PURGING` on, the purge is irreversible (R28). Each phase below runs in batches of `retention.batch-size`, each batch its own `TenantTx` bound at the root under the label, locking the row (R57) and committing its progress (phase and cursor) on it, so a crash resumes where it stopped. (Implementation: one job runs steps for at most 120 s, then enqueues a fresh job; a failed step is retried, 10 attempts; the hourly `core.org-node.export-expiry` enqueues again a `PURGE_SCHEDULED` or `PURGING` row with no purge job queued.) | p3/04 C4 |
| R41 | **Phase 1: work.** R17's function ends every unfinished flow run and bulk job at S's nodes, whatever its `bound_at`, with reason `node-purged`; a row held by a running step is waited for (`FOR UPDATE`, bounded by the lock timeout, and the batch retried). `job_queue` and `job_queue_dead` rows at S's nodes, and `outbox_dead` rows at S's nodes, are deleted. | 06 R4, R37 |
| R42 | **Phase 2: the subtree's other rows** (before the records, because some reference them). At S's nodes: `flow_run`, `flow_run_step`, `flow_signal` (06 R9); `bulk_job`, `bulk_job_row`, `bulk_job_result` (06 R30); `approval_request`, `approval_assignment` (06 R26); `document` and `document_record` (06 R32: the export holds the PDFs), lowering the tenant's `document_usage` by their bytes in the same transaction (p6/12 C23); `org_node_invitation` (07 R20); `setting_value` of scope `org-node` (08 R3); `operation_plan` rows whose `org_assignment_id` is an assignment at S (06 R33). Beside these, rows outside S that hold a record of S in a typed record-id column (a `bulk_job_row` or `bulk_job_result` of a job bound outside S whose `record_id` is in S) are deleted too. | 06 R9, R26, R30, R32, R33; 07 R20; 08 R3; p6/12 C23 |
| R43 | **Phase 3: the records.** For each user collection with `treeScope: node`, in pages of S's rows by id, in one transaction per page: the page's rows are locked (`FOR UPDATE`); every reference field of any collection that targets this one is checked for a row outside S naming a locked row (a defect guard after R40's check: R25 and R27 make it impossible), and if one exists the purge stops at `PURGE_BLOCKED` (R45); the page's `MASTER_DETAIL` descendants that its delete will cascade to (all in S, by the check) are collected; then, for the page and those descendants: their `data_record_version` rows are deleted (history outlives a record, p2/30 R8, so the purge removes it), their `search_document`, `search_retry` and `search_coverage` rows are deleted (so no reindex brings them back, 05 R7), their `(collection, id)` pairs are written to `org_node_purged_record` with the offboarding's id, the page's rows are deleted (R27's trigger allows it under `PURGING`), and one `records.purged` event per collection (R54) is enqueued, for modules and the search indexer. No record event is written: `records.purged` is the event. | p1/07 (`ON DELETE CASCADE`); p2/30 R8; 05 R7 |
| R44 | **Phase 4: the history of records already deleted.** A record deleted at a node of S before the offboarding left its versions behind (p2/30 R2, R8), and history has no node column (05 R12). The purge deletes every `data_record_version` row of a record id with no live row whose newest version's snapshot names a node of S as its `orgNode`. A record that moved out of S keeps its whole history: its history follows the record (05 R12). | p2/30 R2, R8; 05 R12 |
| R45 | **A blocked purge waits.** `PURGE_BLOCKED` sets `blockers` (what R40 or R43 found), audits `org-node.purge-blocked`, and stops. A block at R40 erased nothing yet; a block at R43 means a writer got past R27, a defect, and is logged as an error. The provider removes the reference, and the requester, in a signed-in session (R58), `PATCH`es `status` `PURGING` (R57), which re-runs R40's check and resumes at the stored phase and cursor. A blocked purge is never cancelled (R28). | rule 8 |
| R46 | **Every table with a node is covered.** `core_org_tree::lifecycle::PURGED` lists each kn-core table with an `org_node_id` column and the phase that deletes its rows at S; `BLOCKING` lists those whose rows block the purge instead (`org_node_domain`: removed by the provider, R39; slice 09's node-bound `org_node_email_domain`, `oidc_provider` and `auth_method`: configuration, removed through its API so its audit and events go out, R39); `KEPT` lists those kept, each with its reason (`org_node_tombstone`, R53; `outbox`: the purge's own `records.purged` and `org-node.purged` rows, published and removed by the relay as any event, rule 8). The test `purge_covers_every_node_table` reads `information_schema.columns` for every schema core migrates and fails on a table with an `org_node_id` column in none of the three, and on a table with a typed record-id column (`record_id` beside a collection column) that R42 or R43 does not name or R52 does not keep with a reason. The columns that name an actor's node rather than a row's (`audit_event.actor_org_node_id`, 06 R56) are not `org_node_id` and stay (R52). | A7; 06 R37 |
| R47 | **kn-files holds, then erases.** kn-files' consumer `kn-files-record-deletes` also filters `kelta.record.erased.>` on `KELTA_RECORDS` (R54). For each `(collection, id)` in one, it does what a `DELETED` record event does today (p6/04 C11): the parent's rows become `DELETING` and their objects are deleted, and kn-files' byte usage drops as for any delete. kn-files does not subscribe to `records.purged`: the files are held until R37's erasure, through R36's ledger. | p6/04 C11 |
| R48 | **Phase 5: assignments and tokens.** Every assignment at S's nodes is deleted, with 02 R29's removal: the PATs bound to it are revoked in the same transaction (`pat.` and `pid.` markers), and `kn.inval.principal.<userId>` is enqueued for each user once, so kn-identity revokes every grant bound to a missing assignment (reason `assignment-removed`) and the edge drops its cached principals. S's grants were already revoked at the suspension (02 R30). | 02 R29, R30 |
| R49 | **Phase 6: the accounts only S held** (§5 Q2). Before phase 5, the purge stores the users who held an assignment at S. After it, each such user is anonymized if, under its `platform_user` row lock (07 R18's lock), it has no assignment left, is not `SERVICE`, holds no platform-admin grant and is not the requester: every personal attribute (`email`, `username`, `firstName`, `lastName`, `phone`, and every tenant-added `users` field) becomes null, `status` becomes `ANONYMIZED` (spec p1/06 R18: set only by anonymization) with `statusChangedAt`, `kn.inval.principal.<userId>` is enqueued, and `user.anonymized` is audited (system actor, the offboarding in `details`). A user who also holds an assignment elsewhere keeps its account and loses only S's assignments; an assignment granted elsewhere while the purge runs is seen under the lock and keeps the account. | p1/06 R18; 07 R18 |
| R50 | **kn-identity erases an anonymized user's credentials.** kn-identity's user rule, run on `kn.inval.principal.<userId>` and by its gap sweep, finds the user `ANONYMIZED` and, in one transaction under the user lock: revokes every grant (reason `user-anonymized`), and deletes the user's password credential, MFA factors and recovery codes, federated identities, device approvals and pending invitations or claim links. It keeps only rows its own retention removes (revoked grants, its audit queue). A sign-in for an anonymized user fails as for an unknown login. | p1/09b; p5/05; p5/06 |
| R51 | **Phase 7: the nodes and the tombstones.** In one `TenantTx` under the tree lock: a last probe of every `PURGED` table finds no row at S (else the purge goes back to its first phase with rows left, which R25–R27 make impossible, and logs an error); a tombstone is written per node of S (R53); S's closure rows and nodes are deleted, leaves first; the row becomes `PURGED` with `purgedAt`, `exportExpiresAt` and its counts (`nodes`, `records` by collection, `assignments`, `anonymizedUsers`, `documents`); one `org-node.purged` event (`orgNodeId` N, through the outbox) and its audit event are written. | 01 R13, R17 |
| R52 | **What a purge keeps.** The audit log (ids, field names and counts, never values, 01 R22, p2/11), kept by its own retention; the offboarding row and the tombstones (R53); events already published, kept by their stream's retention; flow runs and steps bound outside S whose state or output holds a value of S's records (free JSON is not searched), kept by p3/04's flow-run retention; kn-notify's email log, kept by its retention (p3/04); kn-identity's revoked grants (R50). Records of `tenant` collections and every node outside S are untouched. Module state is the module's: it learns of the purge from `records.purged` and `org-node.purged` (06 R40, R46). | p2/11; p3/04; 06 R40, R46 |

### Tombstones and events

| # | Rule | Reference |
|---|---|---|
| R53 | **Tombstones.** `org-node-tombstones` is a read-only system collection (`kind: log`, `treeScope: root`, table `org_node_tombstone`; §10 D3), one row per purged node: `id` (the node's id), `parent` (the parent's id, a node or another tombstone), `nodeType` (the type's name, copied: no foreign key, so a type a tombstone names can still be deleted), `externalKey`, `depth`, `offboarding` and `purgedAt` (§5 Q6). It holds no `name` or `description`. Reads need `MANAGE_ORG_TREE` or `VIEW_SETUP` at a root binding (`root-only`). Rows are never deleted. A new node may take a purged node's `externalKey` (the unique index covers live nodes only). Node ids are UUIDv7 and never reused, so an id in the audit log, a finished `job-run` or an event resolves to a node or a tombstone. | 01 C12 |
| R54 | **Events and audit.** New audit types (spec p2/11, kn-protocol's catalog first; target `org-node` or the new `org-node-offboarding`): `org-node.provisioned`, `org-node.offboarding-started`, `org-node.offboarding-cancelled`, `org-node.export-ready`, `org-node.export-failed`, `org-node.export-downloaded`, `org-node.purge-scheduled`, `org-node.purge-blocked`, `org-node.purged`, `org-node.export-erased`, `user.anonymized`. They name ids, counts and statuses, never a node's name, an `externalKey` or a record value. New platform events through the outbox, on `KELTA_RECORDS`: `records.purged` (subject `kelta.record.purged.<tenantId>.<collection>`) and `records.erased` (subject `kelta.record.erased.<tenantId>.<collection>`; §10 D1), both `{collection, ids (1–500), offboarding}` with `orgNodeId` N; and `org-node.purged` (`{offboarding, nodes}`). | rule 8; p2/11 |

### Tags and isolation

| # | Rule | Reference |
|---|---|---|
| R55 | **Tags** (`x-kn-tree`, 04): `POST /api/org-node-provisions` `subtree-admin`; `GET /api/org-node-templates[/{id}]` `subtree-admin` (read-only for a node admin, R6) and every template write `root-only`; every `org-node-offboardings` and `org-node-tombstones` operation `root-only` with no `until`. Agent tiers (`x-kn-agent`, p8/04): provisions `{expose: tool, tier: plan, gate: {system: MANAGE_ORG_TREE}}`; offboardings, their export files and tombstones `{expose: never, reason: refused}`. kn-mcp leaves them out below the root (06 R54) and 06 R67 keeps delegated node administration refused. | 04 R3, R14; 06 R54, R67 |
| R56 | **Tenant isolation.** Another tenant's template, offboarding, export file or tombstone is `404` by id, and as a reference (a provision's `template` or `parent`, an offboarding's `orgNode`) `400 reference`. A sibling subtree's node is not a node admin's provision parent (`400 orgNodeNotInReach`, 07 R11). | CLAUDE.md rule 4; 07 R11 |

## 3. Deliberate changes

No reference for the tree: these are the extractor's design calls on top of the README's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **A template is config, its seeds inline** (R1, R4): one config item holds the node type, the node values, the first admin's profile and up to 200 p2/36 seed records. | yes | Rule 1: a customer's starting point is the provider's data, reviewed and moved like any config (plans, bundles, git). A bundle cannot be the template itself: the server never stores a bundle (p2/36 R3), and a bundle's seeds are written once per tenant at the root. Node values cannot travel in the tree on their own (08 R7); inside a template they name no node. |
| C2 | **A provision is one transaction** (R13), not p2/36's two steps. | yes (no partial node) | p2/36 seeds after config because a bundle may create the collections its seeds use (rule 3). A template's collections already exist (R4's `x-kn-ref`), so nothing waits for a registry, and a provision that half-fails would leave a customer node with no data or no admin. The cost is the tree lock held during at most 200 seed writes (R15). |
| C3 | **Seed ids are derived from the node** (R11): UUIDv5 over `<node>/<collection>/<key>` in a namespace of its own. | yes | p2/36 R17 derives from the bundle name, which would collide at a second node. With the node in the hash, references resolve without a lookup, as in p2/36. A seed is written once, with its node; there is no provenance row and no re-seed, because a provision never runs twice for one node (R13). |
| C4 | **The template authorizes its settings** (R10): a node admin's provision writes values that are not `nodeAdminEditable`. | yes | The provider wrote the values at the root; the node admin chooses only which template, within reach. Seeds stay the caller's own writes (p2/36 R20): a seed is a record, and a record write is always judged as its writer. |
| C5 | **Suspension ends work at once** (R17), by a job that reads the cutoff. | yes (`Flow.OrgContextEnded` without waiting for a hop) | 06 ends work at its next hop, which for a run waiting on a timer can be weeks: until then it holds 06 R63's delete guard and looks alive. One job per suspension keeps the node write small (02 C7's reason for its PAT job). |
| C6 | **An offboarding freezes a subtree for every binding** (R24–R27), the root included, by a column and a trigger. | yes | The export must be the data the purge erases. A root writer changing a customer's record after the export would have that change erased unexported. A column, not a new status, leaves 01's `effectively_suspended`, the cutoff triggers and every check built on them as they are (a new status would have reopened the subtree's credentials). A trigger, not a list of writers, also catches side effects of writes outside S (cascades, roll-ups) and writers nobody listed; the partial index makes it free for a tenant with no offboarding. |
| C7 | **The export waits out in-flight writers** (R30) by transaction ids, not by time. | no | R27's trigger fires inside the writing statement, so a writer that passed it before the start holds an id; waiting until the oldest running id passes the start's `xmax` is sound with no assumption about how long a transaction lives. A shared lock on every record write would cost every tenant for a rare event. |
| C8 | **The export lives in core's database, bounded** (R32, R34), and **copies no attachment** (R36). | yes | Records and document PDFs are bounded and already in core (p6/12 stores PDFs); a tenant byte cap bounds the copy as p6/12 C23 bounds documents. Attachments can be gigabytes, so they stay in kn-files and are held through a ledger core already answers from (record-access, p6/04 C6). This needs no call from core to kn-files and no new kn-files route: kn-files only learns when to erase (R47). |
| C9 | **The purge proves the export was fetched** (R39): the confirmation is the manifest's digest, which only the requester can read. | yes | 05 R27 makes the export the requester's alone; the digest makes "the caller fetched the export it is about to rely on" a check, not a promise. The manifest lists every part's digest, so the client can check the parts. |
| C10 | **A grace period before an irreversible step** (R39, R40). | yes | The purge erases a customer for good. A delay, cancellable, catches a wrong node or a wrong customer without making the export a backup. 0 is allowed for a tenant that wants none. |
| C11 | **The purge bypasses the record pipeline** (R43, R44). | yes (no record events, no history) | A pipeline delete writes a `DELETED` version holding the full record (p2/30 R2), runs record-triggered flows and validation rules, and emits an image per record: the opposite of erasure. The purge deletes each page's history, search rows and records in one transaction, so nothing derived can come back, never writes outside S (R40's and R43's checks), and tells consumers once per page (`records.purged`). |
| C12 | **The accounts only the subtree held are anonymized** (R49, R50). | yes | They are the customer's people: an email and a name with no assignment left are personal data with no use. kn-identity deletes their credentials, so no secret outlives the person. A user who works elsewhere in the tenant keeps its account. |
| C13 | **Tombstones keep ids, the type and the `externalKey`, not names** (R53). | yes | The provider must be able to answer "what happened to customer X" by its own key (a CRM id), and every id in the audit log must resolve. The name is the customer's. |
| C14 | **Offboarding is the root's, behind its own permission** (R22). | yes | §5 Q1. A permission the provider grants, not a fixed role, keeps it data (rule 1). |
| C15 | **Offboarding steps are compare-and-set** (R57). | yes (`409` on a lost race) | A cancel, a page, a confirm and the purge's start race by design (a person and a job); one conditional `UPDATE` per transition and the row lock in every job transaction leave exactly one winner, with no state where the purge runs unfrozen or with no export. |
| C16 | **Handing out or erasing a customer's data needs a signed-in session** (R58). | yes | A PAT is a long-lived secret in scripts. As p6/03 C7 does for sandboxes, the irreversible and data-revealing steps need a person who signed in; a start and a cancel stay open to automation. |

## 4. Not in this slice

| What | Why | Where |
|---|---|---|
| A node admin offboarding a node below it | §5 Q1: root-only in this slice; opening it is a tag change plus 07 R11's stamp rule | a later slice, on a provider's ask |
| Record history in the export | §5 Q5: the export is the customer's current data | — |
| A general record export (CSV, JSON) of any reach | `dataops.data-export` stays `later`; R30's machinery is the offboarding's only | a later slice |
| Restoring a subtree from its export | An export is a hand-back, not a backup; an import is a provision plus a bulk job | — |
| Automatic removal of a node's custom domains | Removal releases a host and its keys (10 R6); the provider does it, and R39 lists the domains | — |
| Seeds that reference records outside the template | A template holds no ids (p2/36 C7) | a later slice, by bundle seed key |
| Erasing a module's own copies | A module's state is the module's (06 R46); it receives `records.purged` and `org-node.purged` | the module |
| kn-notify's email log of the subtree's recipients | Kept by its retention (p3/04) | — |
| Anonymizing one user on its own (`core.identity-data.anonymization`) | Stays `later`; R49 anonymizes only what a purge leaves with no assignment | — |
| A legal hold that stops a purge | No provider asked; R40's cancel covers a mistake | a later slice |

## 5. Questions for Craig

Product calls only, each with a recommendation. All six are decided as recommended (Craig's
standing approval, 2026-12-13: "approve all recommendations and PR's").

**Q1. Who may offboard a node?** Offboarding erases a customer's data for good, and the provider
is usually the one answerable for it. Node admins already create, suspend and delete empty nodes
below them (07). **Recommendation:** only a root binding holding a new permission,
`OFFBOARD_ORG_NODES` (setup grade, not delegation-grantable, held by System Administrator). A node
admin suspends its customers; the provider offboards them. Opening it to node admins later is a tag
change plus 07 R11's stamp rule. ✅ **Decided as recommended** (Craig's standing approval,
2026-12-13): root-only, behind `OFFBOARD_ORG_NODES` (R22).

**Q2. What happens to the accounts of the customer's people?** A user whose every assignment was in
the purged subtree keeps an email and a name and can sign in nowhere. **Recommendation:**
anonymize it in the purge (personal attributes cleared, `ANONYMIZED`), and have kn-identity delete
its credentials. A user who also works elsewhere in the tenant keeps its account and loses only
the subtree's assignments. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13):
R49, R50.

**Q3. Should the purge wait after it is confirmed?** **Recommendation:** yes, 24 hours by default,
cancellable until it starts, a tenant setting from 0 to 720 hours. ✅ **Decided as recommended**
(Craig's standing approval, 2026-12-13): `org-tree.offboarding.purge-delay-hours`, default 24
(R39, R40).

**Q4. How long is the export kept after the purge?** It is a full copy of the customer's data.
**Recommendation:** 30 days by default (a tenant setting, 1 to 90), then erased with its held
attachments; the requester can erase it sooner. ✅ **Decided as recommended** (Craig's standing
approval, 2026-12-13): `org-tree.offboarding.export-retention-days`, default 30 (R37).

**Q5. Does the export include record history?** History holds every past value, often more than
the current data, and the customer asked for its data, not an audit of it. **Recommendation:** no.
The export holds the current records, nodes, assignments, users, node values and documents; the
purge erases the history with the records. ✅ **Decided as recommended** (Craig's standing
approval, 2026-12-13): R31.

**Q6. What does the tombstone keep?** **Recommendation:** the node's id, parent id, type,
`externalKey`, depth, offboarding and time; not its name or description. The `externalKey` is the
provider's own handle for the customer, so the provider can still answer "what happened to
customer X"; the name is the customer's. ✅ **Decided as recommended** (Craig's standing approval,
2026-12-13): R53.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/` (every case `forSlice('p9/12')`), with their
helpers in `support/lifecycle.ts`. Internal rules are tests the implementer writes; the names below
are the ones this spec expects, and the PR may rename them by updating this table. DB tests run
against a real Postgres (kn-core's `*_it` targets).

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3, R4, R5 | `provisioning.spec.ts › a template is checked when it is saved` (root type, a key without the org-node scope, a `tenant` collection, an unknown seed key, a cycle, a repeated key); kn-core `core_org_tree::templates::tests::{seed_order_is_topological, admin_profile_is_assignable, values_checked_against_definitions}`; kn-core DB `authz_it::org_node_templates::{save_checks_setting_write_access, apply_checks_setting_write_access}`, `authz_it::org_node_provisions::a_seed_reference_is_served_and_provisioned` (D16); `kn_core::tests::published_config_schemas_are_generated` (`org-node-templates.v1`) | black-box; kn-core unit; DB |
| R6 | `provisioning.spec.ts › a node admin reads templates and writes none`; `provisioning.spec.ts › a member cannot provision` (and cannot read templates) | black-box |
| R7, R9, R10, R11, R14 | `provisioning.spec.ts › a node is provisioned from a template in one step` (the node's type, the node value, the seeds at the node with resolved references, the answer's counts); kn-core DB `authz_it::org_node_provisions::{node_admin_writes_a_value_it_cannot_write_itself, no_location_header}` | black-box; DB |
| R8 | `provisioning.spec.ts › a node admin provisions below its node only` (A2 as parent passes; B and the root are `orgNodeNotInReach`; an `externalKey` is `403`); `provisioning.spec.ts › a member cannot provision` | black-box |
| R11 (ids) | `provisioning.spec.ts › one template seeds two nodes with distinct records`; kn-core `core_org_tree::templates::tests::seed_id_is_derived_from_the_node` | black-box; kn-core unit |
| R12 | `provisioning.spec.ts › a provision invites its first admin` (an assignment at the new node with the template's profile; without an `adminProfile`, `adminProfileMissing`); kn-core DB `authz_it::org_node_provisions::admin_needs_manage_users`; `provisioning.spec.ts › a node admin's provision keeps the ceiling` (`403 PROFILE_NOT_ASSIGNABLE`, and nothing is created) | black-box; DB |
| R13 | `provisioning.spec.ts › a failed seed leaves nothing`; kn-core DB `authz_it::org_node_provisions::failure_enqueues_nothing` (no outbox, invitation or audit row) | black-box; DB |
| R15 | kn-core DB `authz_it::org_node_provisions::holds_the_tree_lock_for_its_seeds` (a concurrent node write waits, then `503` past `org-tree.lock-timeout-ms`), `…::audits_provisioned` | DB |
| R16, R18 | `provisioning.spec.ts › suspension ends waiting runs at once` (a resume revives nothing); 02's and 07's own cases stay green | black-box |
| R17 | `provisioning.spec.ts › suspension ends waiting runs at once` (no signal is sent); kn-core DB `authz_it::org_node_end_work::{ends_runs_and_bulk_jobs, skips_a_locked_run, a_move_under_a_suspended_node_enqueues_it, pages_in_batches}` | black-box; DB |
| R19 | kn-core DB `authz_it::org_node_end_work::{reads_the_cutoff_not_the_status, a_second_job_ends_nothing_more}` | DB |
| R20, R21 | `provisioning.spec.ts › the status tools act within reach` (a run at A suspends A2; on B it fails `OrgNode.NotFound`); kn-core DB `authz_it::org_node_tools::{provision_commits_with_the_step, offboard_below_the_root_is_forbidden, offboard_under_run_as_is_forbidden, busy_is_retryable, a_run_below_the_root_acts_within_its_subtree}` (D18); kn-core `org_lifecycle::tools::tests::{org_node_tools_are_catalogued, answers_map_to_their_tool_names}` | black-box; DB; unit |
| R22 | `offboarding.spec.ts › only a root holder of OFFBOARD_ORG_NODES offboards` (a member `403`); `provisioning.spec.ts › a node admin cannot offboard` (`403 ORG_NODE_NOT_ENFORCED`); kn-core DB `authz_it::offboarding::manage_org_tree_alone_is_refused`; kn-core `core_model::package::tests::agent_tiers_match_the_write_permission` (offboardings `never`) | black-box; DB; unit |
| R23 | `offboarding.spec.ts › an offboarding needs a suspended node that is not the root` (active `409 ORG_NODE_NOT_SUSPENDED`, root `409 ORG_NODE_ROOT`; the node again, a descendant and an ancestor `409 ORG_NODE_OFFBOARDING`); kn-core DB `org_tree_it::offboarding::start_refuses_in_order`, `authz_it::offboarding::start_refusals_and_the_freeze` | black-box; DB |
| R24 | `offboarding.spec.ts › an offboarding needs a suspended node that is not the root` (the node stays `SUSPENDED` with its `offboarding` relationship); `offboarding.spec.ts › an offboarding freezes its subtree` (a status `PATCH` to `ACTIVE` is `409`); kn-core DB `org_tree_it::offboarding::{frozen_subtree_stays_effectively_suspended, cancel_stamps_no_cutoff}`; 02's `revocation.spec.ts` cases stay green | black-box; DB |
| R25 | `offboarding.spec.ts › an offboarding freezes its subtree` (a create at a frozen node, an update, a move in, a move out, a delete and a reference from outside are `409 ORG_NODE_OFFBOARDING`; clearing a reference passes, in the blocker case); kn-core DB `records_it::freeze::{frozen_subtree_refuses_record_writes, an_outside_delete_that_sets_null_inside_is_refused, a_rollup_into_the_subtree_is_refused}` | black-box; DB |
| R26 | `offboarding.spec.ts › an offboarding freezes its subtree` (a child node, a rename, a move, an assignment and a node value at a frozen node are `409`); kn-core DB `authz_it::record_access::frozen_record_is_not_updatable`, `authz_it::offboarding::start_refusals_and_the_freeze` (a node status, a setting value, an assignment, an invitation, a domain added and a provision at the frozen node; a domain removed passes) | black-box; DB |
| R27 | kn-core DB `org_tree_it::offboarding::{freeze_trigger_covers_node_tables, trigger_fires_inside_the_statement, partial_index_probe_when_nothing_is_frozen, delete_passes_only_while_purging}`, `records_it::freeze::record_delete_passes_only_while_purging` | DB |
| R28 | `offboarding.spec.ts › a purge needs the fetched manifest's digest` (a cancel while scheduled: `SUSPENDED` with no `offboarding`, the manifest `404`, a write at A2 passes, no restart from `CANCELLED`); kn-core DB `org_tree_it::offboarding::{cancel_waits_for_an_export_page_and_deletes_its_part, purging_cannot_be_cancelled}` | black-box; DB |
| R29 | `offboarding.spec.ts › offboardings are listed without their files` | black-box |
| R30 | kn-core DB `authz_it::offboarding_export::quiesce_timeout_is_export_busy` (a transaction holding an id across the start: `EXPORT_BUSY`, then the retry passes once it ended), `…::ends_when_the_requester_loses_its_root_assignment` (the requester's root assignment suspended mid-export: `EXPORT_FAILED`, `ORG_CONTEXT_ENDED`, nothing held), `…::a_user_part_without_manage_users_is_incomplete` (the export reads as the requester) | DB |
| R31, R32 | `offboarding.spec.ts › the export holds the subtree and nothing else` (nodes, assignments, users, node values and the records of A2 and D, none of A1's or B's; each part's digest is the manifest's); kn-core DB `authz_it::offboarding_export::export_holds_only_the_subtree_and_only_the_requester_fetches` | black-box; DB |
| R33 | kn-core DB `authz_it::offboarding_export::a_user_part_without_manage_users_is_incomplete` (a requester without `MANAGE_USERS`: `users` `rows` < `stored`, `complete` false, the confirm `409 EXPORT_INCOMPLETE` naming `users`); `offboarding.spec.ts › the export holds the subtree and nothing else` (`complete` is true); kn-core DB `authz_it::offboarding_export::a_masked_field_makes_it_incomplete` (a field hidden from the requester's profile: the content's `hiddenFields` names it, `complete` false, the confirm `409 EXPORT_INCOMPLETE` naming it) | DB; black-box |
| R34 | kn-core DB `authz_it::offboarding_export::a_failed_export_restarts_from_nothing`, `…::export_holds_only_the_subtree_and_only_the_requester_fetches` (the stored manifest is its own RFC 8785 form), `…::tenant_cap_fails_the_export` (`EXPORT_FAILED`, `EXPORT_TOO_LARGE`, no part held), unit `org_lifecycle::export::tests` | DB |
| R35 | `offboarding.spec.ts › only the requester fetches the export` (the headers; a second System Administrator at the root, a member and tenant B get `404` or `403`); kn-core DB `authz_it::offboarding_export::export_holds_only_the_subtree_and_only_the_requester_fetches` (the headers, the audit, another admin, a member and tenant A refused) | black-box; DB |
| R36 | `offboarding.spec.ts › attachments are held for the export, then erased` (needs kn-files: after the purge the requester lists and downloads the record's attachment and the second System Administrator cannot); kn-core unit `internal::record_access::tests::purged_record_answers_from_the_ledger` (`exists` true, `read` the requester at its assignment only, never through a delegation, `update` false), DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (the ledger is exactly S's records) | black-box; DB |
| R37 | `offboarding.spec.ts › attachments are held for the export, then erased` (an early erase by the requester; the attachment's download link is `404` afterwards); kn-core DB `authz_it::offboarding_export::early_erase_only_after_the_purge` (the ledger drained in batches; each `records.erased` read as kn-files' `consumer::received` reads it: subject tenant token, `X-Tenant-Id`, `X-Org-Node-Id`, envelope `tenantId`, collection, 1–500 ids), `authz_it::offboarding_export::{expiry_job_erases_without_dry_run, an_unconfirmed_export_is_cancelled}`, unit `org_lifecycle::erase::tests::batches_group_by_collection_and_cap_ids` | black-box; DB |
| R38 | kn-core `scan::export_parts_are_read_only_by_their_routes` | unit |
| R39 | `offboarding.spec.ts › a purge needs the fetched manifest's digest` (a wrong digest `400`; the second System Administrator `403`); `offboarding.spec.ts › a reference from outside blocks the purge until it is removed`; kn-core DB `authz_it::offboarding_purge::the_confirm_is_the_requesters_and_blockers_refuse_it` (another admin `403` `requester`, a PAT `403 OFFBOARDING_NEEDS_SESSION`, an outside reference `409 ORG_NODE_PURGE_BLOCKED`, the default 24 h fixed on the row, `org-node.purge-scheduled`), `authz_it::offboarding_purge::never_runs_without_a_confirmed_export` (a wrong digest `400 exportNotConfirmed`), `authz_it::offboarding_purge::{delay_floor_wins, a_later_setting_moves_no_scheduled_purge, a_domain_blocks_the_confirm, node_bound_config_blocks_the_confirm}`. A polymorphic reference has no test: only system collections declare one (`reference.typeField`; a tenant's field on a system collection is refused, p1/07 C15), and those (`approval-requests`, `approval-assignments`, `flow-runs`) are work R42 deletes at S and R52 keeps outside S, so R39's polymorphic branch has no row to find today; the blocker query handles one should a user collection ever declare it | black-box; DB |
| R40 | `offboarding.spec.ts › a purge needs the fetched manifest's digest` (a cancel while scheduled); kn-core DB `authz_it::offboarding_purge::{never_runs_without_a_confirmed_export, a_block_at_the_start_erases_nothing}` (a job enqueued for an unconfirmed or cancelled row does nothing), `…::{runs_at_not_before, resumes_after_a_crash_at_each_phase}` (every step's commit followed by a fresh job, the outside fingerprinted as in `never_writes_outside_the_subtree`), `authz_it::offboarding_export::expiry_job_erases_without_dry_run` (a scheduled purge whose job is gone is enqueued again) | black-box; DB |
| R41 | kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (the full purge), `…::ends_unfinished_work_first` (a run bound after the suspension's cutoff ends `node-purged`, then goes; a run outside S runs on) | DB |
| R42 | kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (documents and node settings outside S fingerprinted), `…::one_row_of_each_table_at_s_and_lowers_document_usage` (a row at S of every table `PURGED` lists, gone after the purge; the document's stored bytes leave `document_usage`; `purgedDocuments` 1) | DB |
| R43 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (the records are `404`, their `_history` is empty); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (every row outside S and every row of the other tenant fingerprinted before and after; the records `404`, their versions gone, the ledger exactly S's records) | black-box; DB |
| R44 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (a record deleted at D before the offboarding has no `_history` left); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (a record deleted at S before), `…::a_record_moved_out_keeps_its_history` (with a tracked record deleted at S before, D19) | black-box; DB |
| R45 | kn-core DB `authz_it::offboarding_purge::a_block_at_the_start_erases_nothing` (a reference written past the freeze blocks at the start, nothing in the ledger, `org-node.purge-blocked`, a cancel `409`, a PAT resume `403`, the requester's resume after the reference is gone ends `PURGED`) | DB |
| R46 | kn-core DB `authz_it::offboarding_purge::purge_covers_every_node_table` (node columns and typed record-id columns); unit `core_org_tree::lifecycle::tests::purge_lists_are_disjoint` | DB; unit |
| R47 | `offboarding.spec.ts › attachments are held for the export, then erased` (the row, at once); kn-files DB `consumer::it::records_erased_deletes_each_parent`, `…::records_purged_is_not_subscribed` | kn-files DB |
| R48 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (the assignments are gone); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (no assignment at S left), `…::revokes_the_pats_and_enqueues_each_user_once` | black-box; DB |
| R49 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (the owned user is `ANONYMIZED` with no email; the shared user keeps its account and its assignment at B); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (the owned user `ANONYMIZED` with no email, the others kept, one `user.anonymized`), `…::an_assignment_granted_elsewhere_meanwhile_keeps_the_account` | black-box; DB |
| R50 | kn-identity DB `it::sweeps::anonymized_user_loses_every_credential`, `it::sign_in::anonymized_user_is_an_unknown_login` | kn-identity DB |
| R51 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (the nodes are `404`); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (nodes and closure rows gone, counts, `exportExpiresAt`, one `org-node.purged`) | black-box; DB |
| R52 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (A1's and B's records and A stay) | black-box |
| R53 | `offboarding.spec.ts › a purge erases the subtree and leaves tombstones` (a tombstone per node with the `externalKey` and no name; the `externalKey` is free again); kn-core DB `authz_it::offboarding_purge::never_writes_outside_the_subtree` (one tombstone per node), `…::tombstones_hold_no_key_or_type` (the `externalKey` served and free again, no name, the type only a tombstone names deleted) | black-box; DB |
| R54 | kn-protocol `schemas/events/examples/audit.org-node.*.json`, `records-purged.json` and `records-erased.json` validate (`scripts/org-tree-contract.test.mjs`); kn-core DB `org_tree_it::audit_names_no_provider_text` | protocol; DB |
| R55 | `tagging.spec.ts › the open operations are exactly the expected set` (its `OPEN` list gains the provisions and template reads in the implementation PR); kn-protocol lint | black-box; protocol |
| R56 | `offboarding.spec.ts › another tenant sees none of it`; `provisioning.spec.ts › a node admin provisions below its node only` | black-box |
| R57 | kn-core DB `authz_it::offboarding_purge::{cancel_against_the_purge_start, never_runs_without_a_confirmed_export}` (a confirm after a cancel is `409`), `org_tree_it::offboarding::{transitions_are_compare_and_set, cancel_waits_for_an_export_page_and_deletes_its_part, exported_over_cancelled_loses}`; `offboarding.spec.ts › a purge needs the fetched manifest's digest` (`CANCELLED → EXPORTING` is `409`) | DB; black-box |
| R58 | kn-core DB `authz_it::offboarding_export::a_pat_cannot_fetch_or_erase`, `authz_it::offboarding_purge::{the_confirm_is_the_requesters_and_blockers_refuse_it, a_block_at_the_start_erases_nothing}` (a PAT cannot confirm or resume), `authz_it::offboarding::a_pat_may_start_and_cancel` | DB |
| C1–C16 | covered by the rules they cite | — |

## 7. Contracts touched

| Kind | File |
|---|---|
| New | `kn-protocol/openapi/core/org-lifecycle.yaml`: `POST /api/org-node-provisions`; `GET`, `POST /api/org-node-offboardings`, `GET`, `PATCH /api/org-node-offboardings/{id}`, `GET …/{id}/export/manifest`, `GET …/{id}/export/parts/{n}`, `DELETE …/{id}/export`; `GET /api/org-node-tombstones[/{id}]`; each with `x-kn-tree` and `x-kn-agent` (R55) |
| New | `schemas/config/types/org-node-templates.v1.schema.json` (generated), `schemas/config/org-node-template-seed.v1.schema.json`; `schemas/org-tree/export-manifest.v1.schema.json` (R32) |
| New | `schemas/events/`: `records-purged.v1`, `records-erased.v1` (subjects `kelta.record.purged.<tenantId>.<collection>`, `kelta.record.erased.<tenantId>.<collection>` on `KELTA_RECORDS`), `org-node-purged.v1` payloads; the audit types of R54 in `event-types.v1.yaml`, with examples; audit target type `org-node-offboarding` |
| Changed | `errors.yaml`: `ORG_NODE_OFFBOARDING` (409), `ORG_NODE_NOT_SUSPENDED` (409, `meta.status`), `ORG_NODE_PURGE_BLOCKED` (409, `meta.blockers`), `EXPORT_INCOMPLETE` (409, `meta.gaps`), `OFFBOARDING_NEEDS_SESSION` (403); kn-db's SQLSTATE `KN409` mapped to `ORG_NODE_OFFBOARDING`; field codes `settingNotNodeScoped`, `seedCollectionNotNodeScoped`, `seedReference`, `seedCycle`, `adminProfileMissing`, `exportNotConfirmed`; export `errorCode`s `EXPORT_BUSY`, `EXPORT_TOO_LARGE`, `ORG_CONTEXT_ENDED`, `UNCONFIRMED`; `meta.template` on a provision's failure |
| Changed | the `org-nodes` read-only relationship `offboarding` (R24); `org-assignments` and `org-nodes` errors (`ORG_NODE_OFFBOARDING`); the flow error catalog (`OrgNode.Forbidden`, `NotFound`, `Conflict`, `Invalid`, `Busy`); `internal/modules.yaml` record-access (R36's ledger answer, described) |
| Changed | settings: `org-tree.offboarding.purge-delay-hours`, `org-tree.offboarding.min-purge-delay-hours`, `org-tree.offboarding.export-retention-days`, `org-tree.offboarding.unconfirmed-days`, `org-tree.offboarding.quiesce-timeout-ms`, `org-tree.exports.max-tenant-bytes`; permission `OFFBOARD_ORG_NODES`; job types `core.org-node.end-work`, `core.org-node.export`, `core.org-node.purge`, `core.org-node.export-expiry`; flow tools `org-node.provision`, `.suspend`, `.resume`, `.offboard` in `kn-core/metadata/system/records/flow-tools.json` |
| Changed | `schemas/tree/tree-state.json` and `generated/tree-operations.json` (regenerated with R55's tags); `generated/agent-surface.json` |

## 8. Docs to update

In the implementation PR:

- This status line; `specs/p9/README.md` row 12.
- `inventory/features.yaml`: `core.tenancy.org-node-lifecycle` turns green with the tests of §6.
- kn-core `CLAUDE.md` (the lifecycle module's row), `docs/config-types.md` (Org node templates),
  `docs/system-collections.md` (generated: `org-node-tombstones`), `docs/schema.md` (the new
  tables `org_node_offboarding`, `org_node_export_part`, `org_node_purged_record`,
  `org_node_tombstone`, `org_node.offboarding_id`, the partial index, the `kn_org_node_frozen` trigger, R27's and R46's lists), `docs/authorization.md`
  (→ Offboarding), `docs/runbooks/` (a new `offboarding.md`: a blocked purge, an export that hits
  the cap, `EXPORT_BUSY` from a long or idle-in-transaction session anywhere in the database and
  how to find it in `pg_stat_activity`), `.claude/docs/settings.md` (R30's, R34's, R37's and
  R39's settings).
- kn-files `CLAUDE.md` (R47: the consumer's new subject); kn-identity `CLAUDE.md` and `revocation.md` (R50's reason
  `user-anonymized`).
- `acceptance/org-tree/README.md` and `.claude/docs/acceptance.md`.
- **New security paths** (`.github/security-paths.yaml`, each with spec p9/12 and its reason, then
  `scripts/codeowners.py`):
  - `kn-core/crates/core-org-tree/` is listed whole already (01): the lifecycle module, the freeze
    check, the purge and the export live there.
  - `kn-core/crates/kn-core/src/internal/record_access.rs` is under `internal/`, listed already:
    R36's ledger answer.
  - `kn-core/metadata/system/collections/org-node-templates.json`,
    `org-node-offboardings.json`, `org-node-tombstones.json`: who may read and write them.
  - `kn-core/crates/kn-core/src/org_lifecycle.rs` (or wherever the routes land): the requester-only
    export files and the confirmation.
  - `kn-core/crates/kn-core/migrations/<n>_org_node_lifecycle.sql`: `offboarding_id`, the tables,
    the partial index and the freeze trigger.
  - `kn-core/metadata/system/records/flow-tools.json` and the flow tools' implementation (if it
    lands outside `core-org-tree`, e.g. `core-flows/src/tools/org_node.rs`): the tools act on the
    tree as the run's identity.
  - `kn-protocol/schemas/events/records-erased.v1.schema.json`: kn-files deletes data on it.
  - `kn-protocol/openapi/core/org-lifecycle.yaml`: the tags and agent tiers of R55.
  - kn-files and kn-identity are security paths whole already (R47, R50).

## 9. Reviewer bot

The reviewer bot reviewed this spec and its cases at `f870be01b` (kelta-io/kn-dev#1049): 2
blockers, 12 major, 14 minor, 8 nits. Every finding was accepted; where each is answered:

| Finding | Disposition |
|---|---|
| 1 (blocker) `OFFBOARDING` as a status reopens the subtree: 01 R14 and the code test `status = 'SUSPENDED'` | Fixed: R24 freezes with a column, `org_node.offboarding_id`, and leaves N `SUSPENDED`, so `effectively_suspended`, 02's checks, the cutoff triggers and 06 R2 hold unchanged for all of S. C6 says why; test `frozen_subtree_stays_effectively_suspended`. |
| 2 (blocker) status transitions race | Fixed: R57 (new) makes every transition a compare-and-set and locks the row in every export and purge transaction; R28 says a cancel waits for an in-flight page; R39 and R40 check the freeze and the manifest. DB tests for each race (§6 R57). |
| 3 export bypasses read rules outside records | Fixed: R31 reads every part through its own read path at the requester's binding; R33 counts `stored`/`rows`/`hiddenFields` for every content and defines hidden (omitted, masked, not decrypted). |
| 4 history of records deleted before the offboarding survives | Fixed: R44 (now phase 4) deletes versions of dead records whose newest snapshot sits in S; a record moved out keeps its history. Black-box: `rGone`. |
| 5 template settings escalate | Fixed: R3 runs the setting write-access check as the template's writer at save, plan, apply and bundle; R10 relies on it. |
| 6 cascades escape the ledger | Fixed: R43 collects the page's `MASTER_DETAIL` descendants and ledgers, de-indexes and de-versions them with the page; R36 says so. |
| 7 search documents can come back | Fixed: R43 deletes `search_document`, `search_retry` and `search_coverage` rows in the page's transaction, with the records. |
| 8 unclassified tables | Fixed: R46 keeps `outbox` (with reason), R41 deletes `job_queue_dead` and `outbox_dead` rows, R42 deletes bulk rows outside S naming S's records, R52 lists free-JSON run state as kept by retention, and R46's test covers typed record-id columns. |
| 9 freeze holes | Fixed: R27 is a `BEFORE` row trigger on every table holding a node's data (deletes pass only under `PURGING`); R25 names cascades and roll-ups; R26 makes record-access `update: false` at a frozen node. Work tables are left unfrozen, with reason, so work can still end. |
| 10 blockers can be missed | Fixed: R39 computes blockers through a root binding (`offboarding-blockers`) and includes polymorphic references; R40 re-runs them before anything is erased; R45 tells a start block from a defect. |
| 11 a PAT is enough to erase | Fixed: R58 (new) needs a signed-in session to fetch, erase, confirm and resume; R39 adds the protected floor `org-tree.offboarding.min-purge-delay-hours` and fixes `notBefore` at confirm. |
| 12 requester-only rules untested | Fixed: `offboarding.spec.ts` signs in a second System Administrator at the root (with `OIDC_*`): `404` on the manifest, a part, the early erase and the held attachment, `403 requester` on confirm. |
| 13 cleanup fails on the anonymized user | Fixed: `afterAll` skips an `ANONYMIZED` user. |
| 14 attachment check passes wrongly | Fixed: the case fetches the stored object through a presigned link issued before the erase and waits for `404` from the store. |
| 15 quiesce horizon | Fixed: R30 polls in fresh read-only transactions with no id, states the horizon is database-wide, and §8 adds the runbook entry. |
| 16 which cutoff | Fixed: R17 and R19 use the effective cutoff at the work's own node, as 06 R3 (b). |
| 17 dry-run and unconfirmed exports | Fixed: R37's expiry job has no dry-run, and an export unconfirmed for `org-tree.offboarding.unconfirmed-days` is cancelled (`UNCONFIRMED`). |
| 18 who resumes and erases | Fixed: R45 (requester, session) and R37 (requester, session; others `404`). |
| 19 no transition table | Fixed: R57 lists every transition. |
| 20 cancel re-stamps the cutoff | Fixed by finding 1's answer: a cancel clears a column and changes no status (R24, R28). |
| 21 tombstone `nodeType` reference | Fixed: R53 copies the type's name with no foreign key. |
| 22 usage counters | Fixed: R42 lowers `document_usage`; R47 says kn-files' byte usage drops as for any delete. |
| 23 `records.erased` plumbing | Fixed: R54 names both subjects on `KELTA_RECORDS` and one payload; R47 names the consumer's subject. |
| 24 §8 entries | Fixed: §8 adds `flow-tools.json`, the tools' implementation and `records-erased.v1`. |
| 25 freeze move is a no-op | Fixed: the case moves A2 under B. |
| 26 missing cases | Fixed: an ancestor of a frozen node (`409`), template reads without permission (member). The node admin's non-editable value and `MANAGE_ORG_TREE` without `OFFBOARD_ORG_NODES` are DB tests (§6 R7, R22): the suite has no root caller without the permission. |
| 27 `org-node.offboard` under `runAs` | Fixed: R20 refuses it under `runAs`, and the tool only starts an offboarding (R58). |
| 28 ancestor-read audit | Fixed: R30 says 06 R57 applies to the export's reads. |
| 29 citations | Fixed: R7 cites rule 1 and README row 12; R53 cites 01 C12; R43 cites p1/07's foreign keys. |
| 30 "P T t" | Fixed: every setting names its scopes in words. |
| 31 R22 vs R29 | Fixed: R22 covers writes and fetches; reads are R29's. |
| 32 audits not stated | Fixed: R23, R28 and R34 name their audit events. |
| 33 test-map rows | Fixed: R12's row is "black-box; DB"; R36's row no longer claims the purge case's check. |
| 34 `body.links` is not `Location` | Fixed: the assertion is removed; `no_location_header` is a DB test. |
| 35 phase order | Fixed: the phases follow the rule order (R41 work, R42 other rows, R43 records, R44 deleted records' history). |
| 36 fixed constants | Answered: R32 states why the part size and poll interval are fixed (they shape a file and a wait, not a policy). |

## 10. Implementation notes (decided gaps)

The implementer decided these where the spec was silent or did not match the code. Each is the
simplest sound reading, recorded here as the operating procedure asks. Items marked **for Craig**
change a security behavior the spec did not foresee.

- **D1. Record subjects carry the tenant** (R54). `KELTA_RECORDS` subjects are
  `kelta.record.<kind>.<tenantId>.<collection>` (spec p1/05's `changed` shape), so the new ones are
  `kelta.record.purged.<tenantId>.<collection>` and `kelta.record.erased.<tenantId>.<collection>`.
  The tenant is in the subject, the envelope and the relay's `X-Tenant-Id` header (kn-nats
  `headers`), not a `Kn-Tenant-Id` header. kn-files' consumer reads it there (R47).
- **D2. `org-node.purged` is a triggerable audit event** whose outbox copy is the `KELTA_EVENTS`
  event (p3/09's audit writer), not a second, separate event: one catalog row, one payload
  `{offboarding, nodes}`.
- **D3. Offboardings and tombstones are `kind: log`** (R29, R53): a `data` collection needs a
  natural key, and neither has a name. They are read-only and never deleted, as the rules say.
- **D4. The manifest's parts** (R32): `parts[].kind` is `ndjson` or `file` (a document's PDF,
  `application/pdf`); names are `nodes.ndjson.gz`, `records/<collection>/<k>.ndjson.gz`,
  `documents/<id>.pdf`; `contents[].part` is `nodes`, `assignments`, `users`, `settings`,
  `documents` or `records/<collection>`. A domain blocker carries its `id`.
- **D5. Two new platform writers.** `PlatformWriter::ORG_NODE_PROVISION` may only create
  `setting-values` (R10: the template, checked against its author at save by R3, is the
  authority). `PlatformWriter::ORG_NODE_PURGE` may only update `users` (R49); core-authz
  `users::GrantHolders` lets it through as it does `FEDERATION` and `PORTAL_SIGNUP`, and the purge
  itself refuses to anonymize a grant holder under the user's row lock. **For Craig.**
- **D6. The freeze lets the purge's own reference clears through** (R27, R43; migration 0162).
  Deleting a record that another record of S references with `ON DELETE SET NULL` is an `UPDATE`
  of the referencing row, which the freeze trigger refused. `org_node_offboarding.purge_xid`
  (`xid8`) is stamped by each purge page before its delete; the trigger lets an `UPDATE` pass only
  while that offboarding is `PURGING` and `purge_xid = pg_current_xact_id()`. No setting or GUC
  opens it. **For Craig.**
- **D7. The node-admin exception for composed calls.** A provision's node and seeds go through
  core-api's record entry as the caller (`Origin::Composed`); the entry gives a composed call the
  same node-admin exemption the HTTP route has, so a node admin's provision is not
  `ORG_NODE_NOT_ENFORCED` inside its own handler. **For Craig** (security path).
- **D8. `admin` in the `org-node.provision` tool** (R20): 07 R20's invitation needs a signed-in
  inviter, which a run never is, so a step that names `admin` fails `OrgNode.Forbidden` at
  `/data/attributes/admin`.
- **D9. `OrgNode.Busy` is a job retry** (R21). A tree-lock timeout leaves the step's transaction
  unusable, so the engine cannot roll back to the step's savepoint: the queue retries the step's
  job, and a flow-level `Retry` never sees the error. The run succeeds once the lock frees. A
  clean fix needs kn-db to keep the transaction usable after a savepoint rollback; not done.
- **D10. What the purge keeps beyond R52.** `search_coverage` (one row per collection, not per
  record); `member_quota_usage` (keyed by user, tenant-wide, p9/11 R34) and `node_quota`
  (configuration); `record_version` (configuration history: no config record is at a node).
  `custom_host` blocks the purge like `org_node_domain` (it lives only while its domain does).
  p9/11's `org_node_usage`, `org_node_period_usage` and `node_entitlement` rows at S are deleted
  with the nodes.
- **D11. Counts are flat keys** (R51): `purgedNodes`, `purgedRecords`, `purgedAssignments`,
  `purgedDocuments`, `anonymizedUsers`.
- **D12. Anonymized fields** (R49): tenants cannot add fields to `users` (a system collection), so
  the kernel personal fields are the whole list; `locale`, `timezone` and `managerId` are kept.
- **D13. The quiesce horizon is cluster-wide** (R30). `pg_snapshot_xmin` sees every transaction of
  the Postgres cluster, so a long or idle-in-transaction session in any database makes an export
  wait, then fail `EXPORT_BUSY` past `org-tree.offboarding.quiesce-timeout-ms`. The runbook says
  how to find it. **For Craig.**
- **D14. The purge job's policy.** One job runs steps for at most 120 s, then enqueues a fresh job
  in the same transaction; 10 attempts from 15 s, doubling. The hourly
  `core.org-node.export-expiry` re-enqueues a `PURGE_SCHEDULED` or `PURGING` row whose job is gone
  (output `resumed`).
- **D15. A polymorphic reference has no row to block** (R39): see R39's test-map row. Open risk:
  a pending approval request bound outside S on a record of S survives the purge naming a missing
  record, until approval retention removes it.

- **D16. A seed's reference member is `references`, not `relationships`** (R4). JSON:API 1.1
  reserves `relationships` and `links` inside an attribute value, and kn-jsonapi refuses to build
  such a resource, so a template whose seed used `relationships` was stored but answered `500`.
  Found by the acceptance run (`provisioning.spec.ts`); the record tools use `references` the same
  way (p3/06).
- **D17. A repeated `externalKey` is 01's `400 unique`** (R9, R13). The spec said `409
  UNIQUE_VIOLATION`, but R8 keeps every error of the node create, and 01's create answers a
  repeated `externalKey` `400 unique` at `/data/attributes/externalKey` (`nodes.spec.ts`). The
  acceptance case expects that; the client still finds the node by `filter[externalKey][eq]`.
- **D18. A lifecycle tool writes inside the tree gate's admission of the run's binding** (R20,
  R21; **for Craig**, security path `core_authz::tree_gate::within_core_request`). A step runs in a
  worker, outside the gate, so a run bound below the root was refused `ORG_NODE_NOT_ENFORCED` on
  the node write its own HTTP request is admitted (07's node admin). The tool now runs its write
  inside the admission the gate gives that binding on the same core request (`PATCH
  /{slug}/api/org-nodes/{id}`, `POST …/org-node-provisions`, `POST …/org-node-offboardings`), read
  from the same tree table: no wider, and a delegated run keeps 07 R31's refusal. Found by the
  acceptance run (`provisioning.spec.ts › the status tools act within reach`).
- **D19. A version's snapshot names its record's node** (R44). `orgNode` has no field row, so
  p2/30's field-UUID keys left it out of every snapshot and R44's purge found no deleted record's
  node. The snapshot keys it by its own name, `orgNode` (core-metadata
  `history::data::ORG_NODE_KEY`), which no field UUID equals. The key is stored only: it is never a
  `changedFields` entry, never served in a version's `snapshot`, never compared by `_diff` and never
  reverted, so p2/30's history answers are unchanged (DB tests `records_it::history_it::*`). Found
  by the acceptance run (`offboarding.spec.ts › a purge erases
  the subtree and leaves tombstones`).