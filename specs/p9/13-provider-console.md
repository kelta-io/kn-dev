# P9.13 — Provider console

> **Status:** ⚪ Draft. §5 Q1–Q5 are decided as recommended (Craig's standing approval,
> 2026-12-13, "approve all recommendations and PR's"). No code, no contract and no passing test
> exists.
> **Security paths:** the slice touches kn-apple (a security path in full), kn-shell's
> `src/router/recordActions.tsx` and `src/views/CoreRuntimeProvider.tsx`, kn-cli's `src/auth/`,
> kn-core's `core-authz` (the view render admission and the node-admin record gate) and
> kn-protocol's `openapi/core/org-admin.yaml`. Craig reviews the implementation PR (CLAUDE.md
> rule 10; §8 lists the paths and the new ones). The reviewer bot reviews this spec.
> **Found while extracting (G1–G6, built here):** slices 05 and 07 together leave the node-admin
> area of 07 R34 unable to work at a node. 05 R24 refuses every `setup` view render at a non-root
> binding (G1). `ui-hierarchies` is a `root` config collection, so a `kn.tree` reads no hierarchy
> at a node, in the app area as in setup (G2). 05 R23 hides the definitions of `users` and
> `org-nodes`, which 07 opens through literal operations (G3). A recursive tree's roots are the
> rows with no parent, which at a node is the invisible root (G4). `kn.tree` counts children
> through `_aggregate`, which 07 R33 refuses on `org-nodes` (G5). A record form's reference
> control searches the target collection, and a node admin reads no `profiles` (G6). Each is
> fixed in §2 by data or by one generic client capability; G5 is the one new operation.
> **Repos:** kn-shell, kn-ui-core, kn-apple; kn-core and kn-protocol for G1–G5; kn-sdk-web
> (`@kn/blocks`: one block's web renderer, `relative.ts`); kn-cli (`kn auth switch`, handed over by
> 02 §4); tests in kn-dev `acceptance/org-tree/` · **Extractor session:** the session that adds
> this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow). It starts
> once slices 05, 07, 11 and 12 are built (A1–A4).
> **Reference:** none ([`README.md`](README.md)): today's Kelta has no node inside a tenant and no
> provider console. Its admin UI was read only for the jobs a console keeps: a setup area by
> category, a tree of records (spec p2/42), a usage page (spec p2/06 → Reads with usage). Every
> claim about kn-dev was checked at `54365330a`.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. "0N
R<n>" is slice 0N's rule. A **binding** is the `(node, assignment)` a credential carries (02 R25);
the **binding node** is its node; a **node admin** is a caller whose binding node is not the root
(07). In this spec:

- **the console**: the setup area's category `core.org` ("Your organization", 07 R34), its seeded
  routes and views, and the blocks this slice adds to it;
- **the switcher**: the user menu's `shell.switch-assignment` (02 C16), on the web, on Apple and
  as `kn auth switch` in kn-cli;
- **health**: one level per node, computed from its status, its offboarding and its usage against
  its caps (R11).

## 1. Scope

Inventory row: `shell.org-console` (turns green when this slice is built).

A provider's staff and its customers' admins need one place to see the tree, see what each
customer uses against its caps, manage who works where, and move between the places they work.
Slices 01–12 built the server side; this slice is the client, as data where it can be:

- **The tree browser** (R5–R8): a seeded `kn.tree` over `org-nodes` that starts at the caller's
  binding node (the root for the provider, its own node for a reseller's admin).
- **The node page** (R9): a node's attributes, its usage and health, its children with their
  usage and health, and the people who work there.
- **Usage and health per node** (R10–R12): one new core-modeled block, `kn.org-node-usage`, over
  11's `GET /api/org-node-usage`.
- **Assignment management** (R13–R15): 07's operations, through record lists and forms, with the
  profile choices limited to the caller's ceiling (07 R8).
- **Provisioning** (R16): a form over 12's `POST /api/org-node-provisions`.
- **The switcher** (R18–R23): a bounded menu with a full list on the web; an in-place switch on
  Apple, which until now signed in again; "Work here" from a node page; `kn auth switch`.
- **G1–G6** (R2–R4, R5, R7, R14): what 05 and 07 left closed that the console needs.

It opens no telemetry (04 Q3) and no `root-only` operation. The console is a client of existing
APIs plus one operation (R7).

### What this slice assumes

| # | Assumption | From |
|---|---|---|
| A1 | Slice 05 is built: `GET /api/ui-views/{name}/render` and `GET /api/collection-definitions…` are `self` at a node (05 R23, R24), and `treeScope: root-write` exists (05 R26). This slice amends R23 and R24 (R2, R4) and gives `root-write` to one more collection (R3). | 05 |
| A2 | Slice 07 is built: the literal operations of `openapi/core/org-admin.yaml` (07 R31), `GET /api/assignable-profiles` (07 R8), the directory (07 R16, R17), the setup category `core.org` with its routes `core.org.people`, `core.org.people.detail`, `core.org.nodes`, `core.org.nodes.detail`, `core.org.branding` (07 R34) and `ui-routes.nodeAdmin` (07 R35). This slice gives `core.org.nodes` and `core.org.nodes.detail` their views and adds routes beside them. | 07 |
| A3 | Slice 11 is built: `GET /api/org-node-usage` (11 R23–R25), `VIEW_NODE_USAGE`, node quotas and `org-nodes.entitlementOverrides` (11 R13). | 11 |
| A4 | Slice 12 is built: `org-node-templates` readable by a node admin (12 R6), `POST /api/org-node-provisions` (12 R7–R14), and the read-only relationship `org-nodes.offboarding` (12 R24, §7). | 12 |
| A5 | Slice 02's switch is built in kn-identity and kn-shell (02 R19–R21, C16), and `GET /api/me/org-assignments` answers the caller's live assignments ordered by `lastUsedAt` (most recent first, never used last), then node name, then id (kn-core `core_identity_data::assignments::live_of`), unpaged. Every client shows them in that order. | 02 |
| A6 | Apple's client `kelta-native` is `firstParty` with refresh tokens (p8/03 R1), so 02 R19 admits its switch. | p8/03 |

## 2. Behavior

The reference has no node, so the Reference column names the earlier slices' rules and the specs
whose jobs this slice extends.

### The console's place

| # | Rule | Reference |
|---|---|---|
| R1 | **The console is the setup area's `core.org` category, on the web only.** Its pages are seeded `ui-routes` and `ui-views` rows of core's package (data, rule 1): a tenant may rearrange, relabel or hide them as it does any setup view (spec p2/41). The same rows serve a root binding (the whole tree, the root at the top) and a node admin (its subtree, its binding node at the top), each route gated by its `permissions` and, at a node, by 07 R35's `nodeAdmin`. The Apple apps draw no console: they have no setup area (spec p8/02 §1). They get the switcher (R20, R21). | 07 R34, R35; p8/02 |
| R2 | **A setup view renders at a node only when it is marked for node admins** (G1, amends 05 R24). `ui-views` gains `nodeAdmin` (boolean, default `false`), allowed only on a view of area `setup` (else `400 notApplicable` at `/data/attributes/nodeAdmin`). At a non-root binding, `GET /api/ui-views/{name}/render` of a `setup` view answers the definition when the view's `nodeAdmin` is `true`, and `404 VIEW_NOT_FOUND` otherwise, as 05 R24 says today. A `ui-routes` row whose `nodeAdmin` is `true` and whose target is a view must name a `nodeAdmin` view (`400 viewNotNodeAdmin` at `/data/attributes/target`), so a route offered at a node never opens a view refused there. Core's package marks the views of every `core.org.*` route and the setup chrome view `core.chrome.setup`. The view's sources still run as the caller (05 R24), so the mark grants no data. A root binding renders every view as today. | 05 R24; 07 R35 |
| R3 | **Hierarchies are read at every binding** (G2). The config collection `ui-hierarchies` takes `treeScope: root-write` (05 R26): every binding reads its rows under today's read permission ("Members read them", spec p2/42), and only a root binding writes them (`403 ORG_NODE_READ_ONLY` below the root). A hierarchy row holds collection and field names, never record data. So a `kn.tree` in an `app` view at a node (05) reads its hierarchy too. | 05 R26; p2/42 |
| R4 | **The definitions of 07's literal collections are served at a node** (G3, amends 05 R23). At a non-root binding, `GET /api/collection-definitions` and `/{name}` keep the definition of a `root` collection when `generated/tree-operations.json` holds a `subtree-admin` `GET /api/<name>` entry for it (today `users`, `org-nodes` and `org-node-types`, 07 R31), and the caller holds that collection's read permission at its binding (07 R10, R13, R16). The `users` definition then lists only 07 R17's members, through the same allow-list function. Every other `root` collection stays `404 COLLECTION_NOT_FOUND`. The table, not a list in code, decides. | 05 R23; 07 R17, R31 |

### The tree browser

| # | Rule | Reference |
|---|---|---|
| R5 | **A stored filter can name the caller's binding node** (G4). kn-protocol's `relative-value.v1` widens `$user` from the const `id` to the enum `id` \| `orgNode`. `{"$user": "orgNode"}` stands only on a filter of the field `id` of `org-nodes`, or on a `LOOKUP` to `org-nodes` (a record's `orgNode`, a node's `parent`), with `eq` or `neq`; anywhere else it is `400 invalidToken` at the value (core-views' `relative` check, shared by kn-core's `ui-hierarchy-rules`, list views and `fixedFilters`, p8/18 R11). The client binds it to the principal's `orgNode`: the core's principal (render-fixture `principal`) gains `orgNode`, which each host copies from `GET /api/me`'s `orgNode` relationship (02 R27). With no `orgNode` the read returns nothing (p8/18 R15's rule for a missing user). kn-ui-core's `relative.rs` and `@kn/blocks`' `relative.ts` bind it, and kn-protocol's `ui/conformance/relative-value/binding.json` gains its cases. The token is a client convenience: the server's reach decides what any read returns. | p8/18 R11–R15; 02 R27 |
| R6 | **The tree is seeded data.** Core's package seeds the hierarchy `core.org-tree` with two levels: `top` (`org-nodes`, filter `id eq {"$user": "orgNode"}`, label `name`, badge `nodeType`, status `status`, `open` `core.org.nodes.detail`) and `nodes` (`org-nodes`, `parent` `{level: top, field: parent}`, `recursive: parent`, the same label, badge, status, `searchFields` `[name, externalKey]` and `open`). The view of `core.org.nodes` (`nodeAdmin`) is one `kn.tree` of `core.org-tree` with `breadcrumbs: true`, the presets `ACTIVE` and `SUSPENDED` on `status`, and `persistKey` `core.org-tree`. At the root the top row is the root node; at A it is A. | p2/42 R1–R13; 07 R34 |
| R7 | **Child counts at a node** (G5): **`GET /api/org-nodes/_aggregate`**, a new literal operation in `openapi/core/org-admin.yaml`, `x-kn-tree: subtree-admin`. At a non-root binding it admits only a `count` with `groupBy` among `parent`, `nodeType` and `status`, and the list grammar's filters on those fields and `id`; anything else is `400 INVALID_QUERY` at the offending parameter. It needs R10's read (`MANAGE_ORG_TREE` or `VIEW_SETUP`), else `403 FORBIDDEN`, and counts exactly the rows 07 R10 lets the caller list: the binding node and the nodes below it. A delegated request bound below the root is refused as on 07 R31's operations. A root binding is unchanged (the generic `_aggregate`). | 07 R10, R31, R33; p2/42 R16 |
| R8 | **Search stays in reach.** `kn.tree`'s search (`searchFields`, `icontains`, p2/42 R20) lists only rows the caller reads. A hit's path (`filter[parent][ancestorsOf]`, through 07's literal list) holds only nodes the caller may list, so it ends at the binding node. The tree places a hit under the first node of its path that is a row of the first level (`top`); a hit whose path reaches no such row, or whose path read is refused, is not shown. So a node admin's search never shows a node outside its subtree, and never names an ancestor above its binding node. | p2/42 R20; 07 R10 |

### The node page, usage and health

| # | Rule | Reference |
|---|---|---|
| R9 | **The node page is seeded data.** The view of `core.org.nodes.detail` (`nodeAdmin`) is a `kn.record-detail` of `org-nodes` `$route.id` (`name`, `nodeType`, `status`, `externalKey`, `parent`, `description`, and `entitlementOverrides` where the caller's field access shows it), with a health badge (R12) and four tabs: **Usage** (`kn.org-node-usage`, `mode: node`), **Below** (`kn.org-node-usage`, `mode: children`), **People** (R13) and, for a caller with `MANAGE_ORG_TREE`, **Add below** (R16). Its edit route is the generic record form of `org-nodes`, so a rename, a suspend or a resume (01 R14) and an override (11 R13) are a `PATCH` the server judges (07 R11's `SUSPENDED_ABOVE`, `ORG_NODE_NOT_BELOW`, 11 R13's `ORG_NODE_OVERRIDE_EXCEEDS`), each shown at its pointer. | 07 R11; 11 R13; 01 R14 |
| R10 | **`kn.org-node-usage`**, a block modeled in kn-ui-core (`models/org_node_usage.rs`, render model `kn.org-node-usage.v1`), web-rendered (`renderers: ["web"]`, `@kn/blocks`), props: `node` (bindable, required: a node id), `mode` (`node` \| `children`, default `node`), `meters` (optional, 1–10 meter names), `open` (a `ui-routes` name a child row links to, with `id` as its parameter), `pageSize` (1–100, default 25), `compact` (boolean, default `false`: `node` mode drawing the health badge alone). <br>• **`node`**: one `GET /api/org-nodes/{node}` (`fields[org-nodes]=name,status`, and the `offboarding` relationship) and one `GET /api/org-node-usage?filter[orgNode][eq]={node}`. It shows each meter: the served `label`, `used` (the subtree's), `direct` (the node's own), `of {limit}` with its `limitSource` when a limit is served, and "today (UTC)" on a meter with a period. <br>• **`children`**: `GET /api/org-nodes?filter[parent][eq]={node}&sort=name,id` (same fields) and `GET /api/org-node-usage?filter[parent][eq]={node}`, both with the block's page (11 R24 sorts by name then id), joined by id. One row per node: name (a link to `open`), type, status, health, and one cell per shown meter, `used` and `of {limit}`. A node with no usage row shows no meter cells and its health from R11's first two steps. <br>• **Meters shown**: `meters` when given (an unknown name shows nothing for it); else every served meter in served order (`node`), or `seats` and every `quota:<name>` meter (`children`). <br>• **A refused usage read** (`403`, no `VIEW_NODE_USAGE`) shows `blocks.orgUsage.unavailable` in place of the meters, and health from R11's first two steps; any other failure is the block's retryable error. | 11 R23–R25; p2/46 R14 |
| R11 | **Health is one level, first match wins:** `offboarding` when the node's `offboarding` relationship is set (12 R24); `suspended` when its own `status` is `SUSPENDED`; `full` when a meter with a served `limit` has `used ≥ limit`; `near` when a meter with a served `limit` has `used ≥ limit × r`; else `ok`. `r` is the client setting `ui.org-console.usage-warn-ratio` (new: core-owned, exposure `client`, scopes platform, tenant and `org-node`, number `0.5`–`0.99`, default `0.8`), read at the node page's own binding through the manifest's settings. Health uses only what the caller was served: a meter it may not read is not in the answer (11 R23), and a refused usage read leaves the last three steps out. A node whose ancestor is suspended shows its own level: effective suspension is not served (01 R14), and the tree and the breadcrumbs show the suspended ancestor. | 11 R23; 12 R24; 01 R14 |
| R12 | **Health is computed in kn-ui-core only.** `org_node_usage::health` is the one implementation; the render model carries `health` per node (`ok`, `near`, `full`, `suspended`, `offboarding`) and the meter that decided `near` or `full` (`healthMeter`). The renderer maps a level to a tone and a message key (`blocks.orgUsage.health.<level>`) and computes nothing. `kn.record-detail`'s header badge on the node page is the same block in `node` mode with `compact: true` (the badge only). | p2/46 R8; p8/02 R8 |

### Assignment management

| # | Rule | Reference |
|---|---|---|
| R13 | **People at a node.** The People tab is a `kn.record-list` of `org-assignments` with `fixedFilters` `orgNode eq $route.id`, columns `user` (the reference label, 07 R33's `include=user`), `profile`, `status`, `lastUsedAt`, its New route `core.org.assignments.new` with `orgNode` set (R15), and row edit and delete through 07's literal operations. 07 R33 refuses `include=profile` and serves the profile's name as the relationship's `meta.label`: kn-ui-core keeps a served `meta.label` on a relationship when no included resource names it, and the refused include is read again without it (the controller's existing retry), so the column shows the profile's name. Users in the directory (07 R16) link to `core.org.people.detail`. | 07 R15, R16, R33 |
| R14 | **A reference's choices may come from a named list** (G6). `kn.record-form`'s `fieldControls.<field>` gains `choicesFrom`: a workspace path matching `^/api/[a-z][a-z0-9-]*$` (no query, no parameter, checked by the prop schema and again by egress, p2/46 R44), allowed only on a `LOOKUP` field. The control then reads `GET {choicesFrom}?page[size]=200` once per form and offers its resources (the `id`, labelled by `attributes.name`), filtering them locally as the user types, in place of searching the target collection. A stored value that is not among them shows with its served `meta.label` and stays selected until changed. The control's render model is unchanged, so no renderer changes. The server still judges the write. | p2/46 R44; 07 R6, R8 |
| R15 | **The assignment forms.** Core's package seeds `core.org.assignments.new` (route parameter `orgNode`, which R13's New link fills) and `core.org.assignments.edit` (parameter `id`), both `nodeAdmin` with permission `MANAGE_USERS`: `kn.record-form` of `org-assignments` with `fieldControls` `orgNode.value` `$route.orgNode` (new only), `profile.choicesFrom` `/api/assignable-profiles` and `user` searching the directory (07 R16). The server's refusals show at their pointers: `PROFILE_NOT_ASSIGNABLE` (07 R6), `ORG_NODE_NOT_BELOW`, `NODE_ADMIN_SELF`, `UNIQUE_VIOLATION`, and 11's `QUOTA_EXCEEDED` with its `detail` (11 R7: a refusal above the caller's reach names no number). Inviting someone new stays 07's invitation on `core.org.people`. | 07 R6, R15, R20; 11 R7 |

### Provisioning

| # | Rule | Reference |
|---|---|---|
| R16 | **`core.org-node-provision`**, a setup-bundle block (web, `bundle: setup`, a host block, spec p2/46 Q3), prop `parent` (bindable). It reads `GET /api/org-node-templates` (12 R6), `GET /api/org-node-types` (07 R13) and the parent node, and offers only the templates whose `nodeType`'s `allowedParents` hold the parent's type. Its form takes `name`, `description`, the template, `externalKey` (shown only at a root binding: a node admin's is `403`, 12 R8) and, when the template names an `adminProfile` and the caller holds `MANAGE_USERS`, the first admin's `email`, `firstName` and `lastName`. It posts one `POST /api/org-node-provisions` (12 R7); a `201` opens the new node's page; a refusal shows each error at its pointer (12 R8–R13), and a lost answer is not retried (12 R13: a retry with the same `externalKey` is `409`). It needs `MANAGE_ORG_TREE`, as its tab (R9). | 12 R7–R14 |
| R17 | **Offboarding is not run from the console** (§5 Q3). The console shows a node being offboarded (R11's `offboarding`), and a frozen node's writes answer `409 ORG_NODE_OFFBOARDING` at their pointer (12 R25, R26). Starting, confirming and cancelling stay `org-node-offboardings`' operations and flow tools, root-only (12 R22). | 12 R22–R26 |

### The switcher

| # | Rule | Reference |
|---|---|---|
| R18 | **The web menu is bounded.** `shell.switch-assignment` (02 C16) shows, with more than one live assignment, at most `ui.org-switcher.menu-items` of them (new: core-owned, exposure `client`, scopes platform and tenant, integer 1–20, default 7) in A5's order, the active one always among them (in place of the last). With more, the group ends with "All places…" (`shell.assignment.all`), which opens a dialog listing every live assignment in the same order, each "node — type — profile", with a text box that keeps the rows whose label holds the typed text, case- and accent-insensitively (the platform's own collation). A choice calls `switchAssignment` (02 C16); its outcomes are 02's: `invalid-target` and `failed` change nothing and show a message. | 02 C16, R19–R21 |
| R19 | **"Work here" from a node page.** A shell record action `shell.org.work-here` on `org-nodes` (in `SHELL_RECORD_ACTIONS`, its descriptor in the catalog) is shown when the caller holds a live assignment at that node (A5's list, by `orgNode`) that is not the active one. With one such assignment it switches to it; with several, it asks which profile (a dialog listing them). It never shows for a node where the caller holds none: working somewhere is an assignment someone granted, never a console click. | 02 R19, R20 |
| R20 | **Apple switches in place.** `AppModel.switchAssignment(id)` sends 02 R19's refresh with `org_assignment`, through `WorkspaceAuth`'s refresh serialization (an in-flight refresh is awaited, never run beside it) with the grant's DPoP proof. Its outcomes: **tokens**: the rotated record is stored as a refresh's is, and the workspace session restarts (the manifest and `/api/me` read again, the core's sessions closed and the home route opened, the realtime socket reconnected with the new token), with no browser and no new grant; **`insufficient_user_authentication`**, or a record with no live refresh: today's form, a sign-in with `prompt=select_account` (02 §6 → What the build settled), which replaces the old session and revokes its grant (`WorkspaceAuth.adopt`); **`invalid_target`** or another failure: nothing changes, and the menu shows the failure's message; **`invalid_grant`** or `401`: the session ends as a failed refresh ends it (p8/03 R33). The watch keeps its own grant and binding (02 §5 Q2: a switch moves one grant). | 02 R19–R21, §5 Q2; p8/03 R33 |
| R21 | **Apple's menu matches the web's.** `shell.switch-assignment` is drawn only with more than one live assignment (`GET /api/me/org-assignments?include=orgNode,profile`, read when the menu opens), as a picker of at most `ui.org-switcher.menu-items` rows with the active one checked, then "All places…" opening a sheet with `.searchable` over the same labels. Labels use the web's message keys (`shell.menu.assignment`), from kn-sdk-web's generated catalog. | 02 C16; p8/02 R17, R36 |
| R22 | **`kn auth switch`** (handed over by 02 §4). With no argument it prints the caller's live assignments (A5's order: id, node, type, profile, `*` on the active one) and exits 0. With an assignment id it sends 02 R19's refresh with `org_assignment` from the stored profile's session and stores the answer; `invalid_target` exits 2 with "not one of your live assignments"; `insufficient_user_authentication` exits 2 telling the user to run `kn auth login --select-account` (a new flag of `kn auth login`: its authorization request sends `prompt=select_account`, and kn-identity's picker chooses); `invalid_grant` ends the stored session as a failed refresh does. The token request is in `kn-cli/src/auth/switch.ts`. | 02 R19, R20 |
| R23 | **No client decides a binding.** Every switch sends only an id the server re-checks under the user lock (02 R20). A list the client shows comes from `GET /api/me/org-assignments`; a client never builds a list from another source, caches it across sign-ins, or sends a node id. | 02 R20, R27 |

### Boundaries

| # | Rule | Reference |
|---|---|---|
| R24 | **Tags.** R7's operation is the only new one (`subtree-admin`). Nothing `root-only` opens: telemetry, mail and push logs stay `root-only` (04 Q3); usage is 11's `reach` read. `tagging.spec.ts`'s open set gains `GET /api/org-nodes/_aggregate`. | 04 R3, Q3 |
| R25 | **The console grants nothing.** Every read and write it makes is an operation the server already judges at the caller's binding; a page the caller may not open is not in the manifest (route `permissions`, 07 R35); a block whose read is refused shows that it is unavailable, never retries in a loop, and never signs the user out. | 04 R14; p2/46 R26 |
| R26 | **A root binding is unchanged** except that it, too, gets the console: its tree starts at the root, its `_aggregate` is the generic one, and every setup view renders as today. | 03 R37; 07 R35 |

## 3. Deliberate changes

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| Seeded setup routes, views and the category `core.org` | 07 R34, R35; kn-core `metadata/system/records/ui-*.json` | R1, R6, R9, R15 |
| `kn.tree`, `ui-hierarchies`, its recursive level and presets | p2/42; kn-ui-core `models/tree_block.rs` | R6, R8 |
| The relative-value binder | p8/18; kn-ui-core `relative.rs`, `@kn/blocks` `relative.ts` | R5 |
| `treeScope: root-write` | 05 R26 | R3 |
| Usage per node, caps and `VIEW_NODE_USAGE` | 11 R23–R25 | R10, R11 |
| The record list, detail and form, their include retry | p2/46; kn-ui-core `controller.rs`, `models/record_*.rs` | R9, R13, R15 |
| The web switch | 02 C16; kn-shell `src/auth/switch.ts`, `src/chrome/UserMenu.tsx` | R18, R19 |
| Apple's refresh, DPoP and `adopt` | p8/03; kn-apple `Auth/WorkspaceAuth.swift` | R20 |
| kn-cli's refresh | kn-cli `src/auth/oauth.ts` | R22 |

### Changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The console is 07's area, given its content, not a second area** (R1). | yes | One place for node administration at every level; the provider at the root and a reseller's admin at A see the same pages over their own reach. |
| C2 | **G1–G4 and G6 are data or one generic capability, not console code** (R2–R5, R14). | yes | `ui-views.nodeAdmin` mirrors 07's `ui-routes.nodeAdmin`; `root-write` is 05's; the definitions follow the tree table; the token and `choicesFrom` serve any view. Each also fixes an `app` page at a node (a tree, a "records at my node" filter). |
| C3 | **One new operation, G5** (R7). | yes | `kn.tree` needs child counts to draw expanders. A client-side fallback (treat a refused count as "maybe has children") would change every tree's meaning of a `403`. A count over rows the caller already lists reveals nothing new. |
| C4 | **Health is a small rule on served numbers, in the core** (R11, R12). | yes | Usage and caps are what 11 serves to a node's readers; telemetry stays root-only (04 Q3). One implementation in kn-ui-core keeps a later native renderer from computing its own. |
| C5 | **Own status, not effective suspension** (R11). | yes | Effective suspension is not served; serving it would be a new attribute on `org-nodes` for a display the tree already gives. |
| C6 | **Apple switches in place** (R20), replacing 02's sign-in-again form except for a step-up. | yes | `kelta-native` is first-party with refresh tokens (A6), so 02 R19 admits it; no browser round trip, one grant, as on the web. |
| C7 | **The menu is bounded, with a full list** (R18, R21). | yes | A provider's staff may hold dozens of assignments; a radio group of all of them does not fit a menu. |
| C8 | **"Work here" switches only to an assignment the caller holds** (R19). | yes | Design call 8: a session works at its assignment's node; the console never mints access. |

## 4. Not in this slice

| What | Why | Where |
|---|---|---|
| Starting, confirming or cancelling an offboarding from the console | §5 Q3 | API and flow tools (12) |
| Telemetry, error rates or failed runs per node | 04 Q3; 11 meters runs, not failures | later, on node-tagged rows |
| Health rolled up from a node's descendants (a reseller showing a customer's `full`) | the Below tab shows each child's health; a roll-up needs every descendant's usage | later, if a provider asks |
| Node-authored themes or message sets | 07 §5 Q4 | later |
| A console on Apple, Android or the desktop | p8/02: no setup area | — |
| A node path in the switcher's labels | `GET /api/me/org-assignments` serves the node, not its ancestors, and an ancestor may be out of reach | later |
| Billing pages for node plans | kn-billing's routes (11 R42, R43) are its own | kn-billing |

## 5. Questions for Craig

Product calls only, each with a recommendation. All five are decided as recommended: ✅ Decided as
recommended (Craig's standing approval, 2026-12-13, "approve all recommendations and PR's").

**Q1. Where does the provider console live?** **Recommendation:** in the web's setup area, as the
content of 07's "Your organization" category: the same pages for the provider at the root and for a
customer's or reseller's admin at its node (R1). Apple gets the switcher only, since admins use the
web (p8/02). ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q2. What does "health" mean for a node?** **Recommendation:** one level from what is already
served: offboarding, suspended, at a cap, near a cap (a tenant setting, default 80 %), else OK
(R11). No telemetry or error rates: those stay root-only (04 Q3). ✅ **Decided as recommended**
(Craig's standing approval, 2026-12-13).

**Q3. Does the console provision and offboard customers?** **Recommendation:** provision yes (R16):
it is the everyday onboarding job, a node admin may do it below its node, and 12 makes it one
request. Offboarding no (R17): it is rare, root-only, destroys data, and needs the export fetched
and its digest confirmed by the requester; the API and flow tools serve it, and the console shows
its state. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q4. Does the Apple app switch in place?** **Recommendation:** yes (R20): the same refresh switch
as the web, falling back to kn-identity's picker only for a step-up. Today it signs in again and
replaces the session. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

**Q5. How does the switcher handle many assignments, and is `kn auth switch` part of it?**
**Recommendation:** the menu shows the most recently used (7 by default, a tenant setting), then
"All places…" with a search (R18, R21); and yes, `kn auth switch` (R22), which 02 handed to this
slice. ✅ **Decided as recommended** (Craig's standing approval, 2026-12-13).

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/console.spec.ts`, every case
`forSlice('p9/13')`, on 07's fixture (`support/node-admin.ts`: root ─ A ─ {A1, A2}, root ─ B; a node
admin bound at A). The client rules are kn-ui-core render fixtures (kn-protocol
`ui/conformance/render/`, which the WASM and, later, Swift replay), kn-shell vitest, kn-apple
XCTest and kn-cli vitest.

| Rule | Test | Where |
|---|---|---|
| R1 | `console.spec.ts › the console's routes are offered at a node and at the root` (at A: `core.org.nodes`, `core.org.nodes.detail`, `core.org.assignments.new`, `core.org.assignments.edit`; a member at A1 gets none); kn-core `core_model::ui_routes::tests::console_routes_are_node_admin` | black-box; unit |
| R2 | `console.spec.ts › console views render at a node; other setup views do not` (`core.org.nodes` and `core.chrome.setup` `200` at A; an unmarked setup view `404 VIEW_NOT_FOUND`); `console.spec.ts › a node-admin route must name a node-admin view` (`viewNotNodeAdmin`; `nodeAdmin` on an `app` view is `notApplicable`); kn-core `core_authz::views::tests::setup_view_at_a_node_needs_node_admin` | black-box; unit |
| R3 | `console.spec.ts › hierarchies are read at a node and written at the root` (the seeded `core.org-tree` `200` at A; a `POST /api/ui-hierarchies` at A `403 ORG_NODE_READ_ONLY`); kn-core DB `records_it::reach::root_write_refuses_a_node_write` gains `ui_hierarchy` | black-box; DB |
| R4 | `console.spec.ts › definitions of the node-admin collections are served at a node` (`org-nodes` and `users` `200` at A, `users` with only 07 R17's fields; `profiles` `404 COLLECTION_NOT_FOUND`); kn-core `core_authz::collections::tests::definitions_follow_the_tree_table` | black-box; unit |
| R5 | `console.spec.ts › the orgNode token is checked where it stands` (a hierarchy level with it on `name` is `400 invalidToken`; on `id` of `org-nodes` it saves); kn-protocol `ui/conformance/relative-value/binding.json` (`orgNode` bound, missing, refused placements), run by kn-ui-core `relative::tests` and `@kn/blocks` `relative.test.ts`; core-views `relative::tests::org_node_placements` | black-box; conformance; unit |
| R6 | `console.spec.ts › the seeded tree starts at the binding node` (the `top` level's read with the token bound to A answers A alone; its children read answers A1 and A2); kn-ui-core fixture `render/models/kn.tree.org-top.json` (the token bound from the principal, the top row, the recursive level) | black-box; core fixture |
| R7 | `console.spec.ts › child counts at a node count only nodes in reach` (A's count by `parent` is 2; grouping by `parent` in `[root, B]` answers no group; `sum` and `groupBy=name` `400 INVALID_QUERY`; a member at A1 without the read `403`); kn-core `core_authz::node_admin::tests::org_node_aggregate_is_count_only` | black-box; unit |
| R8 | kn-ui-core fixture `render/models/kn.tree.search-stops-at-reach.json` (a hit whose walk meets a `404` ancestor is dropped; a hit under the top row is shown) | core fixture |
| R9 | `console.spec.ts › the node page's view is seeded` (render of `core.org.nodes.detail` at A names the four tabs' blocks); kn-core `package::tests::console_views_admit` (every seeded console view passes admission) | black-box; unit |
| R10 | kn-ui-core fixtures `render/models/kn.org-node-usage.node.json`, `…children.json` (the join; a child with no usage row), `…refused.json` (`403` → unavailable, health from status), `…meters.json` (default and explicit meters); kn-protocol `render-models/kn.org-node-usage.v1` validates each | core fixture |
| R11, R12 | kn-ui-core `models::org_node_usage::tests::health_table` (each step, first match wins, `r` from the setting and its default, a meter without a limit ignored, `limit` 0); fixture `render/models/kn.org-node-usage.health.json`; `@kn/blocks` `OrgNodeUsage.test.tsx › draws the served level and computes nothing` | unit; core fixture; web unit |
| R13 | kn-ui-core `controller::tests::served_label_survives_a_refused_include`; fixture `render/models/kn.record-list.served-label.json`; `console.spec.ts › assignments at a node carry their profile's label` (`include=profile` refused, the label served) | unit; core fixture; black-box |
| R14 | kn-ui-core `models::record_form::tests::{choices_from_a_named_list, choices_filter_locally, stored_value_outside_choices_keeps_label}`; core-views `props::tests::choices_from_is_a_literal_api_path`; kn-ui-core `egress::tests::choices_from_stays_in_the_workspace` | unit |
| R15 | `console.spec.ts › the assignment forms are seeded with the ceiling's choices` (the render of `core.org.assignments.new` names `/api/assignable-profiles`); fixture `render/models/kn.record-form.assignment-refused.json` (`PROFILE_NOT_ASSIGNABLE` and an ancestor's `QUOTA_EXCEEDED` at their pointers) | black-box; core fixture |
| R16 | kn-shell `mfe/setup/src/blocks/org/OrgNodeProvision.test.tsx › offers only templates the parent's type allows`, `› hides externalKey below the root`, `› posts one provision and opens the node`, `› shows errors at their pointers and does not retry` | web unit |
| R17 | `OrgNodeUsage.test.tsx › an offboarding node shows its level`; R11's table | web unit |
| R18 | kn-shell `src/chrome/UserMenu.test.tsx › the switch group is bounded and keeps the active one`, `› all places lists every assignment and filters`, `src/chrome/AssignmentDialog.test.tsx › a choice switches` | web unit |
| R19 | kn-shell `src/router/recordActions.test.tsx › work here shows only for a held assignment elsewhere`, `› several assignments ask which profile` | web unit |
| R20 | kn-apple `WorkspaceAuthTests › switch refreshes in place under the refresh lock`, `› step-up signs in with select_account`, `› invalid target changes nothing`, `› invalid grant ends the session`; `AppModelTests › a switch restarts the workspace session`; `UITests/SignInTests › switch in place` (fixture workspace) | kn-apple |
| R21 | kn-apple `UserMenuTests › switch shows only with several assignments`, `› the menu is bounded and all places searches` | kn-apple |
| R22 | kn-cli `src/auth/switch.test.ts › lists in the served order`, `› switches and stores`, `› invalid target exits 2`, `› step-up names login --select-account`; `src/auth/login.test.ts › select-account sends prompt=select_account` | kn-cli unit |
| R23 | review: R18–R22's tests assert the only id sent is one read from `GET /api/me/org-assignments`; 02's `switch.spec.ts` cases stay green | review; black-box |
| R24 | kn-protocol lint; `tagging.spec.ts › the open operations are exactly the expected set` (gains `GET /api/org-nodes/_aggregate`); `tree-parity.md` regenerated | protocol; black-box |
| R25 | `console.spec.ts › the console's reads at a node stay in reach` (each read the seeded views make, as the node admin at A, names no node, user or assignment outside A's subtree) | black-box |
| R26 | `console.spec.ts › the root sees the whole tree` (the top row is the root; the root's count by `parent` includes A and B) | black-box |
| C1–C8 | covered by the rules they cite | — |

## 7. Contracts touched

| Kind | Change |
|---|---|
| New | `openapi/core/org-admin.yaml`: `GET /api/org-nodes/_aggregate` (`x-kn-tree: subtree-admin`, `x-kn-agent` as `GET /api/org-nodes`); `schemas/ui/render-models/kn.org-node-usage.v1.schema.json`; the component descriptors `kn.org-node-usage` (`@kn/blocks`), `core.org-node-provision` (setup bundle) and `shell.org.work-here` (shell record action); settings `ui.org-console.usage-warn-ratio`, `ui.org-switcher.menu-items`; render fixtures and conformance cases of §6 |
| Changed | `schemas/ui/relative-value.v1.schema.json` (`$user`: `id` \| `orgNode`) and the copies it is bundled into (`ui-hierarchies.v1`, `list-view-filters.v1`, …, regenerated); `schemas/ui/render-fixture.v1.schema.json` (`principal.orgNode`); `kn.record-form`'s props (`fieldControls.<field>.choicesFrom`); `ui-views` config type (`nodeAdmin`); `ui-hierarchies` (`treeScope: root-write`); `errors.yaml` (`viewNotNodeAdmin`); `generated/tree-operations.json`, `generated/system-collection-trees.json`, `reports/tree-parity.md` (regenerated); kn-core's seeded `ui-hierarchies`, `ui-views`, `ui-routes` rows; `catalog/renderer-web.json` |
| Migrations | kn-core: `ui_view.node_admin`; `ui_hierarchy`'s `root-write` policies (05 R26) |

## 8. Docs to update

- This status line; `specs/p9/README.md` row 13; a note in 05 R23 and R24 and in 07 R34 pointing to
  R2–R4 (the implementation PR).
- `inventory/features.yaml`: `shell.org-console` `complete` with the cases and tests above.
- kn-shell `CLAUDE.md` (the console's blocks and record action, the bounded switcher) and
  `.claude/docs/bundles.md` (the provision block).
- kn-ui-core `CLAUDE.md` (`org_node_usage`, `choicesFrom`, the `orgNode` token, served labels).
- kn-apple `CLAUDE.md` (the in-place switch; `MenuActionTable`'s note on `shell.switch-assignment`).
- kn-cli `CLAUDE.md` and `docs/` (`kn auth switch`, `login --select-account`).
- kn-core `docs/ui-routes.md` (`ui-views.nodeAdmin`, the console's rows), `docs/authorization.md`
  (R7, R4), `.claude/docs/settings.md` (the two settings).
- `acceptance/org-tree/README.md` (p9/13's cases and what they need).

**Security paths** (`.github/security-paths.yaml`). Already listed and touched: `/kn-apple/` (R20,
R21), `kn-shell/src/router/recordActions.tsx` (R19), `kn-shell/src/views/CoreRuntimeProvider.tsx`
(the principal's `orgNode` handed to the core, R5), `/kn-cli/src/auth/` (R22),
`kn-core/crates/core-authz/` (R2's render admission, R4's definitions, R7's gate),
`kn-ui-core/crates/kn-ui-core/src/egress/` (R14's path), `kn-ui-core-wasm/` and `kn-ui-core-ffi/`
(only if the principal's shape changes at the boundary), `kn-protocol/openapi/core/org-admin.yaml`
(07's entry: R7). New entries, each with this spec and its reason:

- `kn-core/metadata/system/collections/ui-hierarchies.json`: its `treeScope` decides which bindings
  read and write tree definitions (R3);
- `kn-core/metadata/system/records/ui-views.json`: its `nodeAdmin` marks decide which setup views
  render below the root (R2).

Not listed, with the reason: `kn-shell/src/chrome/UserMenu.tsx` and `AssignmentDialog.tsx` (they
send an id the server re-checks; the token request is `src/auth/`'s), the setup block of R16 (one
command the server judges), and kn-ui-core's `models/org_node_usage.rs` and `relative.rs` (they
decide what a page shows of data the server already authorized, kn-ui-core `CLAUDE.md`).
