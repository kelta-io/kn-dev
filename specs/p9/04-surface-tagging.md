# P9.04 — Fail-closed surface tagging

> **Status:** ✅ Built in #1050 (stacked on p9/03's #1048). The org-tree suite with
> `KN_SLICES=p9/01,p9/02,p9/03,p9/04` passed 74 cases, failed none and skipped 148 on a local all-in-one test
> stack (all 8 of this slice's, and `switch.spec.ts`'s allow-list case with `/api/me/permissions`
> open). Craig decided
> §5 Q1–Q3 as recommended ("accept all three recommendations", 2026-12-13): the caller's own
> routes open as `self`, a person bound below the root may mint a PAT, and telemetry and mail and
> push logs stay `root-only`. The reviewer bot reviewed it at `06c3c5ea3` (4 blockers, 8 should
> fix, 7 nits); every finding is answered (§9). §10 lists what the build changed here.
> **Security slice:** it decides which operations a caller bound below the root reaches, at the
> edge and in kn-core (CLAUDE.md rule 10; §8 lists the new security paths). Craig reviews this
> spec and the implementation PR.
> **Repos:** kn-protocol (the tag, the lint, the generated table, the report), kn-sdk-rust
> (`kn-routes`: the table and its matcher), kn-edge (the guard), kn-core (`core-authz`: the gate);
> tests in kn-dev `acceptance/org-tree/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow). It starts once slice 03
> is built (README → Order and waves, wave 3).
> **Reference:** none ([`README.md`](README.md)): today's Kelta has no node inside a tenant. The
> pattern is spec p8/04 ([`../p8/04-agent-parity-guard.md`](../p8/04-agent-parity-guard.md)), the
> `x-kn-agent` tag on every operation, its rule in the JSON:API lint, a generated operations file
> and a generated report. This slice reuses each of those pieces (§3 → What already exists). Every
> claim about kn-dev was checked at `1945705aa`.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach. A
**binding** is the `(node, assignment)` a credential carries (02 R25); a **root binding** is one
whose node is the tenant's root, a **non-root binding** any other. "02 R28", "03 R34" and the like
are slices 02's and 03's rules. The **tag** is `x-kn-tree`. An **owner** is the package that serves
an operation, named exactly as the edge's route registry names a route's `owner`: `core` (kn-core's
`metadata/system/routes.json`), `kn-identity`, `kn-notify`, `kn-edge`, or `module:<id>` for a
derived module route (spec p4/06 C3).

## 0. Why

Slices 02 and 03 keep a non-root binding away from every surface the tree does not yet scope by
two hand-kept lists:

- kn-edge's `NON_ROOT_ROUTES` (02 R28, C12): 17 entries from 02, five record-route entries from 03
  (03 R34) and `GET /api/me/settings/*` from 08 (08 R10). Every other edge-verified route answers
  `403 ORG_NODE_NOT_ENFORCED`.
- kn-core's `Authenticator::signed_in_at_node` (03 R35, C13): the only way a handler admits a
  non-root binding, its callers listed by a scan test.

Both lists live in code, beside the contracts rather than in them. CLAUDE.md rule 7 says edge
routes come from the registry, never from a hand-kept list. Rule 9 says the contract comes first.
Neither list tells a reviewer, or slices 05–07, which operations are still closed and which slice
opens each one.

This slice moves the decision into the contract. Every operation states how the tree applies to it
(design call 7). The edge and core both read that statement from one file generated from the
contracts. An operation without the tag fails the lint, and an operation the file does not name is
refused. It opens no new surface by itself. The tags reproduce what 02, 03 and 08 already admit,
plus what §5 Q1 and Q2 decide. Slices 05–07 then open their surfaces by changing tag values.

## 1. Scope

Inventory row: `core.authz.org-reach` (stays `planned` after this slice; slices 05 and 06 finish
it, → §8).

- **kn-protocol:** the `x-kn-tree` tag and its schema, the tag on every operation (§2 → The tags,
  by file), the lint's new rule `tree`, the generated table `generated/tree-operations.json`, and
  `reports/tree-parity.md`.
- **kn-sdk-rust `kn-routes`:** `tree::TreeTable`, the table's parser and its one matcher, used by
  the edge and core.
- **kn-edge:** the guard decides by the table. `NON_ROOT_ROUTES` is deleted.
- **kn-core:** the tree gate, a router layer that refuses a non-root binding on a `root-only`
  operation before any handler runs. `signed_in_at_node` and its scan list are deleted.

No gate suite moves.

## 2. Behavior

**Reference** names where each rule comes from: the README's design calls (DC), slices 02, 03, 08,
or spec p8/04, whose machinery this slice reuses.

### The tag

| # | Rule | Reference |
|---|---|---|
| R1 | **Every operation carries `x-kn-tree`.** This covers each operation of every OpenAPI document under `kn-protocol/openapi/core/`, `identity/`, `notify/` and `modules/`, JSON:API or not (the OIDC endpoints, webhooks, the module JWKS and notify's public pages included). It also covers the channel `realtime` of `asyncapi/realtime.v1.yaml`, whose one operation is the socket's `GET` handshake. The JSON:API lint's new rule `tree` fails a tagless operation and names its file, method and path. `openapi/internal/`, `openapi/external/`, `openapi/common/` and `openapi/identity/internal.yaml` (kn-identity's internal listener) are out of scope: their operations are not reachable through the edge. Their bindings follow 03 R38 and R39. | DC 7; p8/04 R1 |
| R2 | **The tag's shape.** `x-kn-tree` is an object with the members `scope`, `until` and `detail`, and nothing else (`schemas/tree/tree-tag.v1.schema.json`; the lint validates against it). `scope` is required and is one of five values: <br>• `reach`: the operation reads or writes node-scoped data, limited to the binding's reach by the data plane (03). A `reach` operation on records also answers to the collection's `treeScope`: a `root` collection still refuses a non-root binding (03 R13, R36). <br>• `self`: the operation is limited to the caller's own principal and binding: their sessions, factors, consents, tokens and preferences, and what their own profile, settings and node path give them (the manifest, the message catalog, `/api/me/settings`, which resolve at the bound node, 08 R10). It never reads or changes another user's rows or any node's records. <br>• `subtree-admin`: the operation administers nodes, users or assignments strictly below the binding's node (DC 9). Its handler checks the target. Slice 07 adds the first ones. <br>• `root-only`: only a root binding may call it. <br>• `public`: the operation takes no caller credential, so the tree does not apply. <br>`until` names the slice that will open a `root-only` operation (`p9/NN`). `detail` is optional free text. | DC 7; p8/04 R2 |
| R3 | **The tag agrees with the operation's other tags.** The lint refuses each of these: <br>(a) an `x-kn-caller` of `public` or `anonymous` without `scope: public`, or `public` with any other caller (an operation without `x-kn-caller`, such as an OIDC endpoint, may be `public` or `self`); <br>(b) an `x-kn-caller: platform` operation that is not `root-only`. A platform admin acts only with a root binding (02 R25); <br>(c) an operation whose `x-kn-agent.reason` is `module-principal` and that is not `root-only`. A module's service principal holds a root assignment (DC 8); <br>(d) `until` on any scope but `root-only`, or `until` naming a slice that is not in `schemas/tree/tree-state.json`'s `pendingSlices` (R5); <br>(e) `reach` or `subtree-admin` on an operation whose owner is not in `tree-state.json`'s `enforcingOwners` (R5). | DC 7, DC 8; 02 R25, R28 |
| R3a | **Every non-`public` operation sits behind a route the edge verifies.** `tree-parity.mjs --check` (R7) matches each entry that is not `public` against the registry routes of its owner (kn-core's `metadata/system/routes.json`, each `kn-protocol/modules/*/package/routes.json`, and each in-tree module's `module-routes.json` as core derives it), with R9's rule. The most specific matching route must not be `auth: public`. The only exceptions are listed in `tree-state.json`'s `selfVerifying`: `self` operations whose owner verifies the bearer itself and reads nothing of the tree (02 R25): kn-identity's `GET`/`POST /userinfo` and `POST /auth/password/change`. So no operation can land only on kn-identity's public catch-all `identity.tenant` (`/**`), where the edge checks no binding and kn-identity ignores `nid`. | 02 R25, C12 |
| R4 | **The values follow the table below** (→ The tags, by file). The table opens nothing beyond 02's, 03's and 08's lists and §5 Q1–Q2's answers. Every route those lists admit when this slice is built is `reach` or `self` here, and every other operation is `root-only` or `public`. Three `self` operations are on none of the lists: `userinfo` (`GET`, `POST`) and `auth/password/change`. They sit on kn-identity's public edge route, where no list ever applied, and kn-identity verifies their bearer (02 R25, R3a). `OPTIONS` is no longer admitted on identity's `self` routes, as the old any-method entries did: a CORS preflight carries no credential, so it never reaches the guard. | 02 R28, 03 R34, 08 R10 |
| R5 | **`schemas/tree/tree-state.json` holds three lists the lint and `tree-parity.mjs` read.** <br>• `enforcingOwners`: the owners that enforce the reach themselves. Today that is `core` alone; 03 bound core's transactions to the node. An owner joins the list in the PR of the slice that makes it enforce the reach. Slice 06 adds `module:kn-files` and kn-mcp's. Slice 07 adds `kn-identity` before it tags any identity operation `subtree-admin`. Every other owner ignores `nid` (02 C12), so it may serve only `self`, `root-only` and `public` operations. `self` needs no enforcement by the owner: the owner already scopes these operations to the user, as 02 R28 relied on. <br>• `selfVerifying`: R3a's exceptions, each with its reason. <br>• `pendingSlices`: the Phase 9 slices that still have operations to open: `p9/05`, `p9/06`, `p9/07`, `p9/09`. A slice's implementation PR removes itself. From then on the lint fails any operation still tagged `until` that slice, so a slice cannot finish with an operation it was meant to open left closed. It either opens the operation or retags it with its reason. | README → Order and waves |

### The table and the report

| # | Rule | Reference |
|---|---|---|
| R6 | **The lint writes `generated/tree-operations.json`.** It holds every tagged operation, sorted, each as `{owner, base, tenant, pattern, method, operationId, file, tree}`: <br>• `owner` comes from the file, as the registry names it: `openapi/core/` and the realtime channel give `core`, `identity/` gives `kn-identity`, `notify/` gives `kn-notify`, `modules/oauth-protected-resource.yaml` gives `kn-edge` (its handler), and every other `modules/<id>.yaml` gives `module:<id>`. <br>• `base` is `root`, or `issuer` for the server `{issuer}` and identity's `/{slug}/…` paths. <br>• `tenant` is whether the path starts at a tenant slug. <br>• `pattern` is the server's path after the slug joined with the operation's path, with each `{name}` kept and no trailing `/`: `/api/{collection}/{id}`, `/claim-links`, `/modules/kn-files/attachments/{id}`, and kn-mcp's `/` as `/modules/kn-mcp`. <br>• The realtime entry is built from the channel, not from its send and receive operations: `pattern` from `channels.realtime.address` (`/ws/realtime`), `method` `GET` (the WebSocket handshake), `operationId` `realtimeSocket`. <br>• `tree` is the tag as written. <br>`--check` fails when the file is stale, as it does for p8/04's two files. | p8/04 R6 |
| R7 | **`node kn-protocol/scripts/tree-parity.mjs` writes `reports/tree-parity.md`**, and `--check` fails when the report is stale. kn-protocol's `check` runs it after the lint. The report is generated from `tree-operations.json` and `generated/system-collection-trees.json` (R8), and holds: <br>• the counts by scope and owner; <br>• a table by owner and file with each operation's scope and `until`; <br>• **Pending, by slice**: for each slice of `pendingSlices`, the operations it is to open. This is the work list for slices 05–07 and 09; <br>• the system collections and their `treeScope`. A `reach` records operation reaches a collection only when its `treeScope` is not `root` (03 R13); <br>• one line on what a non-root binding reaches today: the `reach` and `self` operations, minus `root` collections. <br>Its `--check` also runs R3a's registry check. | p8/04 R9 |
| R8 | **core-model's existing generator test also writes `generated/system-collection-trees.json`.** The test that writes `system-collection-agents.json` (p8/04 R9) also writes every system collection with its `treeScope` (03 R13), the kernel's six included. It fails when either file is stale, and `monorepo/affects.toml` already makes `kn-core/metadata/system/**` affect kn-protocol's check (p8/04 R10). | p8/04 R9, R10 |

### One matcher, in `kn-routes`

| # | Rule | Reference |
|---|---|---|
| R9 | **`kn_routes::tree::TreeTable` parses `tree-operations.json`** and answers with one matching function: <br>• `scope_of(owner, base, method, rest)`: the question the edge and core both ask (R11, R14); `rest` is the request's segments after the base and the slug. It answers the tag of the one most specific matching entry, or `None`. It asks only entries whose path starts at a tenant slug (`tenant: true`): a tenantless route carries no binding. `public` does not admit a non-root binding: no credential is verified on a public route, so it never reaches a guard, and R3a keeps a public entry off verified routes; <br>• `entry_of_shape(owner, method, template)`: the exact-shape lookup R16 (a) uses in core's test, never at runtime. <br>• `HEAD` takes its `GET`'s entry, unless the table has an explicit `HEAD` entry for the path (the module JWKS, notify's unsubscribe page), which wins. An explicit `HEAD` and a derived one are never a tie. <br>• `OPTIONS` has no entry, so it is never admitted. It carries no credential, so it never reaches a guard. <br>• A `{name}` segment matches exactly one non-empty segment that does not start with `_`, so `/api/{collection}` never matches `/api/_search` (03 C14's rule, kept). <br>• When several entries match, the most specific wins: at the first segment where they differ, a literal beats a parameter. <br>The table refuses to load when two entries of one owner and method match the same path with equal specificity. The parser fails on an unknown member or scope, so a binary never runs on a table it misreads. | rule 7; 03 C14 |
| R10 | **The edge and core embed the same file.** Each includes `kn-protocol/generated/tree-operations.json` at compile time, through a link listed in `monorepo/symlinks.txt`. `monorepo/affects.toml` makes the file affect `kn-edge-core` and `core-authz`. A platform version is one commit (CLAUDE.md → Releases), so the edge and core never disagree on a tag. | ops/monorepo D6 |

### The edge

| # | Rule | Reference |
|---|---|---|
| R11 | **The edge admits a non-root binding exactly where the table does.** After a credential and its binding are verified, and before the route check (where 02 R28's guard runs today): <br>• a root binding passes; <br>• a non-root binding passes when `scope_of(route.owner, route.base, method, rest)` answers `reach`, `self` or `subtree-admin` for the registry route the request matched; <br>• otherwise (a `root-only` entry, or no entry at all) it answers `403 ORG_NODE_NOT_ENFORCED`. <br>This holds on every edge-verified route: `required`, `optional` and `guest`, the realtime socket and module routes included. The entry must be of the matched route's owner (`route.owner`, the registry's own field). So `/api/notify/push-devices`, a `kn-notify` route, never takes core's `/api/{collection}/{id}`. | 02 R28; 03 R34, C14 |
| R12 | **`NON_ROOT_ROUTES` is deleted**, with `tree_guard::Entry` and its slice-named test. `tree_guard` keeps only the call into `TreeTable` and its log reason `org-node-not-enforced`. A module route whose module ships no operations in kn-protocol has no entry, so the edge refuses it to a non-root binding. This covers every out-of-tree module (kn-billing and later ones), until slice 06 lets a module's route declaration state its scope (§4). | rule 7; 02 C12 |
| R13 | **The edge is never more permissive than the tags.** Every route the old list admitted is admitted by a `reach` or `self` entry. Every other operation of the table is refused unless its scope admits it. Both are tested by method and path against the generated table, not against a copy. | 02 R28 |

### kn-core

| # | Rule | Reference |
|---|---|---|
| R14 | **Core refuses a non-root caller on `root-only` before any handler runs.** The tree gate is the outermost layer of core's `/{slug}/…` routes in `routes.rs`. It wraps `operation_plans::consume::layer` and every other route layer, so a refused request reserves no operation plan and runs no extractor. The gate does not wrap `/internal/**`, `/actuator/**` or the tenantless JWKS, which share the router. For each request, the gate: <br>• verifies the `Kn-Assertion` with the verifier `Authenticator::tenant` uses; <br>• asks the table with the **concrete path**, exactly as the edge does: `scope_of(owner, Base::Root, method, rest)`, with `rest` the segments after `/{slug}`, each percent-decoded as the handlers' `Path` extractors see it (so `%5Faggregate` is still `_aggregate`). The owner is `core`, except under `/{slug}/modules/<id>/…`, where it is `module:<id>` (core's module catch-all forwards there, R16). The router's template is never used: a literal contract operation that core serves through a generic template (`/api/credentials` through `/{slug}/api/{collection}`) keeps its own tag; <br>• answers `403 ORG_NODE_NOT_ENFORCED` for a non-root binding when the answer is not `reach`, `self` or `subtree-admin`, and otherwise runs the rest of the request inside its admission of that binding (a task-local, R15). <br>A request with no assertion, with an assertion that carries no binding (a guest's `tid`-only assertion), or with a root binding, passes untouched. An assertion that fails verification also passes, and the handler answers `401` as it does today: the gate only refuses. | DC 7 |
| R15 | **The assertion's verification keeps a second key.** `Authenticator::tenant` and `asserted_tenant` are the one place core verifies an assertion; `signed_in`, `RecordGate::identify` (records and module routes), the `/api/tenants` handlers, concurrency and plan consumption all reach it. They refuse a non-root binding (`403 ORG_NODE_NOT_ENFORCED`) unless the request runs inside the gate's admission of that binding's tenant and assignment. A route mounted without the gate therefore still refuses a non-root caller (fail closed). `signed_in_at_node` (03 C13) is deleted, with its scan test: the tag decides, and a second hand-kept list would drift from it. | 03 R35, C13 |
| R16 | **Core's routes and the table agree both ways.** `kn_core::routes::tests::routes_and_table_agree` takes core's route table (the `route_table` snapshot's `/{slug}/…` entries) and the table's `core` entries: <br>(a) each route template has an entry of exactly its method and shape (parameter names blanked, `kn_service::RouteEntry`'s shape), so a literal route is never answered by a parameterised entry; <br>(b) the two catch-alls are named, not matched: `/{slug}/modules/{*rest}` is looked up as `module:<id>` (R14), and `/{slug}/hooks/{*flow}` takes `POST /hooks/{flow}` (`public`); <br>(c) each `core` entry, with its parameters filled, is routed by core's router to a served route (a literal operation may be served by a generic template, R14). <br>There is no other exception. The routes core serves without a contract operation get one in this PR (rule 9), tagged `root-only`. At `1945705aa` these are the five `/{slug}/api/tenants` routes (core-authz `api.rs`), `GET /api/bulk-jobs` and `DELETE /api/tenant-modules/{id}`. The edge would otherwise match each to a `reach` record operation. | rule 9; p8/06 R1 (`agent_tier_matches_the_contract`) |
| R17 | **The answer stays `403 ORG_NODE_NOT_ENFORCED`** (02 R28), from the edge and from core alike. Its description in `errors.yaml` changes to "the operation is `root-only` for this binding (`x-kn-tree`)". There is no new code: a client acts the same way on both (switch to a root assignment, 02 C16's "Choose where to work"). | 02 R28, C16 |
| R18 | **A delegated token and a PAT carry their binding** (02 R25, DC 8), so the gate applies to them as to a session's access token. A module's own service principal holds a root assignment, so its calls pass. | DC 8; 02 R25 |
| R19 | **A root binding is unchanged everywhere** (03 R37): every route, every collection, `platform_admin`. | 03 R37 |

### The tags, by file

The review surface for Craig, as in p8/04: the implementer applies this table, and a row that does
not fit an operation is raised in the PR. Every operation not listed with another value is
`root-only` with no `until` (DC 7: config, modules, the vault, setup, platform-facing admin).
"Q1"/"Q2" mark the values that follow §5's decisions.

| File | Operations | Tag |
|---|---|---|
| `core/records.yaml` | `GET`, `POST /api/{collection}`; `GET`, `PATCH`, `DELETE /api/{collection}/{id}` | `reach` (03 R34) |
| `core/records.yaml` | `_aggregate`, `_history` (both), `_history/{version}`, `_diff`, `_revert` | `root-only` `until: p9/05` |
| `core/me.yaml` | `GET /api/me`, `GET /api/me/org-assignments` | `self` (02 R28) |
| `core/me.yaml` | `GET /api/me/permissions` | `self` (Q1) |
| `core/settings.yaml` | `GET /api/me/settings`, `GET /api/me/settings/{key}` | `self` (02 R28, 08 R10) |
| `core/settings.yaml` | `/api/me/setting-values` and `/{id}`, every method | `self` (Q1) |
| `core/ui.yaml` | `GET /api/ui/manifest`, `/api/ui/messages`, `/api/ui/safe/manifest`, `/api/ui/safe/messages` | `self` (02 R28: the shell's boot loads) |
| `core/ui.yaml` | `/api/me/list-views`, `/api/me/ui-menus` and their `/{id}`, every method | `self` (Q1) |
| `core/ui.yaml` | `POST /api/ui/safe/entries`, `GET /api/ui/safe/views/{name}` | `root-only` |
| `core/tokens.yaml` | `/api/me/tokens` and `/{id}`, every method | `self` (Q2) |
| `core/tokens.yaml` | `/api/admin/users/{userId}/tokens…` | `root-only` `until: p9/07` |
| `core/collections.yaml` | the two `GET`s | `root-only` `until: p9/05` (a non-root UI needs collection metadata to render records) |
| `core/search.yaml` | `GET /api/_search` | `root-only` `until: p9/05` |
| `core/metrics.yaml` | all | `root-only` `until: p9/05` |
| `core/views.yaml` | `GET /api/ui-views/{name}/render` | `root-only` `until: p9/05` |
| `core/flow-runs.yaml`, `launchable-flows.yaml`, `approvals.yaml`, `bulk-jobs.yaml`, `documents.yaml` (but `document-previews`), `module-actions.yaml`, `module-action-calls.yaml`, `operation-plans.yaml`, `agent-views.yaml` | all | `root-only` `until: p9/06` (flows, jobs, approvals and module surfaces get a node there) |
| `core/oidc-provider-discoveries.yaml` | `POST` | `root-only` `until: p9/09` (providers bound to a node) |
| `core/audit.yaml`, `platform-admin.yaml`, `platform-credentials.yaml`, `tenant-settings.yaml`, `tiers.yaml`, `module-versions.yaml` `admin/*`, `config.yaml` `admin/tenants/*` | all | `root-only` (R3 (b)) |
| `core/module-events.yaml` `POST module-events`, `module-tasks.yaml` (but `tenant-module-health-checks`), `module-quota-consumptions.yaml`, `port-calls.yaml` | all | `root-only` (R3 (c)) |
| `core/config*.yaml`, `credentials.yaml`, `tenant-modules.yaml`, `module-versions.yaml` (tenant), `module-events.yaml` dead letters, `sandboxes.yaml`, `settings.yaml` `admin/*`, `search.yaml` `admin/*`, `formulas.yaml`, `views.yaml` `ui-view-validations`, `documents.yaml` `document-previews`, `module-tasks.yaml` `tenant-module-health-checks` | all | `root-only` (DC 7). Node settings writes stay here (08 A3); slice 07 decides node admins' `nodeAdminEditable` writes (08 Q2) |
| `core/` the new operations of R16: `/api/tenants`, `GET /api/bulk-jobs`, `DELETE /api/tenant-modules/{id}` | all | `root-only`; `GET /api/bulk-jobs` `until: p9/06` |
| `core/webhooks.yaml`, `core/modules.yaml` (the JWKS) | all | `public` |
| `asyncapi/realtime.v1.yaml` channel `realtime` | the handshake | `root-only` `until: p9/05` (02 R32) |
| `identity/device-sessions.yaml`, `mfa-factors.yaml`, `federated-identities.yaml`, `app-consents.yaml`, `account.yaml` | all (`device-approvals`, `user-sign-outs` and `auth/password/change` included) | `self` (02 R28, R25) |
| `identity/oidc.yaml` | `GET`, `POST /{slug}/userinfo` | `self` (02 R25: identity's own bearer route) |
| `identity/oidc.yaml` | every other operation | `public` |
| `identity/headless.yaml` | all | `public` |
| `identity/admin.yaml` | all (invitations, password resets, unlocks, email verifications, claim links, delivery work) | `root-only` `until: p9/07` |
| `identity/connected-apps.yaml` | all | `root-only` |
| `notify/push.yaml` | `/api/notify/push-devices` and `/{id}`, every method | `self` (Q1) |
| `notify/push.yaml` `push-messages`, `notify/email-messages.yaml` | all | `root-only` (Q3) |
| `notify/public-pages.yaml` | all | `public` |
| `modules/kn-files.yaml`, `modules/kn-mcp.yaml` | all | `root-only` `until: p9/06` |
| `modules/kn-observability.yaml` | all | `root-only` (Q3) |
| `modules/oauth-protected-resource.yaml` | all | `public` |

Q1's `self` operations on kn-notify need a registry route of their own for the edge to match by
owner: `notify.api` (`/api/notify/**`) already covers them, so no route changes. They are `self`
because kn-notify already limits each one to the caller's own devices (p8/04 tags them
`caller-credential`).

## 3. Deliberate changes

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| The JSON:API lint, its per-rule fixtures, its generated files and `--check` | `kn-protocol/scripts/jsonapi-lint.mjs` and `.test.mjs` | the rule `tree` (R1–R3) and `tree-operations.json` (R6). The lint already walks the module-route files for `agent`; `tree` walks every in-scope operation the same way |
| A tag schema validated by ajv, closed enums, a data file of areas | `schemas/agent/agent-exposure.v1.schema.json`, `security-areas.json` | `schemas/tree/tree-tag.v1.schema.json`, `tree-state.json` |
| The generated surface and report, with `--check` | `scripts/agent-surface.mjs`, `reports/agent-parity.md` | `scripts/tree-parity.mjs`, `reports/tree-parity.md` (R7) |
| core-model's generator test for system collections | `package::tests::system_collection_agents_are_generated` | `system-collection-trees.json` (R8) |
| A service that embeds a generated contract file, with a test that its routes equal the contract's | kn-identity `routes::AGENT_TIERS`, `agent_tier_matches_the_contract` | R10, R16 |
| The edge's binding check, its `403` and its log reason | kn-edge `pipeline::bound`, `tree_guard` | R11, R12, R17 |

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Five scopes, not DC 7's three.** `self` and `public` are added. | no | `self` names what 02 R28 already opened (the caller's own routes) without calling it `reach`, which means node-scoped data. `public` makes R1 total: an OIDC endpoint or a webhook has no binding to check, and saying so is checkable (R3 (a)). |
| C2 | **`until` and `pendingSlices`.** A `root-only` operation names the slice that opens it, and a built slice cannot leave one behind (R3 (d), R5). | no | It turns the report into slices 05–07's work list, as p8/04's "→ p8/05" column did, and the lint enforces it. Slices 05–07 change tag values, add operations and remove themselves from `pendingSlices`; none adds a scope. Slice 07's `subtree-admin` on `users`, `org-nodes` and `org-assignments`, which today go through the generic `/api/{collection}` entry, takes literal operations in the contract (`GET /api/org-assignments`, …), which R14's concrete match prefers. Whether 03's collection rule (`treeScope: root`) gains a value for them is 07's call on 03's vocabulary, not on this one. |
| C3 | **`enforcingOwners`.** `reach` and `subtree-admin` are allowed only on owners that enforce the reach (R3 (e), R5). | no | 02 C12's reason for the edge list was that every service but core ignores `nid`. This keeps that fact as data the lint checks: slice 06 cannot tag a kn-files route `reach` before kn-files enforces it without also adding kn-files to the list, in the same reviewed file. |
| C4 | **The edge reads the tags, not the registry.** The registry stays the edge's one source of routes (rule 7). Which binding may use an operation comes from the generated table. | no | Registry routes are coarse: core's `/api/**` covers 200 operations with different scopes. A `tree` member per registry route would need a "the upstream decides" value for core, and a second hand-kept statement beside the tags. The table is generated from the contracts, and nobody keeps it by hand. |
| C5 | **Core and the edge ask the same question.** Both match the concrete path to the most specific entry (R9, R11, R14). R16 keeps core's routes and the table in step. | no | A template lookup in core would answer a literal operation served by a generic route (`/api/credentials`) with the generic route's `reach` (reviewer bot B1). One matcher means one answer. |
| C6 | **`signed_in_at_node` is deleted** (R15). | no | The tag is the one declaration. The second key that stays, `Authenticator::tenant` checking the gate's admission, guards against a missing layer, not a wrong tag. Tags are guarded by review (R6's file is a security path, §8) and by the black-box sweep (§6). |
| C7 | **Seven served routes get contract operations** (R16). | no (they exist; the contract describes them) | Rule 9. Without them they are gaps between core's router and the table, which the edge would match to a record operation. |
| C8 | **Q1's and Q2's caller routes open to a non-root binding** (§5 Q1, Q2, decided). | yes | §5. |

### The shape

**kn-routes.**

```rust
pub mod tree {
    pub enum Scope { Reach, OwnSelf, SubtreeAdmin, RootOnly, Public }  // serde: reach, self, …
    impl Scope { pub fn admits_non_root(self) -> bool; }               // reach, self, subtree-admin
    pub struct TreeTable { /* entries by (owner, method) */ }
    impl TreeTable {
        pub fn parse(json: &str) -> Result<Self, String>;              // R9: unknown member, scope or a tie refuses
        pub fn scope_of(&self, owner: &str, base: Base, method: Method, rest: &[&str]) -> Option<Scope>;
        pub fn entry_of_shape(&self, owner: &str, method: Method, template: &str) -> Option<&Entry>; // R16 (a), tests only
    }
}
```

**kn-edge.** `tree_guard::admits(binding, tenant, route, verb, rest)` becomes
`binding.is_root(tenant) || TREE.scope_of(&route.owner, route.base, verb, rest).is_some_and(Scope::admits_non_root)`
(`route.owner` is the registry's field: `core`, `kn-notify`, `module:<id>`, …).
`TREE` is a `LazyLock<Result<TreeTable, String>>` over the embedded file. `Edge::new` asks for it
(`tree_guard::table()?`), so an edge whose table does not load refuses to start and every edge
test catches it; `admits` answers `false` below the root if it ever ran without one.

**kn-core.** `core_authz::tree_gate::{layer, TreeGate, Admitted, table}`. `routes.rs` applies, in
order, the plan layer, the per-tenant concurrency limit and `layer`, so the gate is the
outermost layer of every route; it acts only on a route whose template starts `/{slug}/` (R14).
`Admitted` (the tenant and the assignment of the binding it let in) is a private
`tokio::task_local!` the gate sets around the rest of the request, which R15 reads in
`Authenticator::tenant` and `asserted_tenant`; nothing outside `tree_gate` can set it. kn-core's
`service()` refuses to start when the table does not load.

## 4. Not in this slice

| Item | Where |
|---|---|
| Opening any surface beyond R4 | slices 05 (`until: p9/05`), 06, 07, 09 |
| A module route declaring its own scope (`module-routes.json` gains `tree`, the module SDK carries the node) | slice 06. Until then every out-of-tree module's routes are refused to a non-root binding (R12) |
| A tree gate in kn-identity, kn-notify, kn-files | the slice that adds the owner to `enforcingOwners` (R5): 06 for kn-files, 07 for kn-identity. Until then they serve no `reach` operation, and the edge is their guard, as it was under 02 R28 |
| Tagging internal routes | not planned: internal operations are not reachable through the edge; 03 R38–R39's scan tests govern their bindings |
| `/api/me/permissions` reflecting `treeScope` | not here: it answers the assignment's profile grants, as today. A grant on a `root` collection is still refused by 03 R36 at a node. How the shell presents unreachable areas is slice 13's |
| A client-visible hint of `until` on the `403` | not planned: a client acts the same way whether the operation opens later or never (R17) |

## 5. Questions for Craig

Product calls only, each with a recommendation. Design calls are made above. All three are decided
as recommended: Craig, 2026-12-13, "accept all three recommendations".

1. **Q1 — Open the caller's own routes that 02 left closed?** ✅ Decided as recommended (Craig,
   2026-12-13): open now as `self`. 02 R28 admitted only the shell's
   boot loads and kn-identity's per-user routes. A person bound at a customer node still cannot
   read their own permissions (`GET /api/me/permissions`), keep personal list views and menu
   favourites (`/api/me/list-views`, `/api/me/ui-menus`), set their own preferences
   (`/api/me/setting-values`), or register a phone for push (`/api/notify/push-devices`). Each
   reads or changes only the caller's own rows, the same at every node. Running a list view still
   goes through the records routes and their reach. **Recommendation: open them now as `self`.**
   The shell needs them for a node-bound person to work normally, and closing them protects
   nothing.
2. **Q2 — May a person bound below the root mint a personal access token?** ✅ Decided as
   recommended (Craig, 2026-12-13): yes, `self`. A PAT is bound to the
   assignment it was minted under (02 R25), carries the same reach, and dies with the assignment
   or its node (02 R25, R34). Until slice 07, only a root admin can list or revoke another user's
   PATs (`/api/admin/users/{userId}/tokens`, `until: p9/07`). **Recommendation: yes, `self`.** A
   PAT can do nothing its owner's session cannot, and the binding check already ends it.
3. **Q3 — Do telemetry and mail and push logs stay root-only through Phase 9?** ✅ Decided as
   recommended (Craig, 2026-12-13): yes, `root-only` with no `until`.
   `kn-observability`'s logs, requests and metrics, and kn-notify's email and push message logs,
   hold rows with no node: spans carry `kn.org_node.id` only from slice 06, and usage per node
   arrives with slice 11. **Recommendation: yes, `root-only` with no `until`.** A provider's
   per-customer view of these comes from slices 11 and 13's console, built on node-tagged rows,
   not from opening the raw logs to a node.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/tagging.spec.ts`, tagged `forSlice('p9/04')`, on
03's fixture (`support/reach.ts`: one person holding System Administrator at A, so a refusal there
is the tree's, not the profile's). The sweep cases read `kn-protocol/generated/tree-operations.json`
in place: the generated table is the expectation, so a tag change changes the test with it.

| Rule | Test | Where |
|---|---|---|
| R1 | `jsonapi-lint › tree › an operation without x-kn-tree fails` (a JSON:API op, an OIDC op, a module route, the realtime channel) | `kn-protocol/scripts/jsonapi-lint.test.mjs` |
| R2 | `jsonapi-lint › tree › an unknown scope fails; an extra member fails` | same |
| R3a | `tree-parity › a non-public entry on a public registry route fails` (a fixture identity operation on `identity.tenant`), `› a selfVerifying entry passes`; `--check` on the real registry | `kn-protocol/scripts/tree-parity.test.mjs`; CI Protocol job |
| R3 | `jsonapi-lint › tree › public with a member caller fails`, `› a platform operation must be root-only`, `› a module-principal operation must be root-only`, `› until on reach fails; until naming a slice not pending fails`, `› reach on an owner that does not enforce fails` | same |
| R4 | case `tagging.spec.ts` "the open operations are exactly the expected set" (every `reach` and `self` entry of the table against the list R4 and Q1–Q2 give, by owner, method and pattern), "the former allow-lists are admitted"; kn-edge `tree_guard::tests::every_former_entry_is_admitted` (02's 17, 03's five, 08's one; an any-method entry by `GET`, `POST` and `DELETE`, each on a concrete path) | black-box; kn-edge unit |
| R5 | `jsonapi-lint › tree › tree-state lists parse; removing a pending slice fails its until` | kn-protocol test |
| R6 | `jsonapi-lint › the tree operations carry owner, base, tenant and pattern` (core's `core`, the edge's `kn-edge`, kn-mcp's `/modules/kn-mcp`, the realtime entry from its channel); `--check` on a stale file fails | kn-protocol test; CI Protocol job |
| R7 | `tree-parity › writes counts, files, pending by slice and collections`; `--check` stale fails | `kn-protocol/scripts/tree-parity.test.mjs` |
| R8 | `core_model::package::tests::system_collection_agents_are_generated` (now also the trees file) | kn-core unit |
| R9 | `kn_routes::tree::tests::parses_the_generated_table`, `most_specific_wins`, `parameter_never_matches_underscore`, `head_takes_get`, `explicit_head_wins`, `options_has_no_entry`, `a_tie_refuses_the_table`, `unknown_scope_refuses_the_table` | kn-sdk-rust unit |
| R10 | `kn_routes::tree::tests::parses_the_generated_table` (the real file); `scripts/test_affected.py › tree operations affect the edge and core`; `monorepo` symlink check | unit; tooling |
| R11 | kn-edge `tree_guard::tests::admits_by_the_contract_tag`, `unmatched_is_refused`, `owner_limits_a_match` (`/api/notify/push-devices/x` never takes core's entry), `realtime_and_module_routes_follow_their_entries`, `core_routes_use_the_owner_core`; `pipeline::tests::the_pipeline_refuses_a_non_root_binding_by_tag`; cases "every root-only operation is refused off the root", "a refused write changes nothing" (the edge answers it) | kn-edge unit; black-box |
| R12 | kn-edge `tree_guard::tests::a_module_without_entries_is_refused`; the deleted `every_entry_names_its_slice` | kn-edge unit |
| R13 | kn-edge `tree_guard::tests::every_former_entry_is_admitted`, `every_root_only_entry_is_refused` (a concrete path for each `root-only` entry of the real table) | kn-edge unit |
| R14 | kn-core `core_authz::tree_gate::tests::root_only_refused_before_the_handler` (a handler that records a call is never called), `a_literal_operation_keeps_its_tag_through_a_generic_route` (`GET /api/credentials` is refused at a node), `module_catch_all_asks_the_module_owner`, `gate_runs_before_plan_consume` (a refused request with `Kn-Operation-Plan` reserves nothing), `admits_reach_self_and_subtree_admin`, `no_binding_passes_through` (a guest's `tid`-only assertion), `a_bad_assertion_passes_to_the_handler`, `internal_routes_are_not_gated` | kn-core unit |
| R15 | kn-core `core_authz::caller::tests::tenant_needs_the_gate_for_a_non_root_binding`, `asserted_tenant_needs_the_gate_for_a_non_root_binding` (a router without the layer refuses on `signed_in`, a record route and a module route); the deleted `scan::signed_in_at_node_callers` | kn-core unit |
| R16 | kn-core `routes::tests::routes_and_table_agree` ((a), (b), (c)) | kn-core unit |
| R17 | case "every root-only operation is refused off the root" (the code); kn-protocol `org-tree-contract.test.mjs` (the description) | black-box; kn-protocol test |
| R18 | case "a personal access token minted at a node keeps its binding" (Q2); kn-core `tree_gate::tests::delegated_token_takes_its_binding` | black-box; kn-core unit |
| R19 | case "the root binding is unchanged"; kn-core's existing suites | black-box |
| C1–C3 | as R2, R3, R5 | — |
| C4, C5 | as R9–R11, R14, R16 | — |
| C6 | as R15 | — |
| C7 | as R16; `acceptance/api` JSON:API conformance (the new operations join `jsonapi-operations.json`) | — |
| C8 | case "the caller's own routes admit a non-root binding" (Q1, Q2) | black-box |

The 02 case `switch.spec.ts › a non-root binding passes only the allow-list` expects
`/api/me/permissions` to answer `403`. Under Q1 it answers `200` once p9/04 is built, so the case
makes that one expectation depend on `sliceBuilt('p9/04')` (changed in this spec's PR).

## 7. Contracts touched

| Kind | Files |
|---|---|
| New | `kn-protocol/schemas/tree/tree-tag.v1.schema.json`; `schemas/tree/tree-state.json` (`enforcingOwners: ["core"]`, `selfVerifying` (R3a's three kn-identity operations), `pendingSlices: ["p9/05", "p9/06", "p9/07", "p9/09"]`); `generated/tree-operations.json`; `generated/system-collection-trees.json`; `scripts/tree-parity.mjs` and its test; `reports/tree-parity.md`; `openapi/core/` operations for R16's seven served routes without one (`/api/tenants` ×5, `GET /api/bulk-jobs`, `DELETE /api/tenant-modules/{id}`), with `x-kn-caller`, `x-kn-agent` and `x-kn-tree` |
| Changed | every operation of `openapi/{core,identity,notify,modules}/*.yaml` (the tag only); `asyncapi/realtime.v1.yaml` (the channel's tag); `scripts/jsonapi-lint.mjs` and its test; `errors.yaml` (`ORG_NODE_NOT_ENFORCED`'s description, R17); `kn-protocol/scripts/tree-parity.mjs` reads kn-core's `metadata/system/routes.json` and the module packages' route files (R3a), so `monorepo/affects.toml` makes those files affect kn-protocol's check too; `kn-protocol/package.json` (`check` runs `tree-parity.mjs --check`); `monorepo/affects.toml` and `monorepo/symlinks.txt` (R10) |

## 8. Docs to update

- `kn-protocol/README.md`: rows for the tree schema, `tree-state.json`, the table, the report and
  the lint's rule `tree`.
- `kn-edge/CLAUDE.md`: the guard reads the table; `NON_ROOT_ROUTES` is gone.
- `kn-core/CLAUDE.md`: the tree gate; a new public route needs its contract operation and tag (R16).
- `kn-sdk-rust/CLAUDE.md`: `kn-routes`' `tree` module.
- `.claude/docs/ci.md`: the rule `tree` and the report in the Protocol job.
- Root `CLAUDE.md` rule 7: "Edge routes come from the registry, and which binding may call an
  operation from its `x-kn-tree` tag (spec p9/04), never a hand-kept list."
- `specs/p9/README.md`: slice 04's row; design call 7's five scopes, `until` and
  `enforcingOwners` (C1–C3).
- `specs/p9/03-data-plane-enforcement.md` and `02-assignments-and-tokens.md`: a note on R34/R35
  and R28/C12 that slice 04 replaced the lists.
- `specs/p9/08-node-settings-and-branding.md` (wave 5, built after this slice): R10's and §7's
  `NON_ROOT_ROUTES` entry `GET /api/me/settings/*` and its kn-edge test become this slice's `self`
  tag on `GET /api/me/settings/{key}`, already in the table. A3 is corrected: writes of
  `setting-values` (`/api/admin/setting-values`) are `root-only` by tag; writes of `ui-themes`
  and `ui-messages` are record operations (`reach`), refused at a node by their collections'
  `treeScope: root` (03 R13, R36).
- `specs/p9/README.md` row 05: it also opens the collection-definition `GET`s and
  `GET /api/ui-views/{name}/render` (`until: p9/05` here); row 06 also `GET /api/bulk-jobs` and
  core's documents, agent views and operation plans.
- `inventory/features.yaml` `core.authz.org-reach`: "p9/04 built: every operation tagged" (stays
  `planned` until slices 05 and 06).
- `acceptance/org-tree/README.md`: the new file and its rules.
- This status line.

**Security paths** (`.github/security-paths.yaml`, each with this spec):

- `/kn-protocol/generated/tree-operations.json`: every tag change is a change of who reaches what,
  so every one gets Craig's review (as `agent-operations.json` does for p8/04);
- `/kn-protocol/schemas/tree/`: the tag's schema and `tree-state.json` (`enforcingOwners`,
  `pendingSlices`);
- `/kn-core/crates/kn-core/src/routes.rs`: it applies the gate to the public router;
- kn-routes, core-authz and kn-edge are listed whole already. The lint script and
  `tree-parity.mjs` are not listed: a weaker lint could drop R3's or R3a's checks, but every tag
  it lets through lands in `tree-operations.json`, which is listed, so Craig reviews the
  resulting change of reach whatever the lint did.

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases at `06c3c5ea3` on the spec's PR
([#1037](https://github.com/kelta-io/kn-dev/pull/1037), "Reviewer bot: spec p9/04"): 4 blockers,
8 should fix, 7 nits. Each is answered below, in this spec and its cases.

| # | Finding | Disposition |
|---|---|---|
| B1 | Core matched by route template, so 27 literal operations served through the generic record routes (`/api/credentials`, `approval-*`, `tenant-modules`, …) took `reach` in core | **Accepted.** Core asks `scope_of` with the concrete path, as the edge does (R14, C5). R16 (c) checks that each literal entry is routed, through a generic template if need be. New test `a_literal_operation_keeps_its_tag_through_a_generic_route`. |
| B2 | Core's module and webhook catch-alls have no operation of their shape, so slice 06 could not open module operations without changing the gate | **Accepted.** Under `/{slug}/modules/<id>/…` the gate asks owner `module:<id>` (R14). R16 (b) names both catch-alls. Slice 06 opens kn-files by tag alone. |
| B3 | Nothing tied a non-`public` tag to a route the edge verifies; an identity operation on the public catch-all would be served to any binding | **Accepted.** New R3a: `tree-parity.mjs --check` matches every non-`public` entry to its owner's registry routes and refuses a public one. The only exceptions are `selfVerifying` (userinfo, password change), listed in `tree-state.json`, which is a security path. |
| B4 | The gate's order against `operation_plans::consume::layer` was unstated; a refused request could reserve a plan | **Accepted.** The gate is the outermost layer of the `/{slug}/…` routes (R14, the shape); test `gate_runs_before_plan_consume`. |
| S1 | The registry owner of core's routes is `core`, not `kn-core` | **Accepted.** Owners are the registry's names throughout (Terms, R5, R6, §7); kn-edge test `core_routes_use_the_owner_core`. |
| S2 | `signed_in` misses handlers that call `Authenticator::tenant` / `asserted_tenant` | **Accepted.** The second key moves to those two functions, which every path reaches (R15); tests for `signed_in`, a record route and a module route without the layer. |
| S3 | R16's list of routes without an operation was incomplete | **Accepted.** R16 and §7 name seven routes (`/api/tenants` ×5, `GET /api/bulk-jobs`, `DELETE /api/tenant-modules/{id}`) and the two catch-alls; the test has no exception list, so any other gap fails it. |
| S4 | `self` ("the same at every binding") contradicted the manifest and `/api/me/settings`; `/api/me/permissions` and `treeScope` | **Accepted.** `self` is "limited to the caller's own principal and binding" (R2). `/api/me/permissions` answers the profile's grants as today (§4). That is a design call, not a §5 question: 03 R36 still refuses `root` collections at a node. |
| S5 | The allow-list case did not prove R4 | **Accepted.** New case "the open operations are exactly the expected set" compares every `reach`/`self` entry with R4's and Q1–Q2's list by owner, method and pattern. |
| S6 | The cases assumed kn-notify was deployed | **Accepted.** The cases probe kn-notify first (an admin `GET /api/notify/email-messages` answered by core is `404`) and skip its entries and its unmatched-path check without it. |
| S7 | §8 omitted 08's `NON_ROOT_ROUTES` edit, 08 A3's wrong claim and README row 05 | **Accepted.** §8 lists all three for the implementation PR. This PR changes only README row 04, as agreed for the p9/08 spec's PR. |
| S8 | `subtree-admin` on system collections reached through `/api/{collection}` | **Accepted.** C2 now says how: slice 07 adds literal operations, which the concrete match prefers (B1's fix). A `treeScope` change, if 07 wants one, is 03's vocabulary, not this one. |
| N1 | `oauth-protected-resource` is kn-edge's handler; `identity/internal.yaml` has no base | Fixed: owner `kn-edge` (R6); `identity/internal.yaml` is out of scope (R1). |
| N2 | Explicit `HEAD`, kn-mcp's `/`, `OPTIONS` | Fixed (R9, R6, R4). |
| N3 | A guest's `tid`-only assertion; `/internal/**` shares the router | Fixed (R14); tests `no_binding_passes_through`, `internal_routes_are_not_gated`. |
| N4 | The realtime entry's source | Fixed (R6). |
| N5 | `userinfo` and password change are on no old list | Fixed: stated in R4. |
| N6 | The refused-write case evidences R11, not R14; method coverage of any-method entries | Fixed (test map R11, R14, R4). |
| N7 | The lint's off-list reason | Fixed: `tree-operations.json` is the protected artifact (§8). |

## 10. Build notes

What the implementation PR changed in this spec, and why:

- **R14, R15: a task-local, not a request extension.** The gate marks its admission with a private
  `tokio::task_local!` (`core_authz::tree_gate`), which `Authenticator::tenant` and
  `asserted_tenant` read. The handlers pass core-settings' `RequestHead` on, and it carries no
  extensions (eleven struct literals build one), so an extension would not reach the second key.
  Nothing outside `tree_gate` can set the task-local, which keeps R15's guarantee: a route mounted
  without the gate refuses a non-root caller. The gate verifies the assertion itself; the handler
  verifies again (a stateless signature check, no replay state).
- **R14: the concurrency limit is inside the gate.** It too reads the caller through
  `Authenticator::tenant`, so it moved from `service()` into `routes.rs`, between the plan layer
  and the gate. A refused request takes no concurrency slot.
- **R14: percent-decoded segments.** Core decodes each segment before it asks, as the handlers'
  `Path` extractors do, so an encoded `_` stays a sub-resource. The edge refuses a percent-encoded
  unreserved character before routing, so it asks with the raw segments.
- **R16: the test is kn-core's.** `routes_and_table_agree` needs core's route table, which
  core-authz cannot see; it is `kn_core::routes::tests::routes_and_table_agree`.
- **R9: tenant entries only**, and `public` does not admit a non-root binding (R9's text).
- **R6: kn-notify's public pages** are on the registry's `root` base but their contract's server
  is `{issuer}`, so their entries take base `issuer`. They are `public`, so no guard asks for them, and
  `tree-parity.mjs` (R3a) matches only non-`public` entries to registry routes.
- **The edge's table** is a `LazyLock<Result<…>>` that `Edge::new` asks for (§3), not a panic in
  `startup.rs`.
- **The root-binding scan** (03 R38) classifies its reasons by tag: a `ROUTE` serves only
  `root-only` operations; core-authz's `pats` and `personal` join the `self` entries.

