# P9.11 — Node quotas, rate shares and metering

> **Status:** 🔵 kn-dev side implemented (2026-12-13, PR `feat(p9): p9/11 node quotas, rate shares
> and metering`), in review. §5 Q1–Q5 are decided as recommended under Craig's standing approval
> of 2026-12-13; R34 is Craig's decision of 2026-12-13. The gaps the implementer decided are in
> §10. kn-billing's part (R40–R48) is its own PR, after this one, on kn-sdk-rust `v0.47.0`.
> **Amended 2026-12-14 (kn-billing v0.5.0 as built, kelta-io/kn-billing#16):** R40's and R41's
> refusals are core's `422 VALIDATION_RULE_FAILED` from packaged validation rules and `audience`'s
> `immutable` flag; R46 also grants `read` on `node-entitlements`.
> **Amended 2026-12-13:** R42, R43, R46 and R48 name the mechanism Craig decided (spec
> [p5/01](../p5/01-delegated-tokens.md) C22–C28, §5 Q4): the two node routes declare
> `principal: true` and read kn-billing's own rows through `RouteCall::principal()`, which
> kn-sdk-rust `v0.47.0` adds. kn-billing's PR waits for that release and for the kn-dev PR that
> builds p5/01 C22–C28.
> **Security paths:** the slice changes kn-edge (a security path in full), core's write pipeline,
> the one-writer rule in `core-modules`, `core-org-tree` and kn-billing's routes and webhook (§8).
> Craig reviews the implementation PRs (CLAUDE.md rule 10). The reviewer bot reviews this spec.
> **Repos:** kn-dev: kn-core, kn-edge, kn-sdk-rust (`kn-db`, `kn-rate`), kn-protocol, `acceptance/org-tree/`.
> kn-billing: its own PR in `kelta-io/kn-billing` (R40–R48). · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> It starts once slices 05, 06 and 07 are built (README → Order and waves, wave 5) and needs 08's
> `org-node` settings scope.
> **Reference:** none for the tree ([`README.md`](README.md)). Today's Kelta was read only for the
> jobs this slice extends: the tenant's limits and usage (spec p2/06), the member share of the rate
> budget (spec p2/18) and the billing module's per-member caps (specs p4/12, p4/13). Every claim
> about kn-dev was checked at `264bcfd09`. kn-billing was read at tag `v0.4.1`.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "01
R<n>" … "08 R<n>" are those slices' rules. A **binding** is the `(node, assignment)` a credential
carries (02 R25); the **bound node** is the node of the caller's binding. This slice adds:

| Term | Meaning |
|---|---|
| **node quota** | A `node-quotas` row: what a node may use of one meter, and where its limit comes from (R1). |
| **meter** | What a node quota counts: `records`, `seats`, `portal-seats` or `nodes` (R2). |
| **capped node** | A node whose type a node quota lists. Only capped nodes have a limit from that quota. |
| **cap** | A capped node's limit for one node quota (R3). It bounds the node's whole subtree. |
| **direct usage** | What a meter counts at the node itself. |
| **subtree usage** | The sum of the direct usage of the node and every node below it. |
| **share node** | The node whose rate share applies to a request (R20). |

## 1. Scope

Inventory rows: `core.tenancy.org-node-quotas` (kn-core, kn-edge), `billing.org-node-plans`
(kn-billing). Both stay `planned` until the implementation PRs merge (§8).

A provider sells to its own customers inside one tenant. Today its limits, its rate budget and its
billing all stop at the tenant (specs p2/06, p2/18, p4/12, p4/13), so one customer can use the
whole tenant's capacity and the provider cannot charge per customer. This slice does four jobs:

- **Caps that roll up the tree.** The provider defines node quotas as data: records of a
  collection, seats, or child nodes, for nodes of chosen types. Each capped node's cap bounds its
  whole subtree, so a reseller's cap covers all its customers and each customer's own cap covers
  that customer (R1–R12, R32, R33).
- **A node's limits come from data.** A cap is the node's override, else what the node bought
  through kn-billing (`node-entitlements`), else the quota's default (R3, R13–R16).
- **A node's share of the tenant's rate budget.** A rate share per node keeps one customer from
  using all of the tenant's request rate (R17–R22).
- **Usage per node.** One read gives a node's seats, nodes, records, API calls and flow runs,
  rolled up, with its caps (R23–R28). Slice 13's console reads it.
- **kn-billing sells plans to nodes.** A customer's admin buys a plan for their own node. kn-billing
  writes the node's entitlements, which feed the caps (R40–R48, in kn-billing's repo).

The tenant's own quotas (spec p2/06) and budgets (spec p2/18) stay as they are, and stay the
platform operator's. A node quota only divides what the tenant already has.

### Where this slice meets the others

- **A1 (03).** A transaction bound at node N reads tree-scoped rows only in N's reach. A cap at an
  ancestor above N covers rows N cannot read. This is why usage is a counter kept by triggers in a
  table the reach policy does not cover (C1), not a live count as in spec p2/06.
- **A2 (01, 07).** `org-nodes`, `org_node_closure` and `users` are root tables with no reach policy
  (07 C3), so a write at any binding can count nodes and read the closure. `org-assignments` has
  the reach policy (07 R14), so seats need the counter (R9).
- **A3 (07).** A node admin creates assignments and nodes and edits nodes below their binding (07
  R11, R14). Those writes pass this slice's checks like any other (R4). The override field (R13)
  rides 07 R11's node update rule.
- **A4 (06).** Flow runs carry their node (06 R1, R9), and the call claims carry `nid` (06 R43),
  which kn-billing reads through `Caller::node()` (06 R47). 06 §4 left per-node metering of runs
  to this slice: R27 meters them; a cap on runs is not in this slice (§4).
- **A5 (08).** Settings have an `org-node` scope with nearest-wins inheritance (08 R1–R9). The
  rate share is a setting with that scope (R17). Quota caps are not settings (C2).
- **A6 (04).** Telemetry stays `root-only` (04 Q3). The node-tagged usage that 04 waited for is
  R23's read, not telemetry (R28).

## 2. Behavior

The reference has no node, so the Reference column names where each rule comes from: the
README's design calls (DC n), earlier slices' rules and the specs this slice extends.

### Node quotas

| # | Rule | Reference |
|---|---|---|
| R1 | **`node-quotas`, a core config collection** (`kind: config`, tenancy `tenant`, route `/api/node-quotas`). Reads need `VIEW_SETUP`; writes need `CUSTOMIZE_APPLICATION`. Like every config collection it is `root-only` (04). <br>**Fields:** `name` (required, unique, `^[a-z][a-z0-9-]{0,62}$`); `label` (required, ≤ 200); `meter` (required, picklist `records` \| `seats` \| `portal-seats` \| `nodes`, immutable after create: `400 immutable`); `collection` (a collection name; required for `records`, refused for the others: `400 notApplicable` at `/data/attributes/collection`); `where` (optional, `records` only, else `400 notApplicable` at `/data/attributes/where`; spec p2/06's `where` object, its field names mapped to column names once at save through core-storage's naming and stored beside it for R9's trigger); `nodeTypes` (required, a non-empty array of at most 20 `org-node-types` names, each an `x-kn-ref` with restrict delete, so deleting a listed type is `409 IN_USE`); `entitlement` (required, an entitlement key, p4/13 C4's pattern, else `400 pattern`); `default` (required, an integer 0–1000000000 or `null`); `message` (optional, ≤ 500); `active` (default `true`). <br>**Write checks**, each `422` at its pointer: `collection` names a tenant data collection with `treeScope: node`, not a system collection and not `writableBy`, else `NODE_QUOTA_COLLECTION_INVALID`; `where` passes spec p2/06's check 7, else `NODE_QUOTA_WHERE_INVALID`; `nodeTypes` holds no `root` type, else `400 rootTypeNotAllowed` at `/data/attributes/nodeTypes/<i>`; at most `quotas.node.max-active` (platform setting, integer 1–200, default 50) active node quotas per tenant, else `NODE_QUOTA_LIMIT`. Deleting or deactivating a collection a node quota names is `409 IN_USE` (dependants `node-quotas`). | p4/13 C5; DC 10 |
| R2 | **What each meter counts at node N (direct usage).** <br>• `records`: rows of `collection` whose `orgNode` is N and that match `where`; <br>• `seats`: `org-assignments` rows at N with `status` `ACTIVE` whose user is `INTERNAL` with `status` `ACTIVE`, `LOCKED` or `PENDING_ACTIVATION` (spec p2/06 C3's seat); <br>• `portal-seats`: the same for `PORTAL` users; <br>• `nodes`: the nodes whose parent is N. <br>A node's subtree usage is its direct usage plus the direct usage of every node below it. A **seat is an assignment**: a person with assignments at two nodes of one subtree takes two of its seats (§5 Q1). | spec p2/06 C3; §5 Q1, decided |
| R3 | **A cap comes from data, in a fixed order.** For an active node quota Q and a node X whose type is in `Q.nodeTypes`, the cap is the first cap value found in: <br>1. X's `entitlementOverrides[Q.entitlement]` (R13); <br>2. X's `node-entitlements` row's `values[Q.entitlement]` (R14); <br>3. `Q.default`. <br>Each step reads p4/13 C4's meaning: `false` is 0, `true` and `null` are no limit, an integer is that limit; an absent key or an array is no value, and the next step is read. So an override of `null` lifts the cap whatever was bought. A node whose type `Q` does not list has no cap from `Q`. The root's type is never listed (R1), so the tenant's own limits stay spec p2/06's. (§5 Q5: an override wins over what was bought.) | p4/13 C4; §5 Q5, decided |
| R4 | **Where caps are checked.** A new write stage, **8c. Node quotas**, runs right after spec p2/06's 8b (which keeps its tenant and member quotas) and before the stamp, for exactly the writers 8b runs for: every actor but `Actor::Platform`, and the platform writers whose `runs_quota` is true (`PORTAL_SIGNUP`). It runs on a create, an update or a restore of: <br>• a row of a collection an active `records` quota names; <br>• an `org-assignments` row (`seats`, `portal-seats`), whether written through `/api/org-assignments` or by 07 R20's invitation, which then rolls back the user it created in the same transaction; <br>• a `users` row whose `status` or `userType` changes; <br>• an `org-nodes` row on create (`nodes`) and on a retype (R32). A node move is R6's. <br>A node admin's writes (07) and a module's writes pass it like any other. | spec p2/06 → Enforcement; 07 R11, R14, R20 |
| R5 | **The check.** The stage finds each pair (quota Q, capped node X) the write adds to. X is a capped ancestor-or-self of a node N where the write makes something count under X that did not count under X before: a new row that matches; an updated row that starts matching `where`, or moves to N from a node not under X; a user whose seats start counting, at each of their `ACTIVE` assignments; a new child node. `k` is what the write adds under X: 1 for a row, an assignment or a node; for a user, the number of their assignments under X that start counting. As spec p2/06 C4 says, a write that adds nothing under a capped node is not checked. Then: <br>1. **Lock** every such pair with a finite cap, with spec p2/06's transaction-scoped advisory lock on (tenant, Q `name`, X). The order is X's depth (root first), then Q `name`, then X's id, across all of the write's nodes. These locks come after 8b's, which come after every row lock the write takes (03 R25's node lock included): p2/06's keys, then member quotas (p4/13 C6), then node quotas. <br>2. **Read** X's subtree usage (R11). It does not yet include this write, whose trigger runs at the store (R9). Refuse (R7) when `used + k > cap`. | spec p2/06 C4, C5; p4/13 C6 |
| R6 | **A node move is checked under the tree lock.** 01 R17's lock is held. Before its quota locks, the move locks every node of the moved subtree `FOR UPDATE`. That waits for every writer that holds 03 R25's `FOR KEY SHARE` on one of them: a record write and, by this slice, an assignment create or move, which takes the same lock on the assignment's node. Later writers then read the new closure. For each active quota and each capped node X that is an ancestor of the new position and not of the old one (in R5's order), the move is refused when X's subtree usage plus the moved subtree's usage (for `nodes`: the moved node and its descendants) is over X's cap. The check runs before the closure is rewritten. A move that adds nothing under a capped node passes unchecked. | 01 R11, R17; 03 R25 |
| R7 | **The refusal is `409 QUOTA_EXCEEDED`**, title `Quota exceeded`, with `meta.kind` `node` (p4/13 C6 gains the third value), `meta.quota` (the quota's `name`) and `meta.entitlement`. <br>• When X is in the caller's reach (X is the bound node or below it): also `meta.orgNode` (X's id), `meta.limit` and `meta.used`; the `detail` is the quota's `message`, else `Quota '<label>' allows <limit>; <used> in use`. <br>• When X is above the bound node: `meta.scope` `ancestor`, and no node, limit or used: the caller's ancestor's usage counts other customers' rows. The `detail` is the quota's `message`, else `Quota '<label>' is used up above your node`. <br>A system writer (no binding, 03 R38) gets the first form. | spec p2/06 C6; p4/13 C6 |
| R8 | **Lowering a cap removes nothing.** Rows already counted stay; only the next write that adds is refused. A quota created over usage that already exceeds a cap refuses only later writes. | spec p2/06 R15 |

### Usage counters

| # | Rule | Reference |
|---|---|---|
| R9 | **Direct usage is kept by triggers.** A new tenant table `org_node_usage (tenant_id, org_node_id, meter text, used bigint NOT NULL CHECK (used >= 0), PRIMARY KEY (tenant_id, org_node_id, meter), FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node ON DELETE CASCADE)` holds each node's direct usage per meter, for every node but the root (R11 reads the root live). `meter` is `seats`, `portal-seats`, or `quota:<node-quotas id>` for a `records` quota. Its rows change only through triggers, in the transaction of the write that changes a counted row, whatever wrote it (the pipeline, a cascade, a purge, a bulk batch): <br>• kn-db's function `kn_node_meter()`, installed as a **statement-level** `AFTER INSERT OR UPDATE OR DELETE … REFERENCING OLD TABLE … NEW TABLE` trigger on a user collection's table by the new DDL operations `DdlOp::AddNodeMeter { table }` and `DdlOp::DropNodeMeter { table }`. It is `SECURITY INVOKER` with `SET search_path = pg_catalog, pg_temp`, names every table schema-qualified (`public.node_quota`, `public.org_node_usage`) and holds no dynamic SQL (no `EXECUTE`, no `format()`). It reads the tenant's active `records` quotas on the table from `node_quota` and evaluates each one's column-mapped `where` (R1) on `to_jsonb` of the transition rows, so no value is rendered into DDL. It sums the deltas per (node, meter), drops zero deltas and the root's, and applies them in node-id order; <br>• core migration triggers, statement-level too, on `org_assignment` and `platform_user` for `seats` and `portal-seats`. The `org_assignment` trigger reads each user's type and status `FOR SHARE` before it counts; the `platform_user` trigger reads the user's assignments `FOR SHARE`. So a status change and a concurrent assignment write serialize instead of each counting the other's old row. <br>No kn-core Rust writes `org_node_usage`: `core_org_tree::usage` reads it, the recount is kn-db's (R10), and a scan test holds both. A bulk batch that deadlocks on counter rows (`40P01`) is retried as p6/09's busy row is. | 07 C3 (`assignment_count`); p2/27 (rollups); p6/09 |
| R10 | **A quota's counter is built in the write that defines it.** A `records` quota's create, its activation, and a change of its `collection` or `where` run in a DDL session (`TenantTx::ddl`, the closed elevation of CLAUDE.md rule 4) on the root binding (config writes are `root-only`). The session runs `DdlOp::LockTableShare` on the table, then `DdlOp::RebuildNodeMeter { table, meter }` (delete the meter's rows, insert one row per non-root node from a grouped count), then `AddNodeMeter` if the table has no trigger yet. A deactivation or a delete runs `RebuildNodeMeter` to empty the meter, and `DropNodeMeter` once no active quota names the table. The seat counters are built once, by the migration that installs their triggers, in its own transaction. `kn-core org-tree recount-usage <tenant-slug>` (operator command, `DATABASE_*` only; `kn org-tree recount-usage`) rebuilds a tenant's counters under `LockTableShare` on each metered table, for a counter that drifted. `reconcile-collection-tables` and `check_catalog` both report a table whose trigger and active `records` quotas disagree: a trigger with no quota, or a quota with no trigger. | p2/27 (backfill under `LockTableShare`); 03 R38 |
| R11 | **Subtree usage is one read any binding may make.** `core_org_tree::usage::subtree(tx, X, meter)` sums `org_node_usage` over `org_node_closure` rows with `ancestor_id = X`. Both are root tables, so the read is the same from every binding, and stage 8c sees the whole subtree of an ancestor the caller cannot read (A1). For `nodes` it counts closure rows with `ancestor_id = X` and `depth > 0`. The root has no counter rows: its subtree usage is the tenant's live count (spec p2/06's seat count; a grouped count for a `records` quota), read only from a root binding (only a root caller reaches the root, R24), and its direct usage is that total minus its children's subtree usage. The root is never capped (R1), so stage 8c never reads it. | 03 R12; A1, A2 |
| R12 | **`org_node_usage` is a reach-policy exception.** It holds counts and node ids, no row data. It is listed in 03 R12's allow-list with that reason, and `catalog_follows_conventions` checks the exception. A deleted node's rows of `org_node_usage` and `org_node_period_usage` go by their foreign key's `ON DELETE CASCADE` (R9, R26). Its counters are zero by then: a node that still holds records or assignments cannot be deleted (03 R30, 02's guard). | 03 R12, R30 |

### Overrides and entitlements

| # | Rule | Reference |
|---|---|---|
| R13 | **`org-nodes.entitlementOverrides`**: a new optional field of type `ENTITLEMENTS` (p4/13 C4's schema), default `null`. A root caller with `MANAGE_ORG_TREE` may set any value. A node admin writes it under 07 R11's node update rule: only on a node strictly below their bound node, never their own node or one above it (`403 ORG_NODE_NOT_BELOW`). They may set a key only to an integer or `false`, no higher than the cap R3's steps 2–3 give the node (its bought value, else the quota's default; a key no quota names, or with no limit there, takes any integer). They may not remove a key whose value is below that cap. Anything else is `403 ORG_NODE_OVERRIDE_EXCEEDS` at `/data/attributes/entitlementOverrides/<key>`. So a reseller can divide or lower its customers' caps, never raise them; its own cap still bounds their sum (R5). A change is audited by 01's `org-node.updated` with `meta.fields`. The value is served to whoever may read the node. (§5 Q2.) | 07 R11; §5 Q2, decided |
| R14 | **`node-entitlements`, a core collection** (`kind: data`, tenancy `tenant`, `systemCollection: true`, `treeScope: root`, route `/api/node-entitlements`). Fields: `node` (lookup to `org-nodes`, required, unique, **cascade on delete**); `values` (`ENTITLEMENTS`, required); `planCode` (text ≤ 64); `source` (picklist `subscription` \| `pass`); `subscriptionStatus` (text ≤ 32); `validUntil` (datetime); `provider` (text, the writer's module id, set by core, read-only); `computedAt` (datetime, required). `writableBy: modules` (p4/13 C2): every other caller's write is `403 FORBIDDEN`. It is a `root` collection, so a non-root binding is refused (03 R36); a customer sees its own caps through R23's usage read. | p4/13 C1, C2; 03 R36 |
| R15 | **One entitlements writer per tenant, for members and nodes together.** p4/13 C3's rule counts a write grant on `user-entitlements` or on `node-entitlements`: an install whose consent holds one may be installed only when no other install holds either, else the plan blocker `ENTITLEMENTS_WRITER_CONFLICT`. The `provider` stamp, own-rows-only edits, deleting the module's rows when it loses the grant, and keeping them on disable apply to `node-entitlements` as p4/13 C3 says. | p4/13 C3 |
| R16 | **Stage 8c reads limits as core.** The overrides, the `node-entitlements` rows and `node_quota` are root tables, read in the write's transaction with no caller grants applied. Nothing remote and no cache is on the write path: a change to a quota, an override or an entitlement row holds for the next write on every replica. | p4/13 C7 |

### Rate shares

| # | Rule | Reference |
|---|---|---|
| R17 | **`rate.node-share`**, a setting owned by kn-core (core reads it in the admission transaction, R21): category `rate`, exposure `admin`, **not protected**, scope `org-node` only (08 R9), schema `{"type": ["number", "null"], "minimum": 0.001, "exclusiveMaximum": 1}`, default `null`. `nodeAdminEditable` is false. A tenant admin at the root sets it per node through `setting-values` (08 R4). (§5 Q4; §10 D1.) | spec p2/18 → Settings; 08 R9; §5 Q4, decided |
| R18 | **A platform value is refused.** The definition's only scope is `org-node`, so a platform or tenant `setting-values` write of this key is `400 scopeNotAllowed`; the default is the definition's. A share is the provider's split of its own budget, never one the operator imposes on every node. | spec p2/06 C14 |
| R19 | **A share is inert without a tenant budget.** With `quota.api-calls-per-day` `null` (spec p2/18's unlimited) there is no postauth bundle, and a node share adds nothing, as `edge.rate-limit.user-share` does today. | spec p2/18 → What applies only once a limit is set |
| R20 | **The share node is the nearest node with a value.** For a request bound at node N, the share node is the nearest ancestor-or-self of N with an `org-node` value of `rate.node-share`. A value of `null` there means the subtree has no share. No value on the path means no node key. Shares do not nest: a request takes only its nearest share, and a reseller's share does not also cap its customers that have their own (§5 Q3). | 08 R2; §5 Q3, decided |
| R21 | **The node key joins the postauth bundle.** The edge's postauth admission body gains `orgNodeId`, the verified `nid` of the request (02 R25). Core, in the admission transaction, reads the closure and the share values and adds the key `node:<share node>` with rate `r × share` and burst `max(1, round(B × share))` capped at B, half rounded up, as spec p2/18 does for the user key. The tenant, user and node keys debit atomically: all allow or none spends. A postauth bundle holds at most three keys, and a request still makes at most two admission calls (spec p2/18 Admission item 3, amended). The node share is not in the edge's policy revision: core reads it in the admission transaction, so a share change holds for the next admission on every replica. | spec p2/18 Admission items 2, 3 |
| R22 | **What the node key does not touch.** Exempt CIDRs drop the node key with the tenant and user keys (spec p2/18 Admission item 5). A guest request and an anonymous request on an `optional` route form no node key. A `429` from the node key reports that key as Admission item 8 says: its `X-RateLimit-Limit` is the node key's burst. | spec p2/18 Admission items 5, 8 |

### Usage per node

| # | Rule | Reference |
|---|---|---|
| R23 | **`GET /api/org-node-usage`** answers resources of type `org-node-usage`, one per node, id the node's id, with the relationship `orgNode` and the attribute `meters`: an array, one entry per meter, each `{meter, label, used, direct, limit, limitSource, periodStart, periodEnd}`. <br>• `meter`: `seats`, `portal-seats`, `nodes`, `api-calls`, `flow-runs`, or `quota:<name>` for each active node quota, except a `records` quota on a collection the caller may not read, which is left out; <br>• `used` is the subtree usage, `direct` the node's own; <br>• `limit` and `limitSource` (`override`, `entitlement`, `default`) only on a `quota:<name>` entry of a capped node; `null` and absent otherwise; <br>• `periodStart` and `periodEnd` (RFC 3339, UTC day) only on `api-calls` and `flow-runs`. <br>The meters appear in that order, quotas by `name`. | slice 13; spec p2/06 → Reads with usage |
| R24 | **It needs a filter, and reads only in reach.** Exactly one of `filter[orgNode][eq]=<id>` (one node) or `filter[parent][eq]=<id>` (that node's children, paged: `page[size]` 1–100, default 50, `page[number]`, sorted by node `name` then `id`) is required, else `400 INVALID_QUERY` at `source.parameter` `filter`. The operation is tagged `reach`: a node outside the caller's reach, or an unknown id, answers `404 NOT_FOUND` for one node and an empty page for children. A caller at the root reads every node. | 04 R3; 03 R36 |
| R25 | **It needs `VIEW_NODE_USAGE`**, a new system permission of core's `permissions` catalog (grantable, `delegationGrantable: true`, `delegationReadable: true`), else `403 FORBIDDEN`. System Administrator holds it, as it holds every core permission. | p2/04; p8/06 R3 |
| R26 | **API calls are counted at the caller's node.** kn-edge's `ApiCalls` counts forwarded API calls per (tenant, node, UTC day), the node being the request's verified `nid`, or the root for a request with no binding. `POST /internal/quota-usage` entries gain an optional `orgNodeId`. Core records the tenant total in `quota_usage` as today, and the node's direct count in a new tenant table `org_node_period_usage (tenant_id, org_node_id, key, period_start, used, …, UNIQUE (tenant_id, org_node_id, key, period_start))`, with R9's foreign key to `org_node`,, root-readable for R12's reason. An entry naming a node that no longer exists records the tenant total and skips the node's row. Like spec p2/06's, the count is advisory: a lost or doubled batch moves the number shown, and nothing is refused from it. `core.quota-usage.retention` sweeps both tables. | spec p2/06 → Usage; spec p2/18 Admission item 4 |
| R27 | **Flow runs are counted live.** The `flow-runs` meter is the number of `flow_run` rows created in the current UTC day at nodes of the subtree, read in the caller's transaction (the subtree is in the caller's reach, R24). A migration adds the index `(tenant_id, org_node_id, created_at)` on `flow_run`. | 06 R1, R9; 06 §4 |
| R28 | **Telemetry stays `root-only`.** This slice does not retag kn-observability's operations (04 Q3). Spans already carry `kn.org_node.id` (06 R62), so a provider queries them by node at the root. | 04 Q3; 06 R62 |

### Boundaries

| # | Rule | Reference |
|---|---|---|
| R29 | **Surface tags.** `node-quotas` and `node-entitlements` are `root-only` (config and a `root` collection). `org-node-usage` is `reach`. kn-protocol's lint holds every new operation tagged. | 04 R3, R4 |
| R30 | **Catalog.** `node_quota` (config, a root table: no node), `org_node_usage` and `org_node_period_usage` (R12) are listed in `kn_db::testing::check_catalog`'s allow-list with their reasons. `node_entitlement` is a `root` collection table. | README → Definition of done |
| R31 | **The tenant's own limits are unchanged.** Spec p2/06's quotas and spec p2/18's tenant and user keys keep their meaning, owners and protection. A node quota never raises what the tenant may use: every write still passes stage 8b, and a request still passes the tenant key. | spec p2/06 C14; spec p2/18 |
| R32 | **A retype keeps the caps.** An `org-nodes` update that changes `nodeType` by a non-root writer is `403 NODE_QUOTA_RETYPE` when the old type is in an active node quota's `nodeTypes` and the new type is not, since it would leave the cap. Any writer's retype into a capped type is checked as R6 checks a move: refused when the node's subtree usage is over its new cap. A root writer may retype out of a cap. | 01 R12; 07 R11 |
| R33 | **A capped collection stays node-scoped.** A change of `treeScope` away from `node` (03 R13) on a collection an active `records` quota names is `409 IN_USE`, dependants `node-quotas`. | 03 R13; p2/08 G2 |
| R34 | **Member quotas count tenant-wide.** p4/13 C6's count of an owner's rows is read whatever the caller's node: a member quota counts each owner once, tenant-wide, over every node its rows sit at, as a root read would. The count is the trigger-kept counter `member_quota_usage (tenant_id, member_quota_id, owner_id, used)`, kept by R9's `kn_node_meter()` on the quota's table and rebuilt by R10's `RebuildNodeMeter` (`Meter::MemberQuota`), read in the write's transaction under p4/13 C6's advisory lock, so it includes the write's own rows and a caller below the root neither sees nor changes another node's part. A member quota's save builds its counter as R10 builds a node quota's; the migrate step `build-quota-meters` builds the counters of quotas saved before this slice. Each node's own seat count stays R2's (one per assignment). **Decided (Craig, 2026-12-13).** | p4/13 C6; 03 R12 |

### kn-billing (its own PR in `kelta-io/kn-billing`)

| # | Rule | Reference |
|---|---|---|
| R40 | **Plans gain an audience.** `kn_billing_plans` gains `audience` (picklist `member` \| `node`, default `member`, immutable after create) and `nodeTypes` (an array of `org-node-types` names, 1–20; required for `node`, refused for `member`). A `node` plan is of kind `subscription` or `pass`; a `default` plan with audience `node` is refused (the free tier of a node is its quotas' `default`, R3). **As built** (amended 2026-12-14): an http module cannot refuse a core write inline, so these checks are kn-billing's packaged validation rules (`node-plan-needs-node-types`, `member-plan-has-no-node-types`, `no-default-node-plan`), each core's `422 VALIDATION_RULE_FAILED` at `/data/attributes/<field>` (p2/26 R2), and `audience`'s immutability is core's field flag `immutable` (`400 immutable`). `kn_billing_plans` becomes `treeScope: tenant` (03 R13): every binding reads the plans, and only a root binding writes them (`403 ORG_NODE_READ_ONLY` below the root, 03 R24). A node admin who holds `KN_BILLING__MANAGE` therefore cannot author a plan. | p4/12 R1, R2; p4/13 C13 |
| R41 | **Billing records name a node or a member.** `kn_billing_customers`, `kn_billing_subscriptions` and `kn_billing_passes` gain `node` (lookup to `org-nodes`, optional, unique on customers). Exactly one of `user` and `node` is set, else core's `422 VALIDATION_RULE_FAILED` (kn-billing's packaged validation rule `one-subject` on each of the three; amended 2026-12-14, as R40). kn-billing places a node's rows at that node (03 R24's placement, as its install principal holds a root assignment), so the node's own readers see its subscription in reach. Member rows stay at the root. Because a node with records cannot be deleted (03 R30), a node with billing records is kept until kn-billing removes them. Those rows are the module's to delete: slice 12's node offboarding asks kn-billing to purge a node's rows. | p4/12 C4; 03 R24, R30 |
| R42 | **`POST /{slug}/modules/kn-billing/node-checkout-sessions`** (route `node-checkout-sessions`, `required`, permission `KN_BILLING__NODE_BUYER`, a new package permission, `tree: self`, `actsFor: caller`, answer `redirect` to `checkout.stripe.com`). Body `{"data": {"type": "node-checkout-sessions", "attributes": {"plan": "<id>"}}}`. It buys for the caller's bound node (`Caller::node()`, 06 R47), never a node the body names. Checks, in order: (1) the caller is a user, else `403 BILLING_USER_ONLY`; (2) the bound node is not the root, else `422 BILLING_NODE_REQUIRED`; (3) the plan exists, else `404 BILLING_PLAN_NOT_FOUND`; (4) it is active, of audience `node`, of kind `subscription` or `pass`, has a `stripePriceId`, and the bound node's type is in its `nodeTypes`, else `422 BILLING_PLAN_NOT_PURCHASABLE`; (5) for a subscription plan, the node has no granting subscription, else `409 BILLING_ALREADY_SUBSCRIBED`; (6) the credential, as p4/12 C6 (5). **What it reads, and as whom.** kn-billing reads its own collections (plans, customers, subscriptions, passes) and the node's type as its install principal, under its service grants, filtered by `Caller::node()`. It never takes "none" from a read the caller's token could not see. This narrows 06 R46 for a module's own rows: R46's delegated token stays the rule for every read or write of the caller's data. **How** (p5/01 C22–C28, Craig 2026-12-13): the route declares `principal: true`, so its call also carries the install's principal token (`Kn-Principal-Token`, bound by `pth`); kn-billing makes these reads only through `RouteCall::principal()`, filters the customer, subscription and pass rows to the bound node (`node` equal to `Caller::node()`) and the plan to R42 (4)'s checks before it decides, and uses `platform()` (the delegated token) for anything of the caller's. It reads no other row through the principal client and returns no row it read there but the plan and the checkout URL. The Stripe call is p4/12 C6's and p4/13 C15's, with `metadata.knOrgNode` and `client_reference_id` `node:<id>`. (§5 Q5.) | p4/12 C6; p4/13 C15; 06 R44–R47 |
| R43 | **`POST /{slug}/modules/kn-billing/node-portal-sessions`**: the same route shape, for the bound node's Stripe customer; checks (1), (2), (6), then the node's customer row, read as R42 reads (`principal: true`, through `RouteCall::principal()`, filtered to `Caller::node()`), else `404 BILLING_NO_CUSTOMER`. | p4/12 C7; p5/01 C22–C28 |
| R44 | **The webhook resolves a node first.** The subject of an event is `metadata.knOrgNode`, else the member as p4/12 R9. A node that no longer exists records `failed` with reason `unknown-node`. Subscriptions, passes and the customer mapping are upserted for the node as for a member. | p4/12 R9, C11; p4/13 C16 |
| R45 | **`recompute_node(node)`** writes the node's `node-entitlements` row by p4/13 C11's steps 1–3 over the node's subscriptions and passes, with no default plan: a node with no granting subscription and no live pass has its row deleted, so its quotas' defaults apply (R3). A subscription or pass counts for a node only when its plan has audience `node` and lists the node's current type. p4/13's member `recompute` counts only `member` plans. So an event that maps a node's subscription to a member plan or to another type's plan (a switch in the Stripe portal) grants the node nothing from it. It runs where p4/13 C10 runs `recompute`: after every webhook event that resolves the node, in the plans delivery and in the maintenance job, whose reconcile, plan-change and expiry steps (p4/13 C17) cover node rows. | p4/13 C10, C11, C17 |
| R46 | **The manifest.** Object grants gain `read`, `create`, `edit`, `delete` on `node-entitlements` (`read` because an update reads the row first; amended 2026-12-14) and `read` on `org-nodes`; the package gains the fields of R40–R41, the two routes (each `tree: self`, `actsFor: caller`, `principal: true`, 06 R44, R46, p5/01 C22) and `KN_BILLING__NODE_BUYER`, which the package grants to the built-in System Administrator profile, as p4/12 C5 grants `KN_BILLING__MEMBER`; the tenant grants it to any other profile. The upgrade is a widening and asks for consent (the two routes also carry p5/01 C23's `principal` disclosure), and R15's check runs on its plan. | p4/03 C25; 06 R46; p5/01 C22, C23 |
| R47 | **The member routes stay as they are.** `checkout-sessions` and `portal-sessions` refuse a plan of audience `node` (`422 BILLING_PLAN_NOT_PURCHASABLE`) and keep their member checks. They declare `tree: root-only`, so a member bound below the root does not reach them (06 R45); opening them below the root is a later change. | p4/12 C6; 06 R44 |
| R48 | **Order of release.** kn-billing's PR builds on kn-sdk-rust `v0.47.0`, the release that carries 06's `Caller::node()` and `tree` on module routes and p5/01 C27's `RouteCall::principal()` and `principal` route member, and on a kn-dev `main` with this slice's core part and p5/01 C22–C28 built (core sends `Kn-Principal-Token`, kn-identity mints the acting principal token). It merges after the kn-dev PR. Until then kn-billing's install has no grant on `node-entitlements`, and every cap reads overrides and defaults only. | 06 R43; p5/01 C28; CLAUDE.md → Releases |

## 3. Deliberate changes

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| The quota stage, its advisory lock and refusal | spec p2/06 (`core-metadata/src/quota.rs`) | R4, R5, R7 |
| Member quotas, entitlement values and their meaning, `writableBy: modules`, the one-writer rule | p4/13 (`quota/member.rs`, `entitlements.rs`, `core-modules/src/contributors/permissions.rs`) | R1, R3, R14, R15 |
| The tree lock, the closure, node updates by node admins | 01, 07 (`core-org-tree`) | R6, R11, R13 |
| The DDL session and `LockTableShare` backfill | p1/07, p2/27 (kn-db, `core-metadata/src/rollups.rs`) | R10 |
| A trigger-kept count on a root table | 07 C3 (`platform_user.assignment_count`) | R9 |
| The `org-node` settings scope | 08 | R17, R20 |
| Postauth admission, its keys and headers | spec p2/18 (`kn-core/src/admission/ledger.rs`, kn-edge) | R21, R22 |
| The edge's usage batches | spec p2/06, p2/18 (`kn-edge-core/src/usage.rs`) | R26 |
| kn-billing's checkout, webhook, recompute and maintenance | p4/12, p4/13 (kn-billing) | R40–R47 |

### Changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Node usage is a counter kept by triggers, not a live count** (R9–R12). Spec p2/06 D2 counts live and refuses stored counters because they drift. | no | A write bound at A2 cannot count rows at A1 (A1), yet A's cap covers both. A trigger fires on every path that changes a row, so the counter cannot miss a write the way a pipeline-kept counter would. The counter holds only numbers, so it may sit outside the reach policy. |
| C2 | **Caps are data on quotas, overrides and entitlement rows, not `org-node` setting values.** DC 10 and 08 §4 planned "quota limits … per node" as settings. | yes | A setting resolves nearest-wins, but a cap bounds a subtree and every cap on the path applies at once. The tenant's quotas are protected operator terms (spec p2/06 Q2); a node cap is the provider's term with its customer, which kn-billing must be able to write. The rate share is a setting (R17), because nearest-wins is what it means (R20). This amends DC 10 (§8). |
| C3 | **A refusal above the caller's reach hides the numbers** (R7). | yes | The ancestor's usage counts sibling customers' rows; giving it to a customer would leak their size. Accepted: a customer can still learn the headroom left under an ancestor's cap by writing until the refusal flips. The numbers it never sees are the siblings' own. |
| C4 | **One meter per kind, one quota per cap.** Seats, portal seats, nodes and records of a collection are the meters; anything else a provider wants capped per node is a later meter (§4). | yes | The jobs the README names (users, records, child nodes) with the simplest set of counters. |
| C5 | **Rate shares do not nest** (R20). | yes | One node key keeps a request at one admission call and the bundle at three keys. Nesting would add a key per level of depth (up to 12, 01 R16). |
| C6 | **The postauth bundle may hold three keys** (R21), amending spec p2/18 Admission item 3's two. | no | Still one call. The ledger already sorts and locks all keys of a bundle. |
| C7 | **`QUOTA_EXCEEDED` gains `meta.kind` `node`** and `meta.scope` (R7). | yes | p4/13 C6 made `kind` a closed discriminator; this is its third value. |
| C8 | **kn-billing sells to nodes as well as members** (R40–R47), and one install writes both kinds of entitlements (R15). | yes | `billing.org-node-plans`. Two writers would let a node's caps come from a module the provider does not bill with. |
| C9 | **Seat statuses are read at the write, not over time.** A portal self-signup whose `signupPendingUntil` has passed still holds its node seat until p5/11's sweep changes the user (spec p2/06's tenant count excludes it at once). | yes (rarely) | A trigger sees row changes, not time passing. The sweep's change moves the counter. |
| C10 | **The usage read shows a node's caps to its readers** (R23): a quota's label, entitlement key and the node's limit, to a holder of `VIEW_NODE_USAGE` in reach, though `node-quotas` itself is root-only config. A `records` meter is left out when the reader may not read its collection. | yes | A customer's admin must see what it may use, or a refusal is a surprise. The quota's definition (collection, `where`, node types) stays root-only. |

## 4. Not in this slice

| What | Why | Where |
|---|---|---|
| Caps on flow runs, jobs, API calls or storage per node | Runs and API calls are metered (R26, R27); a cap needs a refusal point on each path. API calls are bounded by the rate share | later, on a provider's ask |
| Nested rate shares | C5 | later, if a provider asks |
| A node's free plan in kn-billing (`default` audience `node`) | the quotas' `default` is the free tier (R3, R40) | — |
| A reseller buying for its customers, or one bill for a subtree | R42 buys for the bound node only (§5 Q5) | later |
| Usage-based (metered) Stripe billing from node usage | no job asks for it; R23's read is the source when one does | later |
| The port `kn-billing.entitlements` answering a node | a node's entitlements are a core record any root reader reads (R14) | later, when a requirer needs it |
| The provider console's views of this data | slice 13 | 13 |
| Telemetry by node | R28 | — |
| A guest budget per node | Guests on one customer's custom host (p9/10) draw on the tenant's one guest budget (spec p2/18), so one customer's public forms can use it up for every customer. A guest node key from the host's node is the fix when a provider needs it | later, on a provider's ask |

## 5. Questions for Craig

Product calls only, each with a recommendation. All five are decided as recommended: ✅ Decided as
recommended (Craig's standing approval, 2026-12-13, "approve all recommendations and PR's").

**Q1. Is a seat a person or an assignment?** A person can hold assignments at two nodes of one
customer (two departments) or of one reseller (two customers). Counting distinct people per subtree
needs the whole set of a subtree's users at every check; counting assignments is one counter per
node. **Recommendation:** a seat is an assignment (R2). A person working for two of a reseller's
customers takes a seat at each, which is what each customer pays for. The cost: a person in two
departments of one customer takes two of its seats. ✅ **Decided as recommended** (Craig's standing
approval, 2026-12-13): a seat is an `ACTIVE` assignment of a counted user.

**Q2. May a node admin set the caps of the nodes below them?** A reseller wants to divide its
allowance among its customers. **Recommendation:** yes, through `entitlementOverrides` on nodes
strictly below their binding (R13), the same rule as every other node edit (07 R11), and only to
lower: a node admin never sets a cap above what the node bought or the quota's default gives it.
The reseller's own cap still bounds the sum, and no one sets their own node's caps. ✅ **Decided as recommended**
(Craig's standing approval, 2026-12-13): a node admin sets overrides only below their own node,
and only to lower a cap.

**Q3. Do rate shares nest?** A reseller with a 30 % share and customers with 10 % each: should a
customer's request count against both? **Recommendation:** no; a request takes its nearest share
only (R20, C5). It keeps admission at one call with three keys. A provider that wants a reseller's
customers inside the reseller's share leaves them without their own value. ✅ **Decided as
recommended** (Craig's standing approval, 2026-12-13): nearest share only.

**Q4. Who sets node rate shares?** Spec p2/18 made the member share protected, the operator's
lever. A node share divides the provider's own budget among its customers. **Recommendation:** the
tenant's admins at the root set it (not protected, R17), and the operator cannot set a platform
value for it (R18). Node admins cannot (`nodeAdminEditable` false). ✅ **Decided as recommended**
(Craig's standing approval, 2026-12-13): tenant admins set node shares; not protected.

**Q5. Who buys a node's plan, and does a manual override beat what was bought?** **Recommendation:**
a user bound at the node, holding kn-billing's `KN_BILLING__NODE_BUYER`, buys for that node only
(R42); a reseller paying for its customers is later (§4). The provider's override wins over the
bought value (R3), so a negotiated deal holds without touching Stripe, and `null` lifts a cap.
✅ **Decided as recommended** (Craig's standing approval, 2026-12-13): the buyer buys for their
bound node; an override wins.

## 6. Test map

DB tests run against a real Postgres (kn-core's `*_it` targets). Cases are in `acceptance/org-tree/`,
tagged `forSlice('p9/11')`: `node-quotas.spec.ts`, `node-usage.spec.ts`, `node-rate-shares.spec.ts`
and `node-billing.spec.ts`, with helpers in `support/node-quotas.ts`.

| Rule | Test | Where |
|---|---|---|
| R1 | `node-quotas.spec.ts` › "node-quotas checks its rows"; kn-core unit `core_metadata::quota::node::tests::row_problems_name_each_pointer` | black-box; unit |
| R2 | `node-quotas.spec.ts` › "seats count active assignments at the node and below"; `node-usage.spec.ts` › "usage rolls up the tree"; kn-core unit `core_metadata::quota::node::tests::seats_follow_type_and_status`; DB `records_it::node_quotas::seats_follow_assignments_and_status` | black-box; unit; DB |
| R3 | `node-quotas.spec.ts` › "an override beats the default, and null lifts the cap"; kn-core unit `core_metadata::quota::node::tests::cap_reads_override_then_entitlement_then_default`; DB `records_it::node_quotas::override_beats_the_default` | black-box; unit; DB |
| R4 | `node-quotas.spec.ts` › "a records cap at a customer refuses the create past it"; kn-core DB `records_it::node_quotas::records_cap_refuses_past_it` | black-box; DB |
| R5 | `node-quotas.spec.ts` › "a reseller's cap covers its customers", "a record moved into a capped subtree is checked"; kn-core DB `records_it::node_quotas::ancestor_refusal_names_no_numbers` | black-box; DB |
| R6 | `node-quotas.spec.ts` › "a node move past a cap is refused" | black-box |
| R7 | `node-quotas.spec.ts` › "a refusal above the caller's reach names no node or numbers" and the in-reach refusal's `meta` in "a records cap at a customer …" | black-box |
| R8 | `node-quotas.spec.ts` › "lowering a cap removes nothing" | black-box |
| R9 | kn-core DB `records_it::node_quotas::usage_rolls_up_the_tree` (the trigger's counts, no root row); kn-db `ddl::tests::node_meter_renders_no_value`; kn-core `scans::org_node_usage_has_no_rust_writer` | DB; unit |
| R10 | kn-db `ddl::tests::{node_meter_rebuild_names_the_tenant_and_the_quota, seat_meter_rebuild_names_the_tenant}`; kn-core DB `collections::it::reconcile_reports_a_missing_node_meter` (§10 D3) | unit; DB |
| R11 | `node-quotas.spec.ts` › "a refusal above the caller's reach …"; kn-core unit `core_metadata::quota::node::tests::refusal_hides_an_ancestors_numbers`; DB `records_it::node_quotas::{ancestor_refusal_names_no_numbers, usage_rolls_up_the_tree}` | black-box; unit; DB |
| R12 | kn-core `catalog_follows_conventions` (the exceptions and reasons), `core_tables_are_exactly` | DB |
| R13 | `node-quotas.spec.ts` › "an override is written only below the writer's node", "a node admin cannot raise an override" | black-box |
| R14 | `node-quotas.spec.ts` › "node-entitlements is written only by modules", "node quotas and node entitlements are root-only" | black-box |
| R15 | kn-core unit `core_modules::contributors::permissions::tests::node_entitlements_share_the_one_writer`, `core_modules::entitlements::tests::dropping_the_writer` | unit |
| R16 | `node-quotas.spec.ts` › "an override beats the default …" (each write reads the rows afresh: no cache exists) | black-box |
| R17 | `node-rate-shares.spec.ts` › "the node share is an org-node setting, not protected", "a node share out of range is refused" | black-box |
| R18 | `node-rate-shares.spec.ts` › "a platform value of the node share is refused" | black-box |
| R19 | kn-core DB `admission::it::node_share_is_inert_without_a_daily_limit` | DB |
| R20 | kn-core unit `admission::ledger::tests::{nearest_share_wins, null_share_stops_the_walk, no_value_no_key}` | unit |
| R21 | `node-rate-shares.spec.ts` › "a node's share caps its subtree, not its sibling"; kn-core DB `admission::it::{node_key_debits_with_tenant_and_user, three_keys_one_call}`; kn-edge `admission::it::postauth_body_carries_the_node` | black-box; DB |
| R22 | kn-core DB `admission::it::guest_has_no_node_key`; kn-edge `admission::it::node_share_denial_headers` | DB |
| R23 | `node-usage.spec.ts` › "a node's usage lists its meters", "usage rolls up the tree"; kn-core DB `records_it::node_quotas::usage_rolls_up_the_tree` | black-box; DB |
| R24 | `node-usage.spec.ts` › "usage needs a filter", "children are listed with filter[parent]", "usage is read only in reach"; kn-core unit `node_usage::api::tests::a_filter_is_required`; DB `records_it::node_quotas::usage_reads_only_in_reach` | black-box; unit; DB |
| R25 | `node-usage.spec.ts` › "usage needs VIEW_NODE_USAGE"; kn-core DB `records_it::node_quotas::usage_reads_only_in_reach` | black-box; DB |
| R26 | `node-usage.spec.ts` › "API calls are counted at the caller's node"; kn-edge `usage::tests::calls_are_reported_per_node`; kn-core DB `quota::it::{usage_report_records_the_node, unknown_node_records_only_the_tenant}` | black-box; unit; DB |
| R27 | `node-usage.spec.ts` › "a node's usage lists its meters" (`flow-runs` among them) | black-box |
| R28 | `tagging.spec.ts` › "the open operations are exactly the expected set" (telemetry stays out of it) | black-box |
| R29 | kn-protocol lint; `tagging.spec.ts` › "the open operations are exactly the expected set" (the implementation PR adds `GET /api/org-node-usage` to its `OPEN` list) | protocol; black-box |
| R30 | kn-core `catalog_follows_conventions`; `core_tables_are_exactly` | DB |
| R31 | kn-core DB `authz_it::member_quotas` and `quota::it` unchanged (stage 8b runs before 8c) | DB |
| R32 | kn-core DB `records_it::node_quotas::non_root_retype_out_of_a_cap_is_refused` (stage 8c, §10 D5) | DB |
| R33 | kn-core DB `records_it::node_quotas::capped_collection_keeps_tree_scope` | DB |
| R34 | kn-core DB `records_it::node_quotas::member_quota_counts_tenant_wide` (rows at two nodes count once for their owner; a caller bound at A1 is refused by B's row), `records_it::node_quotas::seats_follow_assignments_and_status` (a person at two nodes is two seats in the subtree, one user at the root); the p4/13 suite `authz_it::member_quotas` unchanged | DB |
| R40 | `node-billing.spec.ts` › "a node plan needs node types", "a plan cannot be created below the root"; kn-billing `plans::tests::{audience_is_immutable, node_types_required_for_node, default_node_plan_refused}` | black-box; kn-billing unit |
| R41 | kn-billing `records::tests::exactly_one_subject`; kn-billing DB `it::node_rows_sit_at_the_node` | kn-billing |
| R42 | `node-billing.spec.ts` › "a node checkout at the root is refused", "a node checkout for another node type is refused"; kn-billing `routes::checkout::tests::{node_from_the_caller_never_the_body, check_order_for_nodes, metadata_names_the_node, own_rows_read_as_install_principal, own_rows_filtered_by_the_bound_node, caller_data_stays_on_the_delegated_client}`; kn-billing `package::tests::node_routes_declare_principal` | black-box; kn-billing unit |
| R43 | kn-billing `routes::portal::tests::node_portal_needs_a_node_customer` | kn-billing unit |
| R44 | kn-billing `webhook::tests::{node_metadata_first, unknown_node_fails}` | kn-billing unit |
| R45 | kn-billing `entitlements::tests::{node_row_from_subscription_and_passes, node_with_nothing_has_no_row, node_counts_only_node_plans_of_its_type, member_recompute_ignores_node_plans}`; `jobs::tests::maintenance_covers_nodes` | kn-billing unit |
| R46 | kn-billing `package::tests::manifest_grants_node_entitlements`; kn-core DB `authz_it::module_installs::node_entitlements_writer_conflict` | kn-billing; DB |
| R47 | `node-billing.spec.ts` › "the member checkout refuses a node plan" | black-box |
| R48 | the kn-billing PR's description names the SDK tag (`v0.47.0`) and the kn-dev commit it builds on | review |
| C1–C10 | covered by the rules they cite | — |

## 7. Contracts touched

**The contract between kn-dev and kn-billing** (rule 9) is
`kn-protocol/schemas/entitlements/node-entitlement.v1.schema.json`: the attributes of a
`node-entitlements` record (R14), with `values` by `$ref` to the existing `values.v1`. kn-billing
writes the records through core's record API under that schema, as it writes `user-entitlements`.
A kn-core test holds the collection's generated schema equal to it, as `published_config_schemas`
does for config types. The call claims' `nid` (06 R43) and `module-routes.v1`'s `tree` (06 R44) are
06's contracts, used unchanged.

| Kind | File |
|---|---|
| New | `schemas/entitlements/node-entitlement.v1.schema.json`; `schemas/config/types/node-quotas.v1.schema.json` (generated, like `member-quotas.v1`); `openapi/core/org-node-usage.yaml` (`GET /api/org-node-usage`, `x-kn-tree: reach`, resource `org-node-usage`) |
| Changed | `schemas/internal/rate-admission.v1.schema.json` (`$defs/postauth.orgNodeId`; the decision's `limitingKey` gains `node`); `openapi/internal/quotas.yaml` (`entries[].orgNodeId`); `openapi/core/org-admin.yaml` (07's `PATCH /api/org-nodes/{id}` gains `entitlementOverrides`); the package entries of `node-entitlements` and `node-quotas`, with their `x-kn-tree` (`root-only`) |
| Changed | `errors.yaml`: `QUOTA_EXCEEDED` (`meta.kind` `node`, `meta.scope`, `meta.orgNode`); `NODE_QUOTA_COLLECTION_INVALID`, `NODE_QUOTA_WHERE_INVALID`, `NODE_QUOTA_LIMIT`, `NODE_QUOTA_RETYPE`, `ORG_NODE_OVERRIDE_EXCEEDS`; constraint `rootTypeNotAllowed` reused, `scopeNotAllowed` reused; `ENTITLEMENTS_WRITER_CONFLICT`'s description names both collections |
| Changed | settings: `rate.node-share` (kn-edge's definitions), `quotas.node.max-active`; permissions catalog: `VIEW_NODE_USAGE` |
| Generated | `generated/tree-operations.json` (regenerated) |
| SDK | kn-sdk-rust `kn-db`: `DdlOp::AddNodeMeter`, `DdlOp::DropNodeMeter`, `DdlOp::RebuildNodeMeter`, `DdlOp::RebuildSeatMeters`, `Meter`, `NODE_METER_TRIGGERS`; the function `kn_node_meter()` is kn-core's migration (§10 D2); the trigger ⇔ quota check is core-storage's `reconcile::meter_mismatches` (§10 D3). kn-sdk-rust `kn-rate`: `KeyKind::Node`, `LimitingKey::Node` (its `Decision` is `deny_unknown_fields`, so the edge and core change together) |
| kn-billing | its package (`kn_billing_plans.audience`, `nodeTypes`; `node` on three collections; the two routes in `module-routes.json`; `KN_BILLING__NODE_BUYER`), its manifest grants; no kn-protocol file of its own changes |

## 8. Docs to update

- This status line; `specs/p9/README.md` row 11; README design call 10 amended (C2: quota caps are
  node quotas and entitlements, not settings; the rate share is a setting).
- `inventory/features.yaml`: `core.tenancy.org-node-quotas` and `billing.org-node-plans` move to
  `done` when their PRs merge, with `docs` naming this spec and `tests` the cases above.
- kn-core `CLAUDE.md` (a p9/11 package-map row), `.claude/docs/settings.md` (→ Quotas and tiers →
  Node quotas), `docs/schema.md` (the three tables, the triggers, the exceptions),
  `docs/authorization.md` (→ Node entitlements; the one-writer rule for both kinds), `docs/query.md`
  (→ Usage per node), `docs/errors.md` (`QUOTA_EXCEEDED`'s node form).
- kn-edge `CLAUDE.md` and `docs/operations.md` (the node key; usage per node).
- kn-sdk-rust `CLAUDE.md` (kn-db's node meter operations).
- Spec p2/18 → Admission item 3 (three keys); spec p4/13 C3 (both kinds); spec 08 §4's row
  (pointing here).
- kn-billing `CLAUDE.md` and `README.md` (node plans), in its own PR.
- **Security paths** (`.github/security-paths.yaml`, spec p9/11 and the reason):
  - `kn-core/crates/core-org-tree/` (already listed whole: `caps`, `usage` join it);
  - `kn-core/crates/core-metadata/src/quota/node.rs` (stage 8c: the reach-hiding refusal, R7);
  - `kn-core/crates/kn-core/src/admission/` (the node key; today not listed, though it decides
    rate admission);
  - `kn-sdk-rust/crates/kn-db/src/ddl.rs` and the SQL file that defines `kn_node_meter()` (new: the node meter operations install a trigger as `kn_platform` in the DDL session, CLAUDE.md rule 4's one elevation);
  - `kn-sdk-rust/crates/kn-rate/` (new: it decides which keys a request is admitted on);
  - kn-core's migration that creates `org_node_usage` and the seat triggers (new: the triggers decide what counts);
  - already listed and touched: `/kn-edge/` (whole), `kn-core/crates/core-modules/` (R15),
    `kn-core/crates/core-authz/` (the `writableBy` clamp on `node-entitlements`).
  - kn-billing's own list (its `CODEOWNERS`): `src/routes/` and `src/webhook/` are already listed
    and hold R42–R44. No new kn-billing path.

## 9. Reviewer bot

An independent reviewer read the spec at `ddbc90488` (kelta-io/kn-dev#1046): 18 findings, 2 high, 9
medium and 7 low. All are accepted. One is accepted in part: 13's per-row ordering inside a bulk
batch cannot be fixed, so its deadlock is retried.

| # | Sev. | Finding | Disposition |
|---|---|---|---|
| 1 | high | A node admin could lift or raise caps below them, or retype a node out of a cap | Accepted: R13 lets a node admin set only an integer or `false` no higher than steps 2–3 give, and never remove a lower key (`403 ORG_NODE_OVERRIDE_EXCEEDS`); R32 refuses a non-root retype out of a cap and checks a retype into one; §5 Q2 says "only to lower"; case "a node admin cannot raise an override" |
| 2 | high | The buyer's token could not read root plans; a node admin could author and buy a plan | Accepted: R40 makes `kn_billing_plans` `treeScope: tenant` (written at the root only); R42 reads plans as the install principal; case "a plan cannot be created below the root" |
| 3 | medium | Subscription and customer lookups on the delegated token read "none" | Accepted: R42 and R43 read kn-billing's own rows as its install principal, filtered by `Caller::node()`, narrowing 06 R46 for a module's own rows. **Re-opened 2026-12-13:** `kn-module` `v0.46.0` gave an acting route no principal client, so the fix had no mechanism. Craig decided (p5/01 §5 Q4) that core also sends the principal token on a route that declares `principal: true`; p5/01 C22–C28 build it and p5/01 §9 A1–A6 record the trade-off (a caller's request runs with the module's full service access) and the guardrails that answer it |
| 4 | medium | A node could be granted a member plan or another type's plan | Accepted: R45 counts only node plans that list the node's current type; member recompute ignores node plans; kn-billing tests added |
| 5 | medium | The trigger function was underspecified; a lost trigger went unseen | Accepted: R9 pins `search_path`, qualifies tables, forbids dynamic SQL; R1 maps `where` fields to columns at save; R10 has reconcile and `check_catalog` report a trigger/quota mismatch; §8 lists the function's SQL file |
| 6 | low | A records meter showed a count of a collection the reader cannot read | Accepted: R23 leaves such a meter out; C10 records what the read still shows |
| 7 | low | Writing until the refusal flips reveals ancestor headroom | Accepted as a known limit, recorded in C3 |
| 8 | low | Guests on one customer's host share the tenant's guest budget | Accepted: §4 row "A guest budget per node" |
| 9 | medium | A move raced writes inside the moved subtree | Accepted: R6 locks the moved subtree's nodes `FOR UPDATE` before its quota locks, and assignment writes take 03 R25's node lock; DB test `move_waits_for_writes_in_the_moved_subtree` |
| 10 | medium | Seat counters could drift by write skew; the migrate step raced serve | Accepted: R9's seat triggers read the other side `FOR SHARE`; R10 builds seat counters in the installing migration and adds `org-tree recount-usage`; DB test `concurrent_status_and_assignment_count_once` |
| 11 | medium | A reactivation adding k seats was checked as one | Accepted: R5 counts `k` and refuses `used + k > cap`; DB test `reactivation_adds_each_assignment` |
| 12 | medium | "No Rust writes the counters" contradicted the recount and the delete cleanup | Accepted: R9's foreign key cascades on node delete (R12, R26); the recount is kn-db's `DdlOp::RebuildNodeMeter` (R10) |
| 13 | medium | Per-row upserts serialize writers; bulk batches could deadlock | Accepted in part: R9's triggers are statement-level, sum per node, skip zero deltas and the root, and apply in node-id order; R11 reads the root live. Within a batch, rows still lock in row order, so a `40P01` is retried as p6/09's busy row |
| 14 | low | Lock order; a row that starts matching; the writer set; `treeScope` change | Accepted: R5 fixes the order (p2/06 → member → node quotas by depth, name, id) and checks rows that newly count; R4 runs exactly where 8b runs and names 07 R20 invitations; R33 refuses a capped collection's `treeScope` change |
| 15 | medium | Missing tests | Accepted: DB tests for invitations, override bounds, retype, a missing trigger and delete cascade; `where` on a non-records meter is `400 notApplicable` (R1) with a case |
| 16 | low | Case cleanup and a stale-revision `503` | Accepted: the seat and move cases delete what an unexpected `201` made; the share case waits past the `503` |
| 17 | low | `limitingKey: node`, `kn-rate`, the org-admin contract | Accepted: §7 adds `limitingKey`, `KeyKind::Node`, `LimitingKey::Node` and `org-admin.yaml`; Repos and §8 add `kn-rate` |
| 18 | low | README dependencies; billing rows block node deletes | Accepted: README row 11 lists 05–08; R41 points at slice 12's offboarding |

### Hand-over

- **For Craig:** p4/13's member quotas counted an owner's rows in the write's transaction, which
  since slice 03 sees only the binding's reach, so a member with assignments at two nodes was
  counted per binding. Craig decided (2026-12-13) that this slice fixes it: R34.
- **For slice 13:** read R23 for usage and caps; write overrides through `org-nodes` (R13) and
  quotas through `node-quotas` (R1).

## 10. Implementation notes (decided gaps)

The implementer decided these where the spec was silent or did not match the code; each is the
simplest sound reading, recorded here as the operating procedure asks.

- **D1. `rate.node-share` is core's setting** (R17). Core reads it in the admission transaction
  (R21), so it is defined in core's `setting-definitions.json` under category `rate`, scope
  `org-node` only; a platform or tenant value is `400 scopeNotAllowed` (R18). kn-edge never reads
  it.
- **D2. `kn_node_meter()` is kn-core's migration** (`0150_node_quotas.sql`), not kn-db SQL. kn-db
  renders only the triggers that call it (`AddNodeMeter`) and the rebuilds; kn-db holds no table
  of core's. The function is `SECURITY INVOKER` with a pinned `search_path` and no dynamic SQL,
  as R9 says; the seat triggers on `org_assignment` and `platform_user` are `SECURITY DEFINER`
  (owned by the migration role), since a tenant role may not read another user's assignments
  under the reach policy, and they too name every table schema-qualified.
- **D3. The trigger ⇔ quota report is reconcile's** (R10). kn-db's `check_catalog` holds no list
  of core's quotas, so `reconcile-collection-tables` reports each mismatch as an `ORPHANED` item
  `node meter <table>` with a detail (a trigger with no active quota, or an active quota with no
  trigger). It never fails the step: a fresh upgrade has quotas with no trigger until
  `build-quota-meters`, the migrate step after it, builds them.
- **D4. The recount covers seats** (R10): `org-tree recount-usage` also runs
  `DdlOp::RebuildSeatMeters`, which locks `org_assignment` and `platform_user` in `SHARE` mode for
  the tenant's transaction (an operator command, so a short write stall is acceptable) and
  recounts the seat meters from them.
- **D5. Moves and retypes are checked in write stage 8c** (R6, R32), with the record writes,
  rather than in core-org-tree: the move locks its subtree `FOR UPDATE`, then adds per meter
  under each newly capped ancestor; the closure is rewritten by the effect after the store, so
  the check reads the pre-move closure as R6 asks.
- **D6. A portal seat's signup expiry is not followed.** `signupPendingUntil` (p5/11) makes an
  expired portal signup hold no tenant seat; the node meter counts the user while its status is
  `PENDING_ACTIVATION`, until kn-identity's expiry sweep changes the status.
- **D7. `VIEW_NODE_USAGE` is not setup-grade**: it reads counts, and a node's own readers use it.
- **D8. The usage read's errors.** A page parameter with `filter[orgNode][eq]` is `400
  INVALID_QUERY` at `page`; a malformed id is `400 INVALID_QUERY` at its parameter. The root's
  `api-calls` total is the tenant's `quota_usage` row; a non-root node's is the sum of its
  subtree's `org_node_period_usage` rows.
- **D9. The test map names the tests that exist.** The extractor's map named about sixty kn-core
  DB tests under `org_tree_it::node_quotas` and `org_tree_it::node_usage`. The implementer built
  the black-box cases as written and nine DB tests in `records_it::node_quotas` (on the record
  routes, where the binding and the refusal's `meta` are observable) plus the unit tests beside
  the code, so each kn-dev rule has at least one test and the map lists those. Not built as DB
  tests, covered only black-box: the concurrency and lock-order cases (R5), the move case (R6),
  the override bound for a node admin (R13), R16's re-read and R27's flow-run count. R15's
  one-writer rule is unit-tested in core-modules (the plan's check reads every install the same
  way for both collections).

