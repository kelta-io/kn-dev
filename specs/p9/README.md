# Phase 9 — Org tree: multi-tenancy inside a tenant

Scope and gate: `ROADMAP.md` → Phases → Phase 9. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Phase 9 has
no reference in today's Kelta: each spec says "Reference: none" for the tree itself and reads
today's Kelta only for the jobs it extends (delegated admin scopes, custom domains, portal users).

**Status (2026-12-11):** ⚪ Draft. Craig set the model and the phase on 2026-12-11 and decided
Q1–Q3 as recommended the same day (→ Decisions). Slice 00 (the spike) confirmed design call 1 on
2026-12-12 (Craig accepted its 9 residual misses); its round 4 (Q9, K = 2048, the binding) ran
the same day, and the spike is done. Slices 01 and 02 are built (✅: each §5 decided as
recommended on 2026-12-12, and the reviewer bot's findings answered; 02's Q5 changed design call
8 to the refresh-based switch). Slice 03's spec is a draft (§5 Q1–Q3 open); slice 08's
spec is reviewed (🟡: §5 Q1–Q4 decided as recommended on 2026-12-13). Legend of the Spec column:
⚪ not specced, 🟡 spec reviewed, 🔵 building, ✅ built (the merged PRs).

## Why

A customer who runs their whole business on one Kelta tenant and sells a multi-tenant product to
*their* customers (the **provider**) needs, inside that one tenant:

- data partitioned by customer;
- a customer's admins managing their own users;
- a reseller seeing its own customers' data and nobody else's;
- the product branded and configured per customer, with the customer's own SSO;
- usage metered and billed per customer;
- evidence, for the provider's customers, that the isolation holds.

Today the tenant is the only isolation boundary. Inside it there is one flat user population
(`INTERNAL` / `PORTAL` / `SERVICE`) and one row control, owner scope (spec p2/25). Groups, record
shares and delegated admin are `later`. Settings, branding, sign-in methods and password policy are
tenant-wide, and the finest grain of quotas, rate limits, metering and telemetry is the tenant.

## The model (Craig, 2026-12-11)

- **The Kelta tenant stays the security boundary and the one authN boundary.** One issuer per
  tenant, one user per email, as today.
- **An arbitrary tree of nodes lives inside it.** The provider defines node types (reseller,
  customer, department, …) and which may sit under which.
- **A user is assigned to one or many nodes.** Each assignment carries the profile the user holds
  at that node.
- **An assignment reaches its node and every node below it.**
- **A session has one active assignment.** The user picks it at sign-in and can switch.

### Terms

| Term | Meaning |
|---|---|
| **provider** | The customer that owns the Kelta tenant and sells to its own customers. |
| **org tree** | A tenant's tree of org nodes. Every tenant has exactly one **root** node, created with the tenant. |
| **org node** | A node of the tree. Its **node type** comes from the `org-node-types` config type (name, allowed parent types). |
| **assignment** | `(user, node, profile, status)`. A user has one or more. |
| **active node** | The node of the session's active assignment. |
| **reach** | The active node's subtree: the active node and every node below it. |
| **tree-scoped collection** | A collection whose records each belong to one node (system field `orgNode`). |

With one node, the root, everything behaves as it does today. The tree is invisible until a
provider adds a second node.

## Slices

| # | Slice | Repos | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 00 | **Spike (blocking)**. Closure-table RLS at 1M rows, 10k nodes, depth 8: list, count, `_aggregate` and search p99 with and without the root fast path; `WITH CHECK` correctness under concurrent node moves. Fallback: an `ltree` path on each record (moves rewrite records). Decides design call 1. | kn-sdk-rust (kn-db), kn-core | `core.tenancy.org-tree` | — | ✅ #1018–#1021: [`00-closure-rls-spike.md`](00-closure-rls-spike.md), [`RESULT.md`](https://github.com/kelta-io/kn-dev/blob/f59a0b2768d4be8c6c5d99651c9547eb2da51600/spikes/p9-00-closure-rls/RESULT.md). The closure table stands: correctness green, 98 of 107 timing cells with C6–C10, moves 35–90 ms, K = 2048; the residual misses accepted (spec Q3, Q5); C10's root role allowed (spec Q4) |
| 01 | **Org tree model** (security). `org-node-types` config type, the `org-nodes` system collection, the closure table and its maintenance, the root node at provisioning, node moves, node status, quotas `quota.max-org-nodes` and `quota.max-tree-depth`; `tenant_isolation` as one init plan (C6), platform-wide. | kn-core, kn-sdk-rust (kn-db), kn-protocol; the C6 policy migration in kn-identity, kn-notify, kn-files, and its test in kn-dev `kn/` | `core.tenancy.org-tree` | 00 | ✅ #1026: [`01-org-tree-model.md`](01-org-tree-model.md) (spec #1022). The `core-org-tree` crate, the closure table under the tenant's tree lock, the root at provisioning and the step `create-org-tree-roots`, C6's init-plan `tenant_isolation` in every service with the step `rewrite-tenant-isolation`; `acceptance/org-tree` 24 of 24 |
| 02 | **Assignments and tokens** (security). `org-assignments`; every existing user's root assignment, carrying today's profile; the token claims `org_node` and `org_assignment`; `profile_id` from the assignment; the assignment picker and the switch; `nid` in `Kn-Assertion`; `Authenticator::signed_in` checks the assignment; revocation when an assignment or node changes. | kn-identity, kn-edge, kn-core, kn-protocol, kn-shell | `core.authz.org-assignments` | 01 | ✅ [`02-assignments-and-tokens.md`](02-assignments-and-tokens.md) (spec #1027). `org-assignments` and every user's root assignment (kn-core 0130, the step `create-root-assignments`), the claims `org_node` and `org_assignment`, `nid`/`aid` in `Kn-Assertion`, the picker and the refresh-based switch (kn-identity 0019), the edge's binding checks and `NON_ROOT_ROUTES`, the shell's switcher; cases in `acceptance/org-tree/` |
| 03 | **Data-plane enforcement** (security). The required node scope on `TenantTx`; the GUC `app.current_org_node`; the `org_node_reach` policy on every tree-scoped table; the `orgNode` system field; `treeScope` and `treeReads`; placement and reference rules; per-node unique scope; the catalog check; `read_scope` and Cedar composition. | kn-sdk-rust, kn-core, kn-protocol | `core.authz.org-reach` | 01; paired with 02 | ✅ [`03-data-plane-enforcement.md`](03-data-plane-enforcement.md) (spec #1033). kn-db's `NodeBinding`, the GUC and `kn_org_root`, the reach policies of every user table, `orgNode`, `treeScope`/`treeReads`, placement and references, per-node unique keys, the reach in the read scope (an array to K = 2048, a closure subquery above), every other surface refused below the root, kn-edge's interim tree guard; `acceptance/org-tree` cases tagged `@p9-03` |
| 04 | **Fail-closed surface tagging** (security). `x-kn-tree` on every kn-protocol operation, the lint that refuses an untagged one, core's refusal of a non-root caller on `root-only`, and `reports/tree-parity.md`. Pattern: spec p8/04. | kn-protocol, kn-core, kn-edge, kn-sdk-rust (`kn-routes`) | `core.authz.org-reach` | 03 | ✅ #1050 (stacked on #1048): [`04-surface-tagging.md`](04-surface-tagging.md) (spec #1037; §5 Q1–Q3 decided as recommended, 2026-12-13: the caller's own routes and PATs open as `self`, telemetry and mail logs stay `root-only`; the reviewer bot's 19 findings answered in its §9). Five scopes (`reach`, `self`, `subtree-admin`, `root-only`, `public`) with `until` naming the slice that opens an operation; one generated table read by the edge (replacing `NON_ROOT_ROUTES`) and core's gate; cases in `acceptance/org-tree/` |
| 05 | **Read surfaces** (security). Search (`search_document.org_node_id`), the realtime check, `_aggregate`, metrics (p8/09), record history, list views, record exports. | kn-core | `core.authz.org-reach` | 04 | ✅ (stacked on #1050 and #1048): [`05-read-surfaces.md`](05-read-surfaces.md) (#1041; §5 Q1–Q2 decided as recommended, 2026-12-13: history follows the record when a record or a node moves, the provider's shared list views show read-only at every node). Search keeps reach on the live record (no node column, a move needs no reindex); `_aggregate`, metric results and drivers, a record's history, version and diff read only the reach; realtime admits a node binding and decides reach per event and binding from one closure probe; collection definitions, metric definitions and view renders are `self`; collection history and `_revert` stay `root-only`; `list-views` is `treeScope: root-write` (migration 0132, three `org_root_write_*` policies, convention 8); cases in `acceptance/org-tree/` tagged `@p9-05` |
| 06 | **Async and module surfaces** (security). Flows, jobs and approvals with a node context, per-node schedule fan-out and bounded `runAs`; `orgNodeId` in the event envelope and outbox; node context in the module SDK; kn-files; kn-mcp; the audit log's node. | kn-core, kn-sdk-rust, kn-files, kn-mcp, kn-protocol | `core.authz.org-reach` | 04 | 🟢 Built, in review: [`06-async-and-module-surfaces.md`](06-async-and-module-surfaces.md) (spec #1042; §5 Q1–Q4 decided as recommended, 2026-12-13). Work carries a node context `(node, assignment, boundAt)`, never a reach; every hop rebinds and checks it, and new work only narrows. Runs bind their trigger's node, `runAt: root` opts out, schedules fan out per node type; the envelope and outbox carry `orgNodeId`; module routes declare `tree`; kn-files and kn-mcp open as `reach`; module tasks and action calls stay at the root; ancestor reads, the root's included, are audited. R46 is amended by spec p5/01 C22–C28 (2026-12-13): a `self` route may also declare `principal: true` and read the module's own rows with the install's principal token, filtered by `Caller::node()`. It also opens `GET /api/bulk-jobs` and core's documents, agent views and operation plans, tagged `until: p9/06` by slice 04. Cases in `acceptance/org-tree/` |
| 07 | **Delegated node administration** (security). Subtree admin operations (child nodes, users, assignments); the `assignableProfiles` ceiling; invitations to a node (extends p2/17, p5/10); the user directory limited to reach; the node-admin area in the shell. | kn-core, kn-identity, kn-shell, kn-protocol | `core.authz.delegated-node-admin` | 04 | ✅ Built: [`07-delegated-node-admin.md`](07-delegated-node-admin.md). §5 Q1–Q6 decided as recommended, Q7–Q8 decided by Craig, 2026-12-13: redeeming an invitation's link activates the `PENDING_ACTIVATION` user it created, and invitation mail is branded at the invited node. R28–R30 (node admins brand their reach with marked keys, from choices the provider places per node) landed in the follow-up PR. The `assignableProfiles` ceiling, `org-assignments` under the reach policy, invitations to a node, owned users, and kn-identity's admission judged on the binding; it found a live gap in kn-identity's other-user branches (its C9) |
| 08 | **Node settings and branding** (security). An `org-node` settings scope that inherits down the tree; themes, `ui-messages`, the home route and the mail from-name per node; the sign-in page branded by node. | kn-sdk-rust (kn-settings), kn-core, kn-identity, kn-notify, kn-shell | `core.tenancy.org-node-settings` | 02 | ✅ [`08-node-settings-and-branding.md`](08-node-settings-and-branding.md) (spec #1034). The `org-node` scope (kn-core 0134, kn-sdk-rust 0.46.0), the five per-node keys, message sets, the internal effective-settings route, the sign-in pages branded by `kn_org_node`, mail at the message's node (kn-notify 0011); writes from the root only until 07 (07 R29 opened marked keys to node admins); cases in `acceptance/org-tree/`. A security slice |
| 09 | **Customer-brought identity** (security). `oidc-providers` bound to a node; verified email domains; home-realm discovery; JIT into a node with a ceiling-checked profile; password and MFA policy per node, with step-up on a switch. | kn-identity, kn-core | `identity.node-sso` | 07, 08 | ✅ [`09-customer-identity.md`](09-customer-identity.md) (§5 Q1–Q5 decided as recommended, 2026-12-13; built 2026-12-13, kn-core migration 0142, kn-identity 1.20.0, kn-mcp 1.21.0). It binds providers and sign-in policy to nodes and adds home-realm discovery to kn-identity, so it is a security slice; cases in `acceptance/org-tree/` tagged `@p9-09` |
| 10 | **Custom domains to a node** (security). Add, verify and remove a domain; a host resolves to (tenant, default node) for branding and home-realm discovery. | kn-core, kn-edge, kn-shell | `core.tenancy.custom-domains`, `edge.custom-domain-routing` | 08 | 🔵 Building: [`10-custom-domains.md`](10-custom-domains.md) (spec #1038; §5 Q1–Q4 decided as recommended, 2026-12-13). `org-node-domains` and its checks (kn-core 0135), the DNS proof through every resolver, the one-holder platform table `custom_host` with confirmed takeover, lapse and reconcile jobs, ACME `tls-alpn-01` certificates with keys in the vault's platform envelope, the internal host registry; kn-edge resolves custom hosts (slug implied, `customHosts` route data, `hnid`, `host.json`) and terminates their TLS behind `KN_EDGE_TLS_PORT`; kn-identity's custom-host redirect URIs, origins, refresh cookie, `host_node` branding and pick; kn-shell's custom-host mode; kn-notify's per-node From address; the `domains` compose overlay (Pebble, DNS stand-in); cases in `acceptance/org-tree/` |
| 11 | **Node quotas, rate shares and metering**. Per-node counters rolled up the tree (p2/06); a node's share of the tenant's budgets (p2/18); usage per node; kn-billing plans sold to nodes (`node-entitlements`, extending p4/13; its module PR is in kn-billing's repo). | kn-core, kn-edge, kn-billing | `core.tenancy.org-node-quotas`, `billing.org-node-plans` | 05, 06, 07, 08 | 🔵 kn-dev side implemented, in review: [`11-node-quotas-and-metering.md`](11-node-quotas-and-metering.md) (spec #1046; §5 Q1–Q5 decided as recommended; R34 member quotas tenant-wide, Craig 2026-12-13). kn-billing's part (R40–R48) follows in its repo on kn-sdk-rust `v0.47.0`, after spec p5/01's amendment C22–C28 is built (its node routes read the module's own rows through `RouteCall::principal()`, Craig 2026-12-13) |
| 12 | **Node lifecycle** (security). A provisioning API and flow tools: create a node from a template, with bundle seed records placed at the node (p2/36). Suspend a subtree. Offboard: export the subtree, then purge it with a tombstone. | kn-core, kn-protocol, kn-files, kn-identity | `core.tenancy.org-node-lifecycle` | 05, 06, 07 | 🟡 Spec reviewed: [`12-node-lifecycle.md`](12-node-lifecycle.md) (#1049; §5 Q1–Q6 decided as recommended, 2026-12-13: offboarding is root-only behind `OFFBOARD_ORG_NODES`, users only the subtree held are anonymized, a 24 h purge grace period, the export kept 30 days after the purge, no record history in the export, tombstones keep the `externalKey` and type but no names). Templates are config (`org-node-templates`); a provision is one transaction; a suspension ends the subtree's work at once; an offboarding freezes the subtree (a column and a trigger), builds an export only its requester fetches in a signed-in session, and purges after the export's digest is confirmed and a grace period passes, leaving tombstones. |
| 13 | **Provider console** (security). A tree browser; usage and health per node; assignment management; the org switcher in kn-shell and kn-apple. | kn-shell, kn-ui-core, kn-apple; kn-core and kn-protocol (G1–G5), kn-sdk-web, kn-cli | `shell.org-console` | 05, 07, 11, 12 | 🟡 Spec reviewed: [`13-provider-console.md`](13-provider-console.md) (§5 Q1–Q5 decided as recommended, 2026-12-13: the console is 07's setup category on the web, health is status, offboarding and caps, provisioning yes and offboarding no in the console, Apple switches in place, a bounded switcher and `kn auth switch`). It found six gaps 05 and 07 leave the node-admin area with (setup views, hierarchies and definitions at a node, a tree rooted at the binding node, child counts, profile choices) and closes them with data, a rule on 07's `ui-routes.nodeAdmin`, two generic client capabilities and one `subtree-admin` operation, `GET /api/org-nodes/_aggregate`; reviewer bot: 2 blockers, 13 should-fix, 13 nits, all answered; cases in `acceptance/org-tree/` |
| 14 | **The gate**. `acceptance/org-tree/`, `acceptance/gate/p9.yaml`, `reports/org-tree-isolation.md` (→ The gate). | kn-dev | — | all | 🟡 Spec reviewed: [`14-gate.md`](14-gate.md) (§5 Q1–Q5 decided as recommended, 2026-12-13: the Phase 5 pair re-passes on the Phase 9 platform, Phase 6's run budget, kn-billing's node plans in the exit, a fresh report with every release, a public repo report with a "Not claimed" section; the reviewer bot's 4 blockers, 18 should-fix and 13 nits answered in its §9). One ungrouped list that must select every `@p9-*` case of every suite (`wholePhase`); the README's tree built by the gate's own cases (an isolation matrix over seven vantages, module events and calls, one adversary's 15 escalation attempts, sessions across two subtrees), closing the gaps the 319 slice cases leave (documents, module deliveries and routes, delegated node administration, a forged `Kn-Assertion`, cousins and grandchildren); `reports/org-tree-isolation.md` generated by `inventory/gen/isolation.py` from a reviewed claims catalog and the run's evidence |

## Order and waves

| Wave | Slices | Can start when |
|---|---|---|
| 0 | 00 | now; its numbers decide design call 1 |
| 1 | 01 | 00 says closure table (or names the fallback) |
| 2 | 02 + 03 | 01 is built. They are one pair: neither is useful without the other, so build them in step. They may be one PR if the extractor finds them inseparable. |
| 3 | 04 | 03 is built |
| 4 | 05, 06, 07 | 04 is built. Until all three are built, no non-root assignment may hold real data: org members are trusted with nothing before the surfaces they can reach are scoped. |
| 5 | 08, 10, 11, 12 | their row in the table |
| 6 | 09, 13 | 07 and 08 (09); 07 and 11 (13) |
| last | 14 | every slice is built |

## Definition of done (every slice)

Phase 5's (→ [`../p5/README.md`](../p5/README.md#definition-of-done-every-slice)) applies. Phase 9
adds:

- **Every rule that grants reach has its negative case.** For each surface the slice touches,
  black-box cases show that a sibling subtree sees nothing and that a descendant does not see its
  ancestor's records (unless `treeReads: down-and-up` says so).
- **Every new tenant table is tree-scoped or says why not.** A new table either carries the
  `org_node_reach` policy or is listed, with its reason, in the catalog check's allow-list
  (`kn_db::testing::check_catalog`).
- **Every new operation carries `x-kn-tree`** from slice 04 on.
- **Black-box cases** go in a new suite, `acceptance/org-tree/`, tagged `forSlice('p9/NN')`, so
  the Phase 1–8 gate lists ignore them.
- **Security paths.** Each slice's PR adds the files it makes sensitive to
  `.github/security-paths.yaml` (CLAUDE.md rule 10). New crates and modules of the tree in kn-core
  belong there in full.

## Design calls made by this plan

The slice specs inherit these. An extractor who finds one wrong changes it in its spec, with the
reason.

1. **Closure table, stable record keys.** Each record stores only `org_node_id`. Ancestry lives
   in `org_node_closure(tenant_id, ancestor, descendant, depth)`, which is kept by the node
   write's own transaction. A node move rewrites closure rows, never records. Slice 00 confirms
   the cost; its fallback was an `ltree` path on records. Slice 00's result (2026-12-12):
   correct under moves and PgBouncer; 98 of 107 timing cells pass with `tenant_isolation` as one
   init plan (C6), `WITH CHECK` a point probe (C7), unnamed collection statements (C8), no app
   predicate on by-id statements (C9) and a root role the reach policy is not `TO` (C10, allowed by
   Craig on 2026-12-12). A non-root reach holding most of a tenant misses; Craig accepted that as a
   stated cost on 2026-12-12, so the closure table stands and the `ltree` fallback is not built.
2. **A second RLS layer in Postgres.**
   - kn-db's `TenantTx` gains a required node scope. `begin_tenant` sets `app.current_org_node`
     in the same `set_config` message as `app.current_tenant_id`, and there is no constructor
     without a node.
   - Every tree-scoped table gets a second policy, `org_node_reach` (USING and WITH CHECK): the
     row's node is a descendant of the active node, by an indexed semi-join on the closure table.
   - Root takes a role, not a fast path (slice 00's C10, allowed by Craig on 2026-12-12): the
     reach policy is `TO` the app role, and when the bound node is the tenant's root, the same
     binding message adds `SET LOCAL ROLE` to a root role that has the app role's grants, no
     `BYPASSRLS`, and only write-only reach checks. kn-db picks the role from the node alone, in
     one function. This is the second closed exception to CLAUDE.md rule 4 beside the DDL
     session; the slice that builds it (03) amends rule 4 in its PR.
   - There is no "all nodes" bypass. Tenant-wide reach is a root assignment, held and audited like
     any other assignment. Departure (spec 03 R38): a transaction with no verified caller (jobs,
     consumers, outbox and migrate steps, internal routes that act for no user, flow runs, the
     guest routes) binds the root with a labelled `NodeBinding::root`, each label listed with its
     reason in its service's scan test. A path with no caller has no node to bind; slice 06 gives
     jobs, flows and consumers a node and shrinks the list.
   - `PlatformTx` and the per-tenant loops are unchanged (CLAUDE.md rule 4).
3. **Defense in depth.**
   - `read_scope` (`kn-core/crates/core-authz/src/read_scope.rs`) adds the same reach condition
     to `ReadScope.rows`. It composes with owner scope and field security by intersection.
   - The reach stays a row condition, not a Cedar `OrgNode` entity (spec 03 C4): the profile is
     already the assignment's, so Cedar decides per node, and the closure moves with every node
     move. The intersection with the profile's grants holds by `read_scope` (spec 03 R20).
   - Repository tests run with RLS off (`predicate_only_tx`) as they do today, so the app-level
     predicate alone must also hold.
4. **The profile comes from the assignment.**
   - The token's `profile_id` is the active assignment's profile.
   - `users.profileId` becomes the root assignment's profile, and its data moves in the same PR
     (nothing is in production, so there is no expand/contract).
   - `userType` stays on the user and is orthogonal to the tree: a `PORTAL` user can hold
     assignments too.
5. **Every collection is tree-scoped unless marked shared (fail closed).**
   - `treeScope: node` is the default. `tenant` marks shared reference data: readable by every
     node under the profile's grants, written only from root.
   - Existing records sit at the root, so a collection the provider forgets to mark stays visible
     only at root. It never becomes visible to every node.
   - `treeReads: down` is the default. `down-and-up` lets descendants read an ancestor's records
     read-only, for example a reseller's price list for its customers.
   - A unique key has a scope (spec 03 R31): `node`, the default (§5 Q1, decided), or `tenant`,
     opted in per key.
   - `root-write` (spec 05 R26) is a system collection's: every node reads it under the profile's
     grants, only root writes its shared rows (`list-views`: the provider's shared views).
6. **Placement rules in the write pipeline.**
   - A create is stamped with the active node, unless the caller places it at a node within their
     reach.
   - Moving a record between nodes needs both nodes within reach.
   - A record may reference only records that every node able to read it can read (spec 03 R28,
     C21). A target outside the writer's reach reads as "not found"; one the writer reads but the
     record's readers may not is `referenceNotInReach`.
   - A node move needs the old and the new parent within reach. Records keep their node.
7. **Fail closed across the API.** Every kn-protocol operation carries `x-kn-tree`
   (`{scope, until?}`, spec p9/04 C1–C3), with one of five scopes:
   - `reach`: scoped by the active node;
   - `self`: the caller's own rows (`/api/me/**`, its own tokens and push devices);
   - `subtree-admin`: slice 07's operations;
   - `root-only`: config, modules, the vault, setup, and platform-facing admin;
   - `public`: no credential is verified (sign-in, JWKS, public pages).
   `until` names the pending slice that opens a `root-only` operation. A `reach` tag is allowed
   only for an owner in `enforcingOwners` (core today; kn-files at 06, kn-identity at 07).

   The JSON:API lint refuses an untagged operation, as spec p8/04's `x-kn-agent` guard does. Core
   refuses a non-root caller on `root-only` before any handler runs. The edge and core read one
   generated table, `kn-protocol/generated/tree-operations.json`.
8. **One authN boundary.**
   - One issuer per tenant. Sign-in authenticates the user once, then picks the assignment: the
     last one used, or the picker when there is more than one.
   - Access tokens carry `org_node` and `org_assignment`, and the edge's `Kn-Assertion` carries
     `nid`.
   - A switch is the refresh grant plus the parameter `org_assignment`, from first-party clients,
     on the same session: it rebinds the grant and revokes its old access tokens (spec p9/02 R19,
     C9; Craig, 2026-12-12, replacing an RFC 8693 exchange, which would let a leaked access token
     buy the grant's next refresh token).
   - Removing or suspending an assignment, or suspending a node, revokes the affected tokens
     through `KN_REVOCATIONS` (spec p2/01).
   - A module's service principal holds a root assignment. A delegated call carries the user's
     active node, so the meet (spec p5/01) never reaches beyond the user.
9. **Delegated administration is bounded by a ceiling.**
   - A node admin manages child nodes, users and assignments strictly inside their reach, never at
     or above their own node.
   - They may assign only the profiles in their own profile's `assignableProfiles` list, so no one
     can grant more than they were trusted to grant.
   - They see only users who hold an assignment inside their reach.
   - This does the job of today's delegated admin scopes (`core.authz.delegated-admin`).
10. **Settings inherit down the tree.**
    - Resolution order: platform → tier → tenant → root … active node → profile → user (spec p1/04
      gains the node chain).
    - Themes, `ui-messages`, the home route, the mail from-name, sign-in methods, password and MFA
      policy, quota limits and rate-limit shares can each be set per node, and descendants inherit
      them.
    - A switch to an assignment under a stricter sign-in policy steps the user up.
11. **Everything carries the node.**
    - Event envelopes and outbox rows: `orgNodeId`.
    - Realtime checks each event against the socket's reach.
    - Search reads the record's node from the live record (spec 05 C1: `search_document` has no
      node column, so a move needs no reindex); kn-files attachments inherit the record's node.
    - Flows run at their trigger's node. A scheduled flow runs at root or, by its definition, "for
      each node of type X". `runAs` cannot leave the definer's reach.
    - The audit log, spans (`kn.org_node.id`) and usage counters carry the node.
12. **Roll-up reporting needs no new mechanism.** An ancestor's reach is its subtree, so its
    `_aggregate`, metrics and exports already cover its customers. Cross-node reporting is just
    reporting from a higher node.
13. **Generic only** (CLAUDE.md rule 0). Node types, profiles, ceilings and settings are the
    provider's data. No provider's tree, type name or customer appears in any repo.

## Rows moved in

| Row | From | Why |
|---|---|---|
| `core.tenancy.custom-domains`, `edge.custom-domain-routing` | `later`, phase 8 | A provider's customer gets the product on its own domain. Slice 10 builds both rows for nodes, and a tenant-level domain is the root node's. |

`core.authz.delegated-admin` stays `later`: slice 07 does its job through the tree (design call 9).
`core.authz.groups` and `core.authz.record-shares` stay `later`: an assignment is the grouping
Phase 9 needs.

## Not in Phase 9

| Item | Why |
|---|---|
| A dedicated child tenant per customer | Craig's model keeps one tenant as the boundary. Sandbox-style provisioning (spec p6/03) stays sandbox-only. A provider with a customer who needs a physical silo can still buy a second tenant. |
| Customer lockbox (an ancestor reads a sealed node only through an approved, time-boxed, audited grant) | Q2: decided not in Phase 9 (→ Decisions). |
| SCIM per node | It waits for SCIM itself (spec p6 → Q2). |
| A database per node | Spec p8/01 is per tenant. |
| Cross-tenant trees (a node in another tenant) | The tenant is the boundary. |

## The gate

Slice 14 reuses the phase-generalized runner (specs p2/39 to p5/23):

- **The gate list** `acceptance/gate/p9.yaml`, with `env: { KN_PHASE: "9" }`. It holds
  `acceptance/org-tree/` and every Phase 9 case in other suites. It does not repeat Phases 1–8.
- **The fixture tree:** root → reseller A → {A1, A2 → A2-dept}, reseller B → {B1}, with users
  holding assignments at several levels, one user holding assignments in both A1 and B1, and a
  node admin at A.
- **What the gate checks:**
  - **Isolation, on every surface:** records, `include`, `_aggregate`, metrics, search, realtime,
    files, flows, jobs, approvals, exports, events delivered to a module, kn-mcp tools and the
    audit log. A sibling sees nothing, and an ancestor sees its whole subtree.
  - **Escalation attempts:** assigning a profile above the ceiling, assigning at or above one's
    own node, moving a node out of reach, placing a record out of reach, referencing an
    out-of-reach record.
  - **Sessions:** a switch, revocation after an assignment is removed, and a suspended subtree.
- **Exit:** the list passes twice in a row on both topologies. The run writes
  `reports/p9-gate.json` and generates `reports/org-tree-isolation.md`. That report is the
  provider's evidence for its own customers: what is isolated, how (RLS, scope and lint), and the
  run that proved it.

## Questions for Craig

Product calls only, each with a recommendation. All three were decided as recommended on 2026-12-11
(→ Decisions).

- **Q1. Naming.** ✅ Decided as recommended. "Tenant" stays reserved for the Kelta tenant. *Recommendation:* "org tree",
  "org node" and "assignment" in the API and the docs. The provider labels its own levels through
  node types ("Reseller", "Customer").
- **Q2. Customer lockbox in v1?** ✅ Decided as recommended. Provider staff with a root assignment can read every customer's
  data, as a SaaS operator can today. Some of a provider's customers may contractually need the
  provider locked out unless they approve. *Recommendation:* not in Phase 9. Ancestor reads are
  audited from slice 06 on. A lockbox is a later slice on that audit, built when a provider asks.
- **Q3. May a node admin add an email that already has a user elsewhere in the tenant?** ✅ Decided
  as recommended.
  *Recommendation:* yes. It creates only an assignment. The person keeps one sign-in (Craig's one
  authN boundary). The admin learns nothing about where or what the user's other assignments
  are, and the invite answer is the same either way. It can learn one bit, that the person also
  works outside its subtree, because it acts on a person's account only when it owns every one of
  their assignments (slice 07 §5 Q6, Craig, 2026-12-13).

## Decisions

- **2026-12-11 (Craig):**
  - The Kelta tenant is the security and authN boundary.
  - Inside it is an arbitrary tree. Users are assigned to one or many nodes, each assignment with
    its profile, and an assignment reaches its node and everything below it.
  - Many assignments per user, one active per session.
  - This is its own Phase 9 track.
- **2026-12-11 (Craig: "accept all three recommendations"):**
  - Q1: the API and the docs say "org tree", "org node" and "assignment". The provider names its
    own levels through node types.
  - Q2: no customer lockbox in Phase 9. Ancestor reads are audited from slice 06. A lockbox is a
    later slice, built when a provider asks for it.
  - Q3: a node admin may add an email that already has a user in the tenant. That only creates an
    assignment, and the admin learns nothing about where or what the user's other assignments
    are (amended by slice 07 §5 Q6, 2026-12-13: it can learn that they exist).
