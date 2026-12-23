# P9.08 — Node settings and branding

> **Status:** ✅ Built (2026-12-13; kn-core migration 0134, kn-notify 0011, kn-sdk-rust 0.46.0). Spec reviewed (2026-12-13). Craig decided §5 Q1–Q4 as recommended ("accept all
> seven", 2026-12-13, with p9/03's Q1–Q3). The reviewer bot reviewed it at `131177c5d` (1 blocker,
> 13 should fix, 14 nits); every finding is answered (§9).
> **Security slice:** it changes what kn-identity's pages and kn-notify's mail show, the settings
> write path and core's internal sign-in and template routes. All are security paths
> (CLAUDE.md rule 10; §8 lists them and the new ones). The README's row did not mark it; the
> reviewer bot reviews this spec (§9).
> **Repos:** kn-sdk-rust (`kn-settings`), kn-core, kn-identity, kn-notify, kn-protocol, kn-shell;
> tests in kn-dev `acceptance/org-tree/` · **Extractor session:** the session that adds this file
> · **Implementer session:** a different session (CLAUDE.md → Spec workflow). It can start now:
> slice 02 ([#1032](https://github.com/kelta-io/kn-dev/pull/1032)), the only dependency, is built.
> **Reference:** none for the tree ([`README.md`](README.md)). Today's Kelta has one brand per
> tenant (`branding.logoUrl`, `branding.applicationName` in its bootstrap config, read by
> `kelta-ui/app/src/pages/LoginPage/LoginPage.tsx`). It was read only for that job: a user sees
> their organization's name and logo before and after signing in. Kelta Next already brands per
> tenant: themes (spec p2/23), identity pages and mail (spec p5/02 C8, C9, C16, C17), and the
> mail From name `notify.from.name` (spec p2/07). This slice adds the node.
> **Extended by** [p9/09](09-customer-identity.md): R24, C15: a definition's `combine` member folds the node values along the path (sign-in policy only tightens); R20: the discovery node, never the `kn_org_node` hint, chooses a page's node-bound methods (R14 here).

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach.
"Slice 01" and "slice 02" are [`01-org-tree-model.md`](01-org-tree-model.md) and
[`02-assignments-and-tokens.md`](02-assignments-and-tokens.md); their rules are "01 R<n>" and
"02 R<n>". The **node path** of a node is the node and its ancestors below the root, nearest first
(01's closure, `depth` ascending, the root left out). The root's path is empty. A **node value** is
a setting value at scope `org-node`.

## 1. Scope

Inventory row: `core.tenancy.org-node-settings` (turns green when this slice is built).

A provider brands each customer's node, and the brand is inherited down the tree. This slice
builds:

- the settings scope **`org-node`**, resolved between `profile` and `tenant`, through the
  active node's path. The root has no node values: its values are the tenant's.
- per node: the theme (`ui.theme.active`), a **message set** of `ui-messages` (`ui.messages.set`),
  the home route (`ui.home.route`), the brand name (`ui.brand.name`) and the mail From name
  (`notify.from.name`);
- everything a signed-in caller loads resolved at the caller's active node: `/api/me/settings`,
  the manifest's theme and home, `/api/ui/messages`;
- kn-identity's pages branded by a node: the picked assignment's node, or before a pick the node
  the request names in `kn_org_node`. kn-shell sends that parameter for the node it last ran at;
- identity mail and kn-notify messages carrying a node: the brand and the From name at that node.

It confines no data and grants no reach. A node value is read only by callers bound at or below
its node, and is written only from a root binding (→ R6). Black-box cases go in
`acceptance/org-tree/`, every case `forSlice('p9/08')`. They move no gate list (Phase 9's gate is
slice 14).

### What this slice assumes about slice 03

Slice 03 (data-plane enforcement) is being specified in parallel. This spec depends on none of its
details, only on these four points. If slice 03 decides otherwise, the slice built second adapts.

- **A1.** `setting_value`, `ui_theme`, `ui_message` and `ui_route` stay readable whole from any
  binding: slice 03's draft makes system collections `treeScope: root`, readable through its RLS
  exceptions (its R12, R13), and core reads them only for its own resolution. Core's settings
  snapshot is per tenant and shared by every binding, so it must see every row.
- **A2.** A bound caller can read its own node path. If slice 03 puts `org_node_reach` on
  `org_node` or `org_node_closure`, which would hide a node's ancestors from it, the path read
  (C4) runs where 02 R26 reads the assignment, before the reach applies.
- **A3.** Writes of `setting-values` (`/api/admin/setting-values`) are `root-only` under slice
  04's `x-kn-tree`. Writes of `ui-themes` and `ui-messages` are record operations (`reach`),
  refused at a node by their collections' `treeScope: root` (03 R13, R36).
- **A4.** Core's internal routes that take an explicit node (R14, R18, R21) read in a tenant
  transaction that sees the whole tree, as platform infrastructure acting for one tenant, the way
  they read today.

## 2. Behavior

Phase 9 has no reference, so "Reference" names where each rule comes from: the README's design
calls (DC), slices 01 and 02, or the Kelta Next spec whose job it extends.

### The `org-node` scope

| # | Rule | Reference |
|---|---|---|
| R1 | **Resolution order** is user → profile → org-node → tenant → tier → platform → default (spec p1/04 → Resolution contract, with the node step added). At the org-node step the resolver walks the context's node path, nearest first, and the first node that has a value wins, with source `{scope: "org-node", scopeId: <node id>}`. A context without a node path (a root binding, a module's principal, a platform job) skips the step, so everything resolves as it does today. A definition takes part only when its `allowedScopes` lists `org-node`. A value still replaces the whole value below it (spec p1/04 C2). | DC 10 |
| R2 | **The root has no node values.** The root node's id is the tenant's (01 C2), and its values are the tenant values. A write at scope `org-node` naming the root answers `400` `orgNodeIsRoot` at `/data/relationships/orgNodeId`. | README → "With one node, everything behaves as today" |
| R3 | **A node value is a `setting-values` row** with `scope` `org-node` and the to-one relationship `orgNodeId` (`org-nodes`), required for that scope and refused for any other (`400 INVALID_PAYLOAD` at `/data/relationships/orgNodeId`, as `profileId` is). The node must be a node of the caller's tenant: otherwise `400` `enum` at the same pointer, as an unknown profile answers. A key whose `allowedScopes` lacks `org-node` answers `400 SCOPE_NOT_ALLOWED`. One value per `(key, node)`: a second answers today's `409 CONFLICT` with `meta.id`. `orgNodeId` is immutable. Every other write check of spec p1/04 runs unchanged, in order (the schema, `settings.value-max-bytes`, `x-kn-check`). A reference a node value holds (`x-kn-ref`, as `ui.theme.active` and `ui.home.route` do) is checked on write and guards its target like a tenant value's: deleting a `ui-themes` or `ui-routes` row a node value names answers `409 IN_USE`, `meta.dependants` `{type: "setting-values", key: <id>, path: "/value"}`, from a probe of the node rows in the target's delete guard (C14). | spec p1/04 → Value contract, p2/40 D6, p2/08 G2 |
| R4 | **Node values follow the node.** A node move changes which values its subtree inherits, at the next request: nothing is copied or rewritten (01 R11). A node that has node values cannot be deleted: `409 IN_USE` (spec p2/08 G2), `meta.dependants` `{type: "setting-values", key: <id>, path: "/orgNodeId"}`, from an `org-nodes` delete guard after 01 R13's and 02 R6's, as assignments and records hold a node. The foreign key `setting_value (tenant_id, org_node_id) → org_node` (`RESTRICT`) backs it. Slice 12's offboarding purges a subtree's values with its nodes. | 01 R11, R13; 02 R6 |
| R5 | **Reading values.** `GET /api/admin/setting-values` lists node values with their `orgNodeId` and takes `filter[orgNodeId]`. `GET /api/admin/settings/{key}` takes `?orgNodeId=` (with or without `?profileId=`) and answers the effective value at that node: its `chain` lists one `org-node` entry per node of the path, nearest first, each with its `scopeId` and `set`, between `profile` and `tenant`. `?orgNodeId=` naming the root shows no `org-node` entry; naming no node of the tenant answers `400 INVALID_QUERY` with `source.parameter` `orgNodeId`, as an unknown `?profileId=` does (`core-settings` `api.rs`). | spec p1/04 → Read and write API contract |
| R6 | **Who writes and reads.** A node value needs the definition's `writePermission` (and the platform-admin grant when `protected`), as a tenant value does, and a root binding: a caller bound below the root cannot write one (02 R28 until slice 04, then `root-only`, A3). From slice 07 a node admin may also write their own node's and its subtree's values, only for definitions marked `nodeAdminEditable` (§5 Q2, decided); slice 07 adds the marker and that check (built: 07 R28–R30, the five `setting-values` operations tagged `subtree-admin`). Reads of the rows need `VIEW_SETUP`, as today. A caller resolves only the node values of its own path: no route resolves another node's values for a caller bound elsewhere. | DC 7, spec p1/04 |
| R7 | **Node values are not in the config tree.** Nodes are data (01 C4), and a node id means nothing in another tenant, so exports, plans, bundles, the config graph and `metadata-contract` round trips leave node values out, as they leave out user values (spec p2/23). The mechanism is a collection attribute beside `personalField`: `nodeField` (`setting-values` declares `orgNodeId`). The config store's shared reads (`store::list_shared`), the graph and the tree skip a row whose `nodeField` is set, exactly as they skip a personal row, so two nodes' values of one key are two rows and never one tree item (C14). Their history (`_history`, `_diff`, `_revert`) works as for any `setting-values` row. | 01 C4, spec p2/08 → Tree membership |
| R8 | **Cache.** Node values join the tenant snapshot beside tenant and profile values, keyed by `(node, key)`. A node value write drops the tenant's snapshot through its `ConfigChanged`, as every `setting-values` write does (rule 3). The node path is never cached: it is read per request (C4), so a move applies at once. The snapshot grows by at most `quota.max-org-nodes` × the keys that allow `org-node` (five in this slice), each at most `settings.value-max-bytes`. | spec p1/04 → Cache and invalidation contract |

### What each node can set

| Key | Schema, default | Scopes | Exposure | Read by |
|---|---|---|---|---|
| `ui.theme.active` | unchanged: a `ui-themes` name or `null` | tenant, **org-node**, profile | client | the manifest (R10), identity pages (R14), mail (R18) |
| `ui.messages.set` (new) | `null` or a set name, `^[a-z][a-z0-9-]*$`, ≤ 100 | tenant, org-node | client | `/api/ui/messages` (R11), identity pages (R14) |
| `ui.home.route` (new) | `null` or a `ui-routes` name: `x-kn-ref` by key, `onDelete: restrict` (guarded for node values by R3) | tenant, org-node, profile | client | the manifest's `home` (R12) |
| `ui.brand.name` (new) | `null` or a string, 1–100, no control or format characters (`\p{Cc}`, `\p{Cf}`: no bidi overrides) | tenant, org-node | client | identity pages (R14), the shell's brand (R13), mail (R18) |
| `notify.from.name` | unchanged: ≤ 100, no CR or LF | platform, tenant, **org-node** | admin | kn-notify (R19) |

| # | Rule | Reference |
|---|---|---|
| R9 | **The keys above take the `org-node` scope**, in core's and kn-notify's packaged definitions: data, not code. Any other definition gains it the same way, in the slice that needs it (slices 09 and 11 for sign-in policy and quotas). Every new key's `null` means "as today": no message set, today's home rule, the tenant's name. | rule 1 |

### Signed-in callers

| # | Rule | Reference |
|---|---|---|
| R10 | **The caller's context carries its node path.** Every settings read core makes for a caller, `GET /api/me/settings` and `/{key}` included, resolves with the caller's profile, its user values where they apply today, and the node path of its bound node (`nid`, 02 R26). The manifest's `theme` is the effective `ui.theme.active` at that context. On `/api/me/**`, a value from a node reports `source` `{scope: "org-node"}` without `scopeId`, so a caller never learns an ancestor's id. `GET /api/me/settings/{key}` reads only the caller's own values and is tagged `self` by slice p9/04 (in the tree table already), so a non-root binding reaches `/{key}` as it reaches the list. | DC 10, 02 R28 |
| R11 | **Message sets.** A `ui-messages` row gains the optional attribute `messageSet` (null: the base catalog; else `^[a-z][a-z0-9-]*$`, ≤ 100), part of its natural key (`key`, `locale`, `messageSet`). A set row may carry any key the base catalog has, at any locale, or a key the tenant may create (`tenant.`, `label.`), under today's `ui-message-rules` (placeholders kept, the `identity` area for kn-identity only). Resolution: for each key, the most specific locale of the caller's effective `ui.messages.set` that has a row, else the base catalog's as today. A set that has no rows is no set. `GET /api/ui/messages` and the manifest's `messagesVersion` and label overlay use the caller's set. **Every reader of `ui_message` names the set it reads**: a base read adds `message_set IS NULL`, a set read `message_set = $set`. The readers are `core-authz` `ui_messages.rs` (`ROWS`), `core-authz` `internal/sign_in.rs` (`message_rows`), `kn-core` `config_git.rs` (`message`) and `metric_definitions.rs` (through the query engine), and the PR's scan test lists them, so a set's copy never reaches a caller outside its nodes. The unique index keeps today's name and `lower(locale)`: `ui_message_tenant_id_key_locale_message_set_key` on `(tenant_id, key, lower(locale), message_set) NULLS NOT DISTINCT`. `messageSet` joins `ui-messages`' `naturalKey` and `immutableFields`. | spec p2/41 → Copy |
| R12 | **The home route** (which links open it: p8/35 R2, R3). The manifest's `home` is the caller's effective `ui.home.route` when that route has no path parameters and is visible, enabled and openable for the caller; else today's rule (`core.app` for `INTERNAL`, `core.portal` for `PORTAL`, spec p5/10 C15). So a node can send its portal users and its internal users to one route, and a route a caller cannot open never strands them. | spec p5/10 C15 |
| R13 | **The shell brands with the node.** kn-shell's `Brand` uses the effective `ui.brand.name` from `/api/me/settings` for the logo's `alt` and the name shown without a logo, else the workspace name, as today. After every boot it stores the bound node in `localStorage` `kelta_org_node:<slug>`: the node's id for a non-root binding, nothing for a root binding. Every authorization request the shell starts (sign-in, re-authentication, `prompt=select_account`) sends `kn_org_node` with the stored id when there is one. A switch reboots (02 C16), which loads everything at the new node and rewrites the stored node and the first-paint theme (`kelta_theme:<slug>`). Sign-out keeps the stored node (C9). | spec p2/23 → Shell, 02 C16 |

### Identity pages

| # | Rule | Reference |
|---|---|---|
| R14 | **Sign-in data at a node.** Core's `GET /internal/identity/sign-in/{tenantId}` takes an optional `orgNode`. With a node of the tenant, the answer's theme is the effective `ui.theme.active`, its copy follows the effective `ui.messages.set` (R11, the `identity` area), and its new `brandName` is the effective `ui.brand.name`, each resolved at the tenant and that node's path only: never a profile or user value, since no one is signed in (spec p5/02 C16). The answer names the node it used, `orgNodeId`, or `null` for the root. An `orgNode` that names no node of the tenant answers the root's data, never an error, so the route says nothing about which ids exist. The methods offered are the tenant's, at any node (slice 09 owns per-node methods). kn-identity sends `orgNode` only for a non-root node, and core deploys before kn-identity: an older core answers an unknown parameter `400`, which the sign-in form shows as its `503`. | spec p5/02 C7, C16 |
| R15 | **Which node brands a page.** kn-identity brands each tenant page by one node, chosen in one function (`pages::branding_node`), in this order: (a) the assignment the authorization picked, once 02 R11 has picked one: the consent and MFA steps after the pick; (b) the `kn_org_node` of the authorization request, kept on its pending state, for the sign-in form, the picker and every page of that request; (c) the `kn_org_node` query parameter of a page outside an authorization: the forgot-password, magic-link, claim and verify-email pages, which the links identity mails carry (R17); (d) the root. `kn_org_node` must be a UUID: any other value is ignored, as an unknown parameter is. It is unsigned and changes only how the page looks (R16; §5 Q3, decided). Slice 10 adds the host's default node between (b) and (c); slice 09 reads the same function for home-realm discovery. | DC 8, 02 R11 |
| R16 | **A branding node changes only what a page shows.** It never picks or preselects an assignment, never changes which methods are offered or how a credential is checked, and never appears in a token, a grant, a code or the audit log. Every page is rendered from the node's data as R14 answers it: the theme's colors only as validated `#rrggbb` custom properties in the hashed `kn-theme` style element, the logo only from `edge.image-origins` and listed in the page's `img-src`, the brand name and the copy through the templates' autoescaping, as today (spec p5/02 C8). The page's `<title>`, the logo's `alt`, the name shown without a logo and every `{tenant}` placeholder of the copy (`pages/copy.rs`) use `brandName`, else the tenant's name. A failed read falls back as today: the sign-in form and its post `503`, other pages the built-in look. | spec p5/02 C7, C8 |

### Mail

| # | Rule | Reference |
|---|---|---|
| R17 | **Identity mail carries the recipient's node.** When kn-identity queues a mail to a user (spec p4/07), it records the node of the user's default assignment, by 02 R15's default rule: the live assignment used last, else the only live one, else the live one created first; the root for a user with none. It reads the rows core's user lookup answers (`user-lookup.v1`'s `assignments`, which carry `lastUsedAt` and `createdAt` since 02) with core's own reader, `core_identity_data::assignments::live_of`, in the queueing transaction under the user lock, as the delivery fences already read `security` and `signin`, so no remote call runs beneath the lock; it picks with the same function as R15's default pick (`assignments::default_pick`). The intent's `org_node_id` is set at queueing and frozen by `immutable_delivery_identity`, so a retry never changes it. It passes the node to kn-notify as the port input `orgNode` (R19), and every link in the mail that opens an identity page carries `kn_org_node=<node>` (R15 (c)), unless the node is the root. A page's branding node never decides a mail's: the mail follows the recipient, not the page that asked for it (C8). **One exception, decided (Craig, 2026-12-13):** an org node invitation's mail (07 R22) is branded at the invited node, the invitation's `orgNodeId` that core's internal invitation read answers, frozen with the intent the same way; an invitation to the root brands nothing. The invited node comes from core's verified invitation row, never from a page. | 02 R15; 07 R22 |
| R18 | **The brand at a node.** Core's `GET /internal/message-templates/{tenantId}/{key}` takes an optional `orgNode`, resolved as R14's: `brand.logoUrl` and `brand.primaryColor` come from the effective `ui.theme.active` at that node, and `brand` gains `name`, the effective `ui.brand.name` (`null` when unset). kn-notify re-checks them as today (spec p5/02 C17) and adds `tenant.brand.name` to the render context. `tenant.name` stays the tenant's name; packaged templates that show a name use `tenant.brand.name` when it is set. | spec p5/02 C17 |
| R19 | **Each message has a node.** kn-notify stores `org_node_id` on the message. A send from the public API takes the caller's `nid`. A port call from kn-identity (`Kn-System-Call`) takes its input `orgNode`. The node is stored as given: R18 and R21 answer an unknown node as the root, so no check is needed at admission. Any other port caller sending `orgNode` is refused with the port's validation error at `/input/orgNode`, until slice 06 gives module calls their node. Without one, a message is the root's, as every message is today. | slice 06 |
| R20 | **The From name at the message's node.** kn-notify renders at admission with R18's brand at the message's node. At each delivery attempt it reads `notify.from.name` at that node: from its own settings view for the root, as today; for any other node from core's `GET /internal/settings/effective/{tenantId}` (R21), with the internal client's timeout. A failed read is a transient failure of that attempt, retried as a relay timeout is: a message never goes out under another node's name, except that a node deleted since admission reads as the root (R21). A per-message `fromName` (port v2) still wins. The From address is unchanged; a per-node address waits for slice 10 (§5 Q4, decided). | spec p2/07, p5/12 |
| R21 | **Effective values at a node, internally.** `GET /internal/settings/effective/{tenantId}?orgNode=<id>&key=<k>…` (1–20 keys, behind `KN_INTERNAL_TOKEN`, under core's request deadline) answers each key's effective value and source at the tenant and that node's path, no profile or user. It reads the database, never core's snapshot or registry, as `/internal/settings/layers` does (`DbLayers`, spec p1/04 §9 item 14): the tenant layer and the path in one `TenantTx`, so a reader woken by a `ConfigChanged` always sees the write. A key that is unknown or whose `allowedScopes` lacks `org-node` answers `400` (the layers endpoint serves those); an unknown node is answered as the root, with `orgNodeId: null`. It is the one internal reader of node values: kn-notify uses it here, and slice 09 may for sign-in policy. | spec p1/04 → Internal layers endpoint |

### Isolation

| # | Rule | Reference |
|---|---|---|
| R22 | **Tenant isolation.** Another tenant's node is unknown to every rule: `400` `enum` on a write (R3), `404` on a preview (R5), the root's data on R14, R18 and R21. Node values never cross tenants. | CLAUDE.md rule 4 |
| R23 | **Sibling isolation.** A caller bound in one subtree never resolves a sibling subtree's node values: not through `/api/me/settings`, the manifest, `/api/ui/messages`, nor any internal route (whose node comes from the request it serves, R15–R19, not from another caller). | README → Definition of done |

## 3. Deliberate changes

No reference: these are the extractor's design calls on top of the README's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`org-node` is a scope of the existing settings service**, not a second store. kn-settings' `Scope` and `RESOLUTION_ORDER`, its `View` (a `with_nodes(path)` builder beside `with_profile`), `Source`, `chain`, the `setting_value` scope check and unique index, the `setting-values` schema, core's write `Target` and the definition checks gain it; the two credential-reference checks (tenant alone, platform alone) stay as they are. The scope's wire name is `org-node` (an explicit `#[serde(rename = "org-node")]`: `rename_all = "lowercase"` would say `orgnode`). `allowedScopes` deserializes tolerantly: an unknown scope name is dropped (`#[serde(other)]`), so a process built before a scope existed still loads the layers that name it, during a rolling deploy and after. | yes | DC 10. One resolver for every process (spec p1/04): no copy of precedence in each consumer, and every future per-node knob (sign-in policy, quotas) is a definition change. |
| C2 | **The root's values are the tenant values** (R2). | yes | Two places for one value would disagree, and "everything behaves as today with one node" holds only if nothing changes for a root binding. |
| C3 | **Node, then profile, then user** (R1), as DC 10 orders them. | yes | A profile is who someone is, a node is where they are. A provider that wants one theme for its staff and a brand per customer sets the brand per node and no profile theme. Craig confirmed the order (§5 Q1, 2026-12-13). |
| C4 | **The node path is read per request, in the request's transaction, only where settings are resolved for the caller**: one indexed read of 01's closure by `descendant_id`, at most `quota.max-tree-depth` rows, at most once per request (a lazy `Caller::node_path`), by the routes that resolve settings for a caller (`/api/me/settings`, the manifest, `/api/ui/messages`, and any handler that reads a setting through the caller's view); none for a root binding. Core's settings `Principal` and kn-settings' context gain it. | no | A cached path would need invalidation on every move, and node moves are data writes, not `ConfigChanged` (rule 3). Other requests pay nothing, today's users never pay, and settings lookups stay in memory (spec p1/04 → Latency budget). |
| C5 | **Themes and copy are portable config; a node only points at them.** A node picks a `ui-themes` row and a message set by name; the rows themselves stay config, so they travel in exports, plans and bundles, and a provider reuses one theme across many customers. | yes | Rule 1 with the least new machinery: the theme half needed nothing new, and the copy half needs one attribute (R11). Node rows of copy or themes would tie config to data ids. |
| C6 | **One set per caller, no stacking.** A node's set replaces its parent's (R1's whole-value rule); a set row falls back to the base catalog per key. | yes | Two levels (base and set) cover the job; a stack of sets would need an order and a merge that settings never do (spec p1/04 C2). A child that wants its parent's overrides names the parent's set. |
| C7 | **`ui.brand.name`**, the name a node's users see, replaces the tenant's name on identity pages, in the shell's brand and in mail. | yes | Today's Kelta had `branding.applicationName`; Kelta Next dropped it because the tenant's name served (spec p2/23 §4). A provider's customer must not see the provider's tenant name on its own sign-in page. The node's `name` is the provider's label (it may be internal), so the shown name is a setting. |
| C8 | **Identity mail follows the recipient's default node** (R17), never the page that triggered it. | yes | The page's node comes from an untrusted parameter; a mail branded by it would let anyone send a user a reset mail in another customer's colors and name. The recipient's own assignment is the only node the mail can trust. |
| C9 | **The shell remembers the last node across sign-out** (R13). | yes | Most sign-ins follow an expiry or a sign-out on the same browser by the same customer's user; forgetting the node would show the provider's brand to them every time. The stored value is a node id: it reveals which customer last signed in on that browser, and grants nothing. |
| C10 | **`kn_org_node` is the node id, never the node's `externalKey` or name.** | yes | An `externalKey` is guessable, so a key-shaped hint would let anyone list a provider's customers and their brands by trying keys. A UUIDv7 is not guessable. Friendly URLs are slice 10's custom domains. |
| C11 | **An unknown node is the root, silently**, on every unauthenticated or internal path (R14, R15, R21). | yes | An error for an unknown id would be an oracle for which ids exist. The page then looks like the tenant's, which is what a stranger should see. |
| C12 | **The From name at a non-root node is read from core at each attempt** (R20, R21), not from kn-notify's own settings view. | no | kn-notify's view has no node paths, and caching paths there would need invalidation on moves (C4). Reading at each attempt keeps spec p2/07's rule that a changed name applies to the next retry. Root messages, every message today, are unchanged. |
| C13 | **Message templates are not per node.** A node changes a mail's brand (logo, color, name) and From name; the template text is the tenant's. | yes | The README's job is the brand and the sender. Templates can show `tenant.brand.name`; per-node template text waits for a provider who needs it (§4). |
| C14 | **`nodeField`, a per-row exclusion from config, beside `personalField`** (R3, R7). | no | Node values are `setting-values` rows, so the config store would otherwise fold every node's value of a key into one tree item (one natural key) and G2 would see one of them. A node id cannot join the natural key: `org-nodes` is data and has none. The attribute is generic: any later config collection with node rows declares it. |

### The shape

```sql
-- kn-core migration: setting_value gains the node scope (C1).
ALTER TABLE setting_value ADD COLUMN org_node_id uuid;
ALTER TABLE setting_value DROP CONSTRAINT setting_value_scope_check;          -- names per docs/schema.md
ALTER TABLE setting_value ADD CONSTRAINT setting_value_scope_check
    CHECK (scope IN ('tenant', 'org-node', 'profile', 'user'));
ALTER TABLE setting_value ADD CONSTRAINT setting_value_org_node_scope CHECK (
    (scope = 'org-node') = (org_node_id IS NOT NULL)                -- R3
    AND org_node_id IS DISTINCT FROM tenant_id                      -- R2: the root's id is the tenant's
);
ALTER TABLE setting_value ADD CONSTRAINT setting_value_org_node
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;  -- R4
-- The unique index becomes (tenant_id, scope, profile_id, user_id, org_node_id, key) NULLS NOT DISTINCT.
CREATE INDEX ix_setting_value_org_node ON setting_value (tenant_id, org_node_id) WHERE org_node_id IS NOT NULL;

-- ui_message gains the set (R11).
ALTER TABLE ui_message ADD COLUMN message_set text
    CHECK (message_set IS NULL OR message_set ~ '^[a-z][a-z0-9-]*$' AND length(message_set) <= 100);
-- Its unique index keeps its name and lower(locale):
--   ui_message_tenant_id_key_locale_message_set_key ON (tenant_id, key, lower(locale), message_set) NULLS NOT DISTINCT.
```

kn-notify's migration adds `org_node_id uuid` (nullable, no foreign key across services) to its
message table (R19). kn-identity's adds `org_node_id uuid` to `identity.delivery_intent` and to the
row `immutable_delivery_identity` freezes (R17).

The node path (C4):

```sql
SELECT ancestor_id FROM org_node_closure
WHERE tenant_id = $1 AND descendant_id = $2 AND ancestor_id <> $1   -- the root's id is the tenant's
ORDER BY depth;                                                     -- nearest first
```

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| Per-node sign-in methods, password and MFA policy, step-up on a switch | Customer-brought identity | slice 09 (it adds `org-node` to those definitions and reads R15's function) |
| A host that names the tenant and its default node; a node that preselects an assignment | Custom domains | slice 10 (it adds the host's node to R15) |
| A node admin writing their own node's or subtree's values | Delegated administration | slice 07, for definitions marked `nodeAdminEditable` (§5 Q2, decided) |
| Per-node quota limits and rate shares | Node quotas | slice 11 (it adds `org-node` to those definitions) |
| A node created from a template with its settings and message set | Node lifecycle | slice 12 |
| Node values in the config tree (exports, plans, bundles) | Nodes are data (R7) | slice 12's templates |
| Per-node mail template text | No job yet (C13) | a later slice, when a provider asks |
| A per-node From address | It needs a sender the relay accepts | slice 10 (its R34: through the tenant's own relay, which verifies its senders; §5 Q4, decided) |
| The provider console's branding editor | Console | slice 13; until then the generic settings editor and the theme editor (spec p2/23) serve |
| A live re-theme of open shells when a node value changes | Shells pick it up at their next manifest read, as for tenant values today (spec p2/23) | spec p2/33's live rebuild |
| A sign-out page branded by node | The shell's end-session redirect carries no node; the page says only that the user signed out | slice 10's host node |
| `ui.theme.mode`, `ui.density`, `ui.nav.menu` and other keys per node | No job in the README; adding the scope is a one-line definition change (R9) | the slice or tenant that needs it |

## 5. Open questions

For Craig: product calls only, each with a recommendation. All four are decided as recommended:
Craig, 2026-12-13, "accept all seven" (with p9/03's Q1–Q3).

- **Q1. Which wins when a profile and a node both set a value: the profile (DC 10's order) or the
  node?** ✅ Decided as recommended (Craig, 2026-12-13): user, then profile, then node, then tenant.
  *Recommendation:* the profile, as DC 10 orders it (R1, C3). A profile is a role across
  every customer ("Support agent"), a node is a customer. A role's setting, such as an agent's
  home route or menu, should hold at every customer, and a provider that wants customers' brands
  to show simply sets no profile theme. The alternative, node above profile, would let one
  customer's home route override every role's at that customer.
- **Q2. May a customer's own admin brand their own node?** ✅ Decided as recommended (Craig, 2026-12-13): only a root binding writes node values
  until slice 07; from slice 07 a node admin may brand their own node and below, only for
  definitions marked `nodeAdminEditable`. *Recommendation:* yes, from slice 07,
  for their own node and below, and only for definitions marked `nodeAdminEditable` (data in the
  definition: the theme, message set, brand name and home route, never a policy or a quota). DC
  9's ceiling keeps node admins strictly below their own node because structure and assignments
  grant access; a brand grants none, and customers expect to upload their own logo. In this slice
  only a root binding writes node values (R6).
- **Q3. May anyone who holds a node's id see that node's brand on the sign-in page
  (`kn_org_node`)?** ✅ Decided as recommended (Craig, 2026-12-13): the sign-in page takes the
  unsigned `kn_org_node` hint, for looks only; this also settles §9 N10 as declined.
  *Recommendation:* yes (R15, C10, C11). The page shows only what that node's
  users see before they sign in: name, logo, colors and copy. The id is a UUIDv7 that only the
  node's own users and the provider handle, and an unknown id shows the tenant's page. Any client of
  the tenant may send it, third-party ones included: the page stays kn-identity's own on the
  tenant's issuer, and every node's brand is the same provider's product. The
  alternative is no node branding before sign-in until slice 10's custom domains, which leaves a
  customer's users on the provider's page.
- **Q4. Per-node From name only, or also a per-node From address?** ✅ Decided as recommended (Craig, 2026-12-13): this slice does
  the From name only; the From address waits for slice 10. *Recommendation:* the name only
  (R20). A From address needs a domain that the node's owner has verified and a relay that may send
  for it (spec p5/12), which is slice 10's verified domains. Until then every node sends from the
  tenant's address under the node's name.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/` (every case `forSlice('p9/08')`). Internal
rules are tests the implementer writes; the names below are the ones this spec expects, and the
PR may rename them by updating this table.

| Rule | Test | Where |
|---|---|---|
| R1, C3 | `node-settings.spec.ts › a node value is inherited by its subtree and not by its siblings`, `node-settings.spec.ts › the nearest node wins`, `node-settings.spec.ts › a profile value wins over a node value`; `kn_settings::resolve::tests::org_node_sits_between_profile_and_tenant`, `…::the_nearest_node_wins`, `…::no_path_resolves_as_before` | black-box; kn-sdk-rust unit tests |
| R2, C2 | `node-settings.spec.ts › the root takes tenant values, not node values`; `kn_core::schema::tests::setting_value_refuses_the_root_node` | black-box; kn-core DB test |
| R3 | `node-settings.spec.ts › a node value names one node of the tenant`, `node-settings.spec.ts › a key without the org-node scope is refused`, `node-settings.spec.ts › a theme a node value names is not deleted`; `kn_core::authz_it::node_settings::a_node_value_names_one_node_below_the_root`, `…::a_second_value_at_the_node_conflicts`, `…::org_node_id_is_immutable`, `…::a_route_a_node_value_names_is_in_use`, `…::a_theme_a_node_value_names_is_in_use`, `core_settings::node_guards::tests::branding_references_restrict` | black-box; kn-core DB tests |
| R4 | `node-settings.spec.ts › a move changes what the subtree inherits`, `node-settings.spec.ts › a node with values is not deleted`; `kn_core::authz_it::node_settings::a_node_with_values_is_in_use`, `kn_core::schema::tests::a_node_with_values_is_not_deleted_by_sql` | black-box; kn-core DB tests |
| R5 | `node-settings.spec.ts › the preview lists the node chain`, `node-settings.spec.ts › a node value is inherited by its subtree and not by its siblings` (`filter[orgNodeId]`); `kn_core::authz_it::node_settings::the_preview_lists_the_node_chain` | black-box; kn-core DB test |
| R6 | `node-settings.spec.ts › a member cannot write a node value` (needs `MEMBER_TOKEN`), `branding.spec.ts › an administrator bound at a node writes no value above it` (p9/07 R29 opened the writes at the node and below, `subtree-admin`; `node-admin.spec.ts › brands its own node and below, marked keys only`); `kn_edge_core::tree_guard::tests::admits_by_the_contract_tag` | black-box; kn-edge unit test |
| R7, C14 | `core_metadata::config::tests::node_rows_are_not_tree_items` (two nodes' values of one key: no tree item, no graph node), `kn_core::authz_it::config_export::export_leaves_node_values_out`; `metadata-contract` round trip leaves them out | kn-core unit and DB tests; `metadata-contract/` |
| R8 | `kn_settings::cache::tests::node_values_live_in_the_tenant_snapshot`, `…::a_node_value_write_drops_the_snapshot` | kn-sdk-rust unit tests |
| R9 | `core_settings::seed::tests::branding_keys_take_the_org_node_scope`; kn-notify `settings::tests::from_name_takes_the_org_node_scope` | kn-core and kn-notify unit tests |
| R10, C4 | `branding.spec.ts › a caller bound at a node loads its node's values` (no `scopeId` in the source), `branding.spec.ts › the manifest's theme and home are the node's`; `kn_core::authz_it::node_settings::a_root_binding_reads_no_path`, `…::the_path_is_nearest_first_without_the_root`, `…::me_hides_the_node_scope_id` (that the path is read once per request is by construction: the manifest reads it once in its transaction, and no outside test can count the reads); `kn_edge_core::tree_guard::tests::admits_by_the_contract_tag` (the operation is `x-kn-tree: self`, slice p9/04) | black-box; kn-core DB tests; kn-edge unit test |
| R11, C6 | `branding.spec.ts › a node's message set overrides the base copy`; `core_metadata::ui_messages::tests::a_set_row_falls_back_to_the_base_per_key`, `…::set_rows_keep_the_area_rules`, `…::an_empty_set_is_no_set`; `kn_core::scans::ui_message_readers_name_the_set` (every reader listed in R11), `kn_core::schema::tests::ui_message_set_unique_ignores_locale_case`, `kn_core::schema::tests::the_message_index_maps_to_a_field` | black-box; kn-core unit, scan and DB tests |
| R12 | `branding.spec.ts › the manifest's theme and home are the node's`; `core_api::ui_manifest::tests::a_home_the_caller_cannot_open_falls_back`, `…::a_home_with_path_parameters_falls_back` | black-box; kn-core unit test |
| R13, C9 | `kn-shell src/chrome/parts.test.tsx › Brand uses ui.brand.name`, `src/boot/machine.test.ts › boot stores the bound node, and clears it at the root`, `src/auth/login.test.ts › authorization sends kn_org_node when one is stored`, `…› sign-out keeps the stored node` | kn-shell unit tests (vitest) |
| R14, C11 | `branding.spec.ts › the sign-in page wears the node's brand`, `branding.spec.ts › an unknown or foreign node shows the tenant's page` (tenant B's node needs tenant B); `kn_core::internal_it::sign_in::resolves_at_the_node_without_profiles`, `…::an_unknown_node_answers_the_root` | black-box; kn-core DB tests |
| R15 | `branding.spec.ts › the picker keeps the request's node`; `kn_identity::it::branding::the_picked_node_brands_consent_and_mfa`, `…::a_page_outside_an_authorization_takes_the_parameter`, `…::a_malformed_hint_is_ignored` | black-box; kn-identity DB tests |
| R16 | `branding.spec.ts › the node's hint picks no assignment`; `kn_identity::it::branding::the_hint_never_reaches_a_token_or_the_audit_log`, `kn_identity::pages::tests::brand_name_is_escaped`, `…::tenant_placeholder_takes_the_brand_name`, `…::theme_style_is_hashed_in_the_csp`, `…::the_logo_origin_is_in_img_src` | black-box; kn-identity DB and unit tests |
| R17, C8 | `kn_identity::it::delivery::mail_takes_the_recipients_default_node`, `…::links_carry_the_node`, `…::the_page_node_never_brands_mail`, `…::the_intents_node_is_frozen`, `…::invitation_mail_is_branded_at_the_invited_node` (07 R22's exception) | kn-identity DB tests |
| R18 | `kn_core::internal_it::templates::brand_at_the_node`, `core_authz::internal::template_variants::tests::brand_follows_the_active_theme_and_image_origins`, `core_authz::internal::sign_in::tests::the_query_takes_an_optional_org_node`; kn-notify `template::tests::brand_name_is_in_the_context` | kn-core DB and unit tests; kn-notify unit test |
| R19 | kn-notify `api::tests::public_send_takes_the_callers_node`, `ports::it::identity_port_call_takes_its_node`, `…::stores_the_node_as_given`, `…::a_module_port_call_cannot_name_a_node` | kn-notify unit and DB tests |
| R20, C12 | kn-notify `worker::tests::from_name_at_the_messages_node`, `…::a_failed_read_retries_the_attempt`, `…::a_root_message_reads_its_own_view`, `…::from_name_header_still_wins`, `core_client::tests::from_name_at_reads_the_effective_route` | kn-notify unit tests |
| R21 | `kn_core::internal_it::settings::effective_at_a_node`, `…::an_unknown_node_answers_the_root`, `…::refuses_more_than_twenty_keys`, `…::refuses_a_key_without_the_org_node_scope`, `…::reads_the_database_not_the_snapshot` | kn-core DB tests |
| R22 | `node-settings.spec.ts › another tenant's node is not a reference` (needs tenant B); R14's foreign-node case | Kelta Next suite (black-box) |
| R23 | `branding.spec.ts › a caller bound at a node loads its node's values` (its sibling's value never shows) | Kelta Next suite (black-box) |
| C1 | R1's and R3's tests; `kn_settings::model::tests::org_node_wire_name`, `…::an_unknown_scope_is_dropped`, `kn_settings::http::tests::layers_with_an_unknown_scope_still_load`; kn-protocol `setting-values.v1` and `setting-definition.v1` examples validate | black-box; kn-sdk-rust unit tests; kn-protocol check |
| C5, C7 | R11's, R14's and R18's tests | black-box |
| C10 | `kn_identity::it::branding::an_external_key_hint_is_ignored` | kn-identity DB test |
| C13 | — (a scope statement; nothing to test) | — |

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `schemas/settings/setting-definition.v1.schema.json`: `allowedScopes` items gain `org-node`.
- `schemas/config/types/setting-values.v1.schema.json`, `schemas/settings/admin-setting-value.v1`:
  the scope `org-node` and the relationship `orgNodeId` (R3).
- `openapi/core/settings.yaml`: `?orgNodeId=` on `GET /api/admin/settings/{key}` (`400
  INVALID_QUERY` for an unknown node), `filter[orgNodeId]` on the list, the `org-node` chain entry
  (R5); `orgNodeIsRoot` (R2); the `org-node` source without `scopeId` on `/api/me/settings` (R10).
- `openapi/internal/settings.yaml`: `GET /internal/settings/effective/{tenantId}` (R21) and its
  schema `schemas/internal/effective-settings.v1.schema.json` (new).
- `schemas/config/types/ui-messages.v1.schema.json`: `messageSet` (R11).
- The collection definition schema (the one that declares `personalField`): `nodeField` (C14).
- `openapi/internal/identity-sign-in.yaml`, `schemas/internal/sign-in-data.v1`: the `orgNode`
  parameter, `orgNodeId` and `brandName` (R14).
- `schemas/internal/message-template-variants.v1`: the `orgNode` parameter and `brand.name` (R18).
- kn-notify's port `kn-notify.send` (v1 and v2 inputs): optional `orgNode` (R19).
- `modules/kn-notify/package/platform/setting-definitions.json`: `notify.from.name`'s scopes (R9).
- `openapi/identity/oidc.yaml`: the authorization parameter `kn_org_node` (R15).
- `errors.yaml`: the field code `orgNodeIsRoot` (R2).

kn-core's own package: `metadata/system/platform/setting-definitions.json` (`ui.theme.active`'s
scopes, the three new keys), `metadata/system/collections/setting-values.json` (`nodeField`) and
`ui-messages.json` (`messageSet` in `naturalKey` and `immutableFields`). Slice p9/04's
`self` tag on `GET /api/me/settings/{key}` already admits it (R10).

## 8. Docs to update

In the implementation PR:

- `.github/security-paths.yaml` (spec p9/08), then `scripts/codeowners.py`:
  - `/kn-sdk-rust/crates/kn-settings/src/resolve.rs` and `model.rs`: the resolver now decides which
    node's value applies, and slice 09 puts sign-in policy on it.
  - `/kn-core/crates/core-settings/src/internal.rs`: R21 serves any key's effective value at any
    node to an internal caller.
  - `/kn-core/metadata/system/collections/setting-values.json`: who writes values at which scope.
  - `/kn-core/metadata/system/collections/ui-messages.json`: the set in the natural key, and
    identity copy per set.
  - Already listed: kn-identity, kn-notify and kn-edge whole, `core-authz` (the sign-in data and template
    routes, the manifest's caller), `core-settings` `authz.rs` and `api.rs`, core's
    `setting-definitions.json`, `core-api/src/ui_manifest.rs`, kn-shell's `src/auth/` and
    `src/boot/`.
- kn-core `CLAUDE.md` and `docs/schema.md` (the scope column, the set column), `docs/settings.md`
  or its equivalent (the order, node values, the effective route).
- kn-sdk-rust `kn-settings` docs (the scope, `with_nodes`).
- kn-identity `.claude/docs/`: the pages doc (the branding node, `kn_org_node`), the delivery doc
  (the mail's node).
- kn-notify `CLAUDE.md` (the message's node, the From name at a node).
- kn-shell `CLAUDE.md` (the stored node, `kn_org_node`, the brand name).
- [`../p1/04-settings.md`](../p1/04-settings.md) and [`../p2/23-themes-user-settings.md`](../p2/23-themes-user-settings.md):
  a pointer to this spec where they state the scope list and the order.
- `acceptance/org-tree/README.md` and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `core.tenancy.org-node-settings` turns green, with the tests above.
- [`README.md`](README.md): slice 08's row (and its "(security)" mark).
- This status line.

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases at `131177c5d` on the spec's PR
([#1034](https://github.com/kelta-io/kn-dev/pull/1034), "Reviewer bot: spec p9/08"): 1 blocker,
13 should fix, 14 nits. Each is answered below, in this spec and its cases.

| # | Finding | Disposition |
|---|---|---|
| B1 | Node values collide on `setting-values`' natural key: the config store folds them into one tree item, and G2's `restrict` sees one node's value | **Accepted.** `nodeField`, a generic per-row exclusion beside `personalField`, keeps node rows out of config reads, the graph and the tree (R7, C14); a probe of node rows in the theme and route delete guards keeps `restrict` (R3). New case `a theme a node value names is not deleted` and unit tests. |
| S1 | Every `ui_message` reader must filter by set; the new index drops `lower(locale)` | **Accepted.** R11 lists the four readers and the base/set rule, with a scan test; the index keeps its name and `lower(locale)`; `messageSet` joins `naturalKey` and `immutableFields`. |
| S2 | R21 reads the snapshot that the layers endpoint deliberately avoids | **Accepted.** R21 reads the database (`DbLayers`) and the path in one `TenantTx`, and serves only keys that allow `org-node`. |
| S3 | An older `kn-settings` fails the whole layers load on an unknown scope; `lowercase` says `orgnode` | **Accepted.** An explicit `org-node` rename and a tolerant `allowedScopes` (unknown names dropped), with tests (C1). |
| S4 | `/api/me/settings` tells a node-bound caller its ancestor's id | **Accepted.** On `/api/me/**` a node source has no `scopeId` (R10); br5 asserts that. |
| S5 | `{tenant}` in identity copy still names the provider | **Accepted.** Every `{tenant}` placeholder takes `brandName` (R16), with a test. |
| S6 | An unknown `?orgNodeId=` should answer as an unknown `?profileId=` does | **Accepted.** `400 INVALID_QUERY` at `source.parameter` `orgNodeId` (R5); ns4 and ns10 updated. |
| S7 | The manifest takes no query parameters, so `?include=theme` always fails | **Accepted.** `manifestOf` drops it; the theme is always included. |
| S8 | br4 proves nothing about preselection | **Accepted.** br4 now holds a root and a customer assignment, signs in at the root first, then with the customer's hint, and expects the root binding. |
| S9 | R6's root-only write has no black-box case | **Accepted.** New case: a System Administrator bound at a customer is refused (`403`) and writes no row. |
| S10 | The branding cases race settings propagation across core replicas | **Accepted.** Every read after a write polls with `until`, and each case mints its tokens once. |
| S11 | R4's cascade cannot run in the delete's transaction through the pipeline | **Accepted, the simpler fix.** A node with values is `409 IN_USE` (R4), as assignments and records hold a node; slice 12's purge removes them. The case is `a node with values is not deleted`. |
| S12 | `GET /api/me/settings/{key}` is not on the non-root allow-list | **Accepted.** The operation is tagged `x-kn-tree: self`; slice p9/04 replaced `NON_ROOT_ROUTES` with that tag (R10, §7), and kn-edge's `admits_by_the_contract_tag` covers it. |
| S13 | R17 names no read of the default node; the intent's node must be frozen | **Partly accepted.** `user-lookup.v1`'s `assignments` already carry `lastUsedAt` and `createdAt` (since 02), so R17 names that read. `immutable_delivery_identity` freezes `org_node_id` (R17, §3), with a test. |
| N1 | A1's label differs from 03's draft (`treeScope: root`) | **Accepted.** A1 reworded; its effect is unchanged. |
| N2 | C1 cites an `x-kn-ref` scope limit that does not exist | **Accepted.** C1 says the two credential checks stay as they are. |
| N3 | A home route with path parameters cannot be a landing page; ns3 used one | **Accepted.** R12 falls back for such a route; the cases use `core.app.search`. |
| N4 | Sign-out pages never receive the node | **Accepted.** Dropped from R15 (c); listed in §4. |
| N5 | An old core answers the new parameter `400` | **Accepted.** `orgNode` only for a non-root node, core deploys first (R14). |
| N6 | R19's unknown-node check is a needless cross-service read | **Accepted.** The node is stored as given (R19). |
| N7 | R20's "never another node's name" fails for a node deleted since admission | **Accepted.** R20 states the exception. Under S11, only a node whose values were removed first can be deleted. |
| N8 | The snapshot grows with nodes × keys | **Accepted.** R8 states the bound. |
| N9 | The path read runs on every non-root request | **Accepted.** It is lazy, once per request, only where settings are resolved for the caller (C4). |
| N10 | Third-party clients can brand the pre-pick page | **Declined; Craig confirmed it with §5 Q3 (2026-12-13).** The page stays kn-identity's own on the tenant's issuer, and every node's brand is the same provider's product; the client controls nothing the page collects. |
| N11 | `ui.brand.name` should refuse format characters (bidi overrides) | **Accepted.** `\p{Cc}` and `\p{Cf}` are refused. |
| N12 | ns3 writes a profile value on a built-in profile | **Accepted.** ns3 creates its own profile and deletes it. |
| N13 | `personAt` runs before `try`, so a failed setup leaks | **Accepted.** Every case sets up inside `try`. |
| N14 | §8 misses `ui-messages.json` | **Accepted.** Listed. |
