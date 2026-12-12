# P9.02 — Assignments and tokens

> **Status:** ⚪ Draft (extractor, 2026-12-12). It waits for Craig's review of §5 and for the
> reviewer bot (§9). No code, no contract and no passing test exists. **Security slice:** it
> changes kn-identity's tokens, kn-edge's assertion and kn-core's caller, all security paths
> (CLAUDE.md rule 10; §8 lists the new ones). Craig reviews this spec and the implementation PR.
> **Repos:** kn-core, kn-identity, kn-edge, kn-sdk-rust (`kn-service`, `kn-revocation`),
> kn-protocol, kn-shell; tests in kn-dev `acceptance/org-tree/` · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec
> workflow). It starts once slice 01 ([#1026](https://github.com/kelta-io/kn-dev/pull/1026)) has
> merged: assignments name `org_node` rows.
> **Reference:** none for the tree ([`README.md`](README.md)). Today's Kelta gives each user
> exactly one profile per tenant (`platform_user.profile_id`) and has no context switch inside a
> tenant. It was read for the jobs next to this slice: a user's profile, user types, ending access
> when a user stops being active (`UserSessionRevocationHook`), and delegated admin scopes
> (`DelegatedAdminService`, slice 07's job). Its gateway trusted the token's `profile_id`, so a
> reassigned user kept the old profile until the token expired; Kelta Next already reads the
> profile on the server (edge `principal.rs`, core `Authenticator::signed_in`), and this slice
> keeps that rule.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach.
"Slice 01" is [`01-org-tree-model.md`](01-org-tree-model.md); its rules are "01 R<n>". C1–C16
are this spec's changes (§3). A **live** assignment is one whose `status` is `ACTIVE`, whose node
is not effectively suspended (01 R14), and whose user is `ACTIVE`.

## 1. Scope

Inventory row: `core.authz.org-assignments` (turns green when this slice is built).

A user holds one or more assignments, each a node plus the profile the user holds there. Every
credential is bound to one of them, and that binding decides the caller's profile:

- the `org-assignments` system collection (`public.org_assignment`), and every existing user's
  **root assignment** carrying today's `users.profileId`, which stays in the API as that
  assignment's profile (C2);
- the access token claims `org_node` and `org_assignment`; `profile_id` and `profile_name` from
  the assignment;
- the assignment picker at sign-in and the **switch**, an RFC 8693 token exchange that rebinds the
  same grant;
- `nid` in `Kn-Assertion`; kn-edge's principal read and kn-core's `Authenticator::signed_in` take
  the profile from the bound assignment and refuse one that is not live;
- PATs, service tokens and delegated tokens bound to an assignment;
- revocation when an assignment is removed or suspended, or its node is suspended;
- `GET /api/me` naming the active assignment, `GET /api/me/org-assignments` listing the caller's
  own, and the shell's switch;
- an interim edge guard: until slice 04 tags every operation, a credential bound to a non-root
  node passes the edge only on a short allow-list (C12).

It confines no data. Records gain no node and no read is limited to a reach: that is slice 03,
built in step with this one (README → Order and waves). The interim guard (C12) is what keeps a
non-root assignment from acting tenant-wide until slices 03–07 scope the surfaces.

Black-box cases go in `acceptance/org-tree/`, every case `forSlice('p9/02')`. They move no gate
list (Phase 9's gate is slice 14).

## 2. Behavior

Phase 9 has no reference, so "Reference" names where each rule comes from: the README's design
calls (DC), slice 01, or the Kelta Next spec whose job it extends.

### Assignments

`org-assignments` is a system collection of `kind: data` (nodes and people change as business
happens, as 01 C4), table `org_assignment`. Relationships: `user` (a `LOOKUP` to `users`,
required, immutable), `orgNode` (a `LOOKUP` to `org-nodes`, required, immutable), `profile` (a
`LOOKUP` to `profiles`, required). Attributes: `status` (`ACTIVE` or `SUSPENDED`, default
`ACTIVE`) and `lastUsedAt` (system maintained, C6). Plus the four audit fields.

| # | Rule | Reference |
|---|---|---|
| R1 | **One assignment per user per node.** A second `(user, orgNode)` answers `409 UNIQUE_VIOLATION`, `meta.fields` `["user", "orgNode"]` (spec p1/08 R26). `user` and `orgNode` are immutable (`400` `immutable` at the relationship's pointer): moving someone is a delete and a create, so an assignment id names one node for its whole life (C5). | DC 4 |
| R2 | **Create checks.** `user` names a user of the tenant that is not `ANONYMIZED` (else `400` `reference`); `orgNode` a node of the tenant (else `400` `reference`); `profile` a profile of the tenant (else `400` `reference`). A delegation profile (spec p5/01 C6) is held by nobody: `400` `delegationProfileNotAssignable` at `/data/relationships/profile`. A service-principal profile only by its `SERVICE` user, and a `SERVICE` user only at the root with its own profile: both `400` `servicePrincipalAssignment` (spec p4/02 C14). Only the module host writes a `SERVICE` user's assignment (as it writes the user today). | spec p4/02, p5/01 |
| R3 | **The root assignment is `users.profileId`.** A user's assignment at the root, when it has one, is its **root assignment**. `users.profileId` reads as that assignment's profile (`null` without one). A `users` create or `PATCH` that sets `profileId` creates the root assignment (`ACTIVE`) or changes its profile, in the same transaction and through the same checks as R2 and R8; setting it to `null` deletes the root assignment (R9). A write of the root assignment through `org-assignments` changes what `users.profileId` reads. Nothing else writes `platform_user.profile_id` (C2). | DC 4; README → "With one node, everything behaves as it does today" |
| R4 | **Every existing user keeps its access.** The migration gives every user with a `profileId` a root assignment carrying it, `ACTIVE`; a user without one gets none. Every existing PAT is bound to its user's root assignment; a PAT whose user has none is revoked. | DC 4, spec p2/01 |
| R5 | **`userType` is orthogonal.** An `INTERNAL` or `PORTAL` user may hold assignments at any nodes; a `SERVICE` user holds exactly its root assignment (R2). | DC 4 |
| R6 | **A node an assignment names cannot be deleted:** `409 IN_USE` (spec p2/08 G2), `meta.dependants` `{type: "org-assignments", key: <id>, path: "/orgNode"}`, from an `org-nodes` delete guard after 01 R9's and R13's. The foreign key `org_assignment (tenant_id, org_node_id) → org_node` backs it. A profile an assignment holds cannot be deleted (`409 PROFILE_IN_USE`, as for a user's profile today), at any node. | 01 R13 |
| R7 | **Who reads and writes.** Writes need `MANAGE_USERS` or `MODIFY_ALL_DATA` (today's `users` write permission, which sets a profile); reads need what reading `users` needs (`VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`). `GET /api/me/org-assignments` (R27) needs neither. Agent tier `{read: true, write: "plan"}`, as `users`. Slice 07 widens both to a node admin's reach. | spec p1/08 Q9, p8/06 |
| R8 | **The tenant keeps an administrator.** Every guard today's `users.profileId` write runs keeps running, on the root assignment: a write that would leave the tenant without an `ACTIVE` user whose root assignment is live and whose profile is a System Administrator profile answers as today's users write does. A non-root assignment never counts toward it. | spec p1/06 C10, p2/04 |
| R9 | **Events.** Every pipeline write of an assignment emits its record event, and in its transaction one security audit event (spec p2/11): `org-assignment.created`, `org-assignment.updated` (`meta.fields`: which of `profile` and `status` changed), `org-assignment.deleted`. Each names the user, node, profile and assignment ids, never a name. Each also enqueues `kn.inval.principal.<userId>` on core's outbox (C7). A `users` write of `profileId` emits these too, beside today's `user.profile-changed`. | spec p2/11, p1/06 |
| R10 | **Tenant isolation.** Another tenant's assignment is `404` by id; another tenant's user, node or profile is an unknown reference (`400` `reference`). | CLAUDE.md rule 4 |

### Signing in

| # | Rule | Reference |
|---|---|---|
| R11 | **Sign-in picks one assignment.** After the user is authenticated (password, MFA, federation, a forced change, or an existing browser session), and before consent and the code, kn-identity picks the assignment the grant is bound to, from the user's live assignments: (a) with `prompt=select_account`, the picker; (b) else the one used last (`lastUsedAt`), when it is live; (c) else, with exactly one live assignment, it; (d) else the picker. The pick happens in `consent::step`, the one code issuer, so every interactive path takes it, silent sign-in from a session included. | DC 8 |
| R12 | **The picker** is an identity page ("Choose where to work — Kelta Platform"): one row per live assignment, each the node's name, its type's `displayName` and the profile's name, ordered by `lastUsedAt` (most recent first, never used last), then node name. Its one form, `form#assignment-picker`, posts a radio `org_assignment` (the chosen id) and a hidden single-use ticket, `assignment_request`, kept in `KN_IDENTITY_PENDING` and bound to the browser's session cookie, as the consent page's request is (spec p5/09). The post re-reads the live assignments: an id that is not one of them, another browser's ticket, or an expired ticket answers the page's `400` and spends nothing; a used ticket answers `400`. | spec p5/09 |
| R13 | **No live assignment, no code.** A user with none is redirected to the client with `error=access_denied` and `error_description` "No active assignment" (OIDC Core §3.1.2.6). The browser session stays; nothing is revoked. | §5 Q1 |
| R14 | **`prompt=none`** that would need the picker answers `error=account_selection_required` (OIDC Core §3.1.2.6) and shows nothing. | OIDC Core |
| R15 | **Non-interactive grants use the default rule** without a picker: R11 (b), else (c), else the live assignment created first. The headless link-code grant (spec p5/11) and direct login take it. The device grant's verification page signs in through the browser, so it takes R11. | spec p5/11, p8/03 |
| R16 | **The pick is recorded.** Sign-in, a switch (R19) and a redemption of the default rule set the chosen assignment's `lastUsedAt`, through core's login recording (`POST /internal/users/{id}/logins` gains `orgAssignmentId`). | C6 |
| R17 | **The code and the grant carry it.** The code's subject holds the assignment, its node and its profile. Redemption re-reads the assignment under the user lock: not live answers `invalid_grant` and issues nothing. The grant row stores `org_assignment_id` and `org_node_id` (C4). | spec p1/09a |

### Tokens

| # | Rule | Reference |
|---|---|---|
| R18 | **Every user token carries its binding.** An access token whose `auth_method` is `internal`, `app`, `service` or `delegated` carries `org_node` and `org_assignment` (UUIDs), and `profile_id` and `profile_name` are that assignment's at mint. A `service` token's are its principal's root assignment; a connected app's machine token's (spec p5/08) its app principal's root assignment; a `delegated` token's the source credential's (an access token's grant, or a PAT's binding, R24). An ID token may carry `org_node` and `org_assignment` when the client's `idTokenClaims` lists them. Discovery's `claims_supported` lists both. | DC 8 |
| R19 | **The switch** is `POST I/oauth2/token` with `grant_type=urn:ietf:params:oauth:grant-type:token-exchange`, `subject_token` (a live access token of this issuer), `subject_token_type=urn:ietf:params:oauth:token-type:access_token`, and the extension parameter `org_assignment` (the target). Client authentication is the token endpoint's; a DPoP-bound grant needs a proof, as its refresh does (spec p8/03). The subject token must be the client's own (`client_id`), of `auth_method` `internal` or `app`, and its grant unrevoked; else `400 invalid_grant`. `requested_token_type`, when sent, is `urn:ietf:params:oauth:token-type:access_token`; anything else `400 invalid_request`. Discovery's `grant_types_supported` lists the grant. | DC 8, RFC 8693 |
| R20 | **The target** is a live assignment of the token's `sub`; any other value, another user's assignment included, answers `400 invalid_target` with the same description, so the answer says nothing about other users. | RFC 8693 §2.2.2 |
| R21 | **A switch rebinds the same grant** in one transaction under the user lock: the grant's assignment and node become the target's; every live access token of the grant is revoked (reason `assignment-switch`, markers as spec p1/09b); a new access token is issued bound to the target; a grant with a refresh family rotates it (a new `refresh_token` in the body, or the new cookie), so the old refresh token is spent. The answer is RFC 8693 §2.2.1's: `access_token`, `issued_token_type`, `token_type`, `expires_in`, and `refresh_token` for a body client. No ID token is issued; the session's `sid` does not change. Other grants of the user, on other devices or clients, keep their own assignment. A switch to the grant's own assignment re-issues and revokes the same way. | DC 8, §5 Q2 |
| R22 | **The switch is audited:** `session.assignment-switched` (spec p2/11, from kn-identity), with the grant, the old and the new assignment ids. | spec p2/11 |
| R23 | **A refresh re-checks the binding.** The refresh grant re-reads the grant's assignment with the subject (spec p1/09b step 8): not live revokes the grant (reason as R29) and answers `invalid_grant`. A grant stored before this slice, with no assignment, takes the default rule (R15) at its next refresh. | spec p1/09b |
| R24 | **A PAT is bound** to the active assignment of the caller that mints it, stored on the PAT. The edge's PAT lookup answers it (`orgAssignmentId`, `orgNodeId`) and the PAT acts as that assignment. | spec p2/01 |

### Requests

| # | Rule | Reference |
|---|---|---|
| R25 | **The edge checks the binding** of every user credential: an access token without `org_node` and `org_assignment` answers `401`. It reads the principal with the token's (or the PAT's) assignment (`GET /internal/principals/{t}/{u}?orgAssignment=<id>`), cached per `(tenant, user, assignment)`. The answer's `profileId`, `profileName` and `systemPermissions` are the assignment's. The edge answers `401` `revoked` when the assignment is missing, another user's, on another node than `org_node`, not `ACTIVE`, or its node is effectively suspended. A delegated token's caller side is read the same way. | DC 8, spec p1/10 |
| R26 | **`Kn-Assertion` carries `nid`**, the bound node, whenever it carries `sub`. Core's `Authenticator::signed_in` refuses (`401 UNAUTHORIZED`) an assertion with `sub` and no `nid`, then reads the assignment `(tenant, sub, nid)` in the request's `TenantTx` and refuses one that is missing or not live. The caller's profile is that assignment's; `Caller` gains the node and the assignment. Core reads the assignment on every request, as it reads the principal today (never cached, spec p1/06 C18). | DC 8 |
| R27 | **The caller learns its binding.** `GET /api/me` gains the to-one relationships `orgAssignment` (`org-assignments`) and `orgNode` (`org-nodes`); its `profile` is the active assignment's. `GET /api/me/org-assignments` lists the caller's own live assignments (`type` `org-assignments`), and `include=orgNode,profile` adds each node's `name` and `nodeType` and each profile's `name`, nothing else of them. It needs `API_ACCESS` only. | spec p1/06 |
| R28 | **Until slice 04, a non-root binding passes the edge only on an allow-list:** `GET I/userinfo`, `GET /api/me`, `GET /api/me/org-assignments`. A credential whose `org_node` is not the tenant's root, on any other route, answers `403 ORG_NODE_NOT_ENFORCED` at the edge, before the route check. Root bindings are unaffected. Each later slice that scopes a surface widens the list in its PR; slice 04 replaces it with the `x-kn-tree` tags (C12). | README → Order and waves |

### Ending access

| # | Rule | Reference |
|---|---|---|
| R29 | **Removing or suspending an assignment ends its credentials** in the writing transaction's outbox and kn-identity's user rule: every grant bound to it is revoked (reason `assignment-removed` or `assignment-suspended`), with a `j.` marker per live access token (spec p1/09b), and every PAT bound to it is revoked (`pat.` and `pid.` markers, spec p2/01). The edge refuses its tokens within spec p1/09b's bound (1 s p99) and its PATs within spec p2/01's. Core refuses them at once (R26). | DC 8 |
| R30 | **Suspending a node ends the credentials of every assignment in its subtree**, and so does a move that puts a node under a suspended one: grants revoked (reason `node-suspended`) and PATs revoked, as R29. Core refuses them at once (R26), and the edge drops the tenant's cached principals. Returning the node to `ACTIVE` revokes nothing further and restores nothing: the users sign in again. | DC 8, 01 R14 |
| R31 | **A profile change on an assignment ends nothing.** The new profile applies to the next request: the edge's cache entry is dropped by `kn.inval.principal.<userId>`, and core reads it per request. A token's `profile_id` claim stays stale until its refresh and is never read for authorization (C1). | spec p1/06, §5 Q3 |
| R32 | **A realtime socket** is bound to its token's assignment and closes with `4001` when the assignment stops being live (the hub's recompute on `kn.inval.principal`, spec p2/02). | spec p2/02 |

## 3. Deliberate changes

No reference: these are the extractor's design calls on top of the README's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The profile is read on the server from the bound assignment; the token only names the assignment.** The token's `profile_id` and `profile_name` stay informational, as today. | no | Kelta Next already never authorizes from the token's `profile_id` (edge `principal.rs:56`, core `principal::read`); today's Kelta did, and a reassigned user kept the old profile until expiry. Naming the assignment and reading its profile keeps that fix and makes the switch the only thing a token decides. |
| C2 | **`org_assignment` is the one store; `platform_user.profile_id` becomes its projection.** The column stays, written only by an `AFTER INSERT OR UPDATE OR DELETE` trigger on `org_assignment` for root rows; a `BEFORE UPDATE OF profile_id` trigger on `platform_user` refuses any other writer (`pg_trigger_depth() = 1`). The `users` hook of R3 writes the root assignment through the same check functions as the `org-assignments` hooks (one implementation in `core-org-tree`). Every reader of `platform_user.profile_id` is classified in the PR: one that means "the caller" reads the bound assignment (core's principal read, config plans' actor, record writes' actor); one that means "who holds this profile" reads `org_assignment` at any node (`PROFILE_IN_USE`, the delegation-profile and service-profile triggers, spec p2/14's profile bindings); one that means tenant-wide authority keeps reading the projection, which is the root assignment's (R8). A scan test lists the classified readers. | yes (`users.profileId` reads the root assignment) | The README promises that with one node everything behaves as today, so the users API, its admin pages, invitations, JIT and every fixture keep setting `profileId`. A projection written by one trigger keeps a single source of truth, and the readers that mean "tenant-wide" (the root assignment) need no rewrite. Dropping the column would rewrite every creation path in a security slice for no new job. |
| C3 | **The root assignment is only the one at the root node;** there is no special flag. | yes | One rule (`orgNode` = the tenant's root, whose id is the tenant's, 01 C2) instead of a second marker that could disagree. |
| C4 | **kn-identity's grant stores the binding** (`identity.grant.org_assignment_id`, `org_node_id`, both `NOT NULL` for new grants, no foreign key across services), so revocation selects by assignment or node: `Selector::Assignment(id)` and `Selector::Nodes(ids)`, still one user under the lock (spec p1/09b). | no | The revoke procedure is per user and per selector today; the binding on the grant is what lets R29 and R30 pick exactly the affected grants. |
| C5 | **An assignment's user and node never change.** | yes (R1) | A token names an assignment id; if the id could move to another node, a token minted at one node would act at another. Delete and create makes every move a revocation. |
| C6 | **`lastUsedAt` on the assignment** decides R11 (b) and the picker's order, written by core's existing login recording. | yes (read-only attribute) | One place, already called at every sign-in, and readable by the shell and the provider console. No per-browser "last assignment" state: a switch in one tab is what the next silent sign-in picks. |
| C7 | **Invalidation reuses `kn.inval.principal.<userId>`** for every assignment write, and adds **`kn.inval.org-node.<nodeId>`** for a node's status change and for a move, enqueued in the node write's transaction (01's `core-org-tree` hooks). kn-identity's user rule ends grants whose assignment is no longer live; its new node rule reads the subtree's node ids from core (`GET /internal/org-nodes/{t}/{id}/subtree`, at most `quota.max-org-nodes` ids, 01 R23) and ends, user by user, every grant bound to one of them. The edge drops the tenant's principals on a node event. Core revokes the PATs in the writing transaction, since it owns them. | no | The principal event already drives identity's user rule, the edge's cache and the realtime recompute: an assignment is part of the principal. A node suspension can touch thousands of users, so one event per node, not one per user, keeps the node write's transaction small; core's per-request check (R26) closes the window before the markers land. |
| C8 | **New revocation reasons** `assignment-switch`, `assignment-removed`, `assignment-suspended`, `node-suspended` (kn-identity's `Reason` and its `revoke_reason` `CHECK`). | no | The audit trail and `identity_grants_revoked_total{reason}` say why access ended. |
| C9 | **The switch is RFC 8693 with one extension parameter, `org_assignment`,** rather than `audience` or `resource`, which name where a token is used, not as whom. Specs p4/02 D3 and p5/01 D1 rejected RFC 8693 for service-to-service tokens because core held no subject token; here the user's client holds it. | yes | A standard grant that every OAuth client library can send, with the one Kelta-specific choice spelled as its own parameter. |
| C10 | **A switch rebinds the grant instead of minting a second one.** | yes (old access tokens stop working) | "A session has one active assignment" (README → The model). Two grants would let one sign-in act at two nodes at once and would double every revocation. |
| C11 | **`prompt=select_account` and `account_selection_required`** are OIDC Core's own values, not new ones. | yes | Clients already know them. |
| C12 | **The interim edge allow-list (R28)** lives in kn-edge as one constant, `NON_ROOT_ROUTES`, with a test that names each entry and the slice that added it. | yes (`403` for a non-root binding) | Every service but core ignores `nid` until slices 03–07; without the guard a non-root assignment whose profile holds `MANAGE_USERS` would act tenant-wide in kn-identity's admin routes, kn-files or a module route. The edge is the one place every service's traffic passes, so one list fails closed everywhere. It is a mechanism, not configuration: no tenant or operator wants it different (CLAUDE.md rule 1). |
| C13 | **`nid` is optional in the assertion schema but required with `sub`.** kn-sdk-rust's `kn_service::assertion::Assertion` gains `nid: Option<Uuid>`; its verifier refuses `sub` without `nid`. | no | Every service reads the binding the same way from one verifier, and an old edge (no `nid`) is refused, not trusted. |
| C14 | **The principal read takes `orgAssignment`** and answers the assignment's profile, permissions and status; without the parameter it answers the root assignment's (kn-identity's status checks, which need no profile). | no | One internal route and one cache shape for both callers. |
| C15 | **The picker is not a consent:** it runs before consent and is never remembered per client. | yes | The choice is where to work, not what a client may do; remembering it per client would make two clients of one user disagree. |
| C16 | **The shell switches through the auth port.** kn-shell gains `switchAssignment(id)` in `src/auth/` (the exchange under the refresh Web Lock, `writeSession`, the token change feed, then a reboot that re-reads `/api/me` and the manifest), and a user-menu action, `shell.switch-assignment`, shown only with more than one live assignment, listing `GET /api/me/org-assignments`. | yes | The plumbing every switcher needs lives in the auth port, which already serializes refreshes across tabs. The provider console's tree switcher, and kn-apple's, are slice 13's. |

### The shape

```sql
CREATE TABLE org_assignment (
    id           uuid PRIMARY KEY,                      -- UUIDv7
    tenant_id    uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id      uuid NOT NULL,
    org_node_id  uuid NOT NULL,
    profile_id   uuid NOT NULL,
    status       text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED')),
    last_used_at timestamptz,
    created_at   timestamptz NOT NULL DEFAULT now(),
    created_by   uuid,
    updated_at   timestamptz NOT NULL DEFAULT now(),
    updated_by   uuid,
    UNIQUE (tenant_id, id),
    UNIQUE (tenant_id, user_id, org_node_id),                                  -- R1
    FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id),   -- R6
    FOREIGN KEY (tenant_id, profile_id) REFERENCES profile (tenant_id, id)      -- R6
);
CREATE INDEX org_assignment_created ON org_assignment (tenant_id, created_at DESC, id DESC);
CREATE INDEX ix_org_assignment_node ON org_assignment (tenant_id, org_node_id);
CREATE INDEX ix_org_assignment_profile ON org_assignment (tenant_id, profile_id);
```

RLS enabled and forced with the one `tenant_isolation` policy in 01 C6's form. The table is
tenant-scoped in this slice; whether slice 03 gives it the reach policy (so a node admin sees only
assignments in reach) is slice 03's and 07's call, and the `org_node_id` column is named so it can.
`docs/schema.md` wins on convention names, as in 01.

The migration, in one transaction: the table and its policy; for each tenant that is not
`DECOMMISSIONED` and has no root (a database that skipped 01's step), the root row and its closure
row exactly as 01's `create_root` writes them, with no audit event (a migration writes none); one
root assignment per user with a `profile_id` (R4); the C2 triggers; the delegation- and
service-profile triggers moved from `platform_user` to `org_assignment`. Existing PATs are bound
and revoked by a post-migrate step after 01's `create-org-tree-roots`, one `TenantTx` per tenant
(markers need the outbox).

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| `org_node_id` on records, the node binding of `TenantTx`, the reach policy, the root role | Data-plane enforcement | slice 03 |
| `x-kn-tree` on every operation; the end of the interim allow-list (R28) | Fail-closed tagging | slice 04 |
| Node admins writing assignments inside their reach; `assignableProfiles`; invitations to a node | Delegated administration | slice 07 |
| A node's own sign-in methods, password and MFA policy, and step-up on a switch to a stricter node | Node settings and SSO | slices 08, 09 |
| An authorization parameter that preselects a node (a deep link, a custom domain's default node) | It needs the host-to-node mapping | slice 10 |
| `orgNodeId` in the event envelope, module calls' caller node, kn-files and kn-mcp honoring `nid` | Async and module surfaces | slice 06 |
| The provider console's tree switcher; kn-apple's switcher; `kn auth switch` in kn-cli | Console | slice 13 |
| Guests: a guest request has no `sub`, so no assignment and no `nid` | Slice 03 decides which node a guest reads at | slice 03 |
| A quota on assignments per user or per tenant | Bounded by users × nodes, both bounded; nothing measured needs it | slice 11, if a provider asks |

## 5. Open questions

For Craig: product calls only, each with a recommendation.

- **Q1. What does a user with no live assignment get at sign-in?** *Recommendation:* the client
  gets `access_denied` ("No active assignment", R13), and the shell shows "Your account has no
  access to this workspace. Contact your administrator." with a sign-out button. The user is still
  signed in to kn-identity, so they can manage their password and MFA. The alternative, refusing
  the sign-in form itself, would tell an attacker which emails have no assignment.
- **Q2. Does a switch move only this sign-in, or every device's?** *Recommendation:* only this grant
  (this browser's shell, or this app install), R21. A person working for two customers on two
  devices keeps each where it is; tabs of one browser share the shell's session and move together.
  The next silent sign-in on any device starts at the last assignment used (C6).
- **Q3. Does changing the profile of a live assignment end its sessions?** *Recommendation:* no, as
  today for `users.profileId` (R31): the new profile applies to the next request on the server,
  which is stricter than ending sessions would be for a downgrade and smoother for an upgrade.
  Removing or suspending the assignment does end them (R29).
- **Q4. May slice 02 merge before slice 03?** *Recommendation:* yes, as its own security PR, once
  its tests pass. The interim edge allow-list (R28) means a non-root assignment can sign in,
  switch and read `/api/me`, and nothing else, until slices 03–07 scope each surface; root
  bindings, which every existing user holds, behave as today. Two reviews of half the size each
  are easier to check than one. The alternative is one PR for both, which the README allows.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/` (every case `forSlice('p9/02')`). Internal
rules are tests the implementer writes; the names below are the ones this spec expects, and the
PR may rename them by updating this table.

| Rule | Test | Where |
|---|---|---|
| R1 | `assignments.spec.ts › one assignment per user per node`, `assignments.spec.ts › user and node are immutable` | Kelta Next suite (black-box) |
| R2 | `assignments.spec.ts › references are checked`; `core_org_tree::assignments::it::service_and_delegation_profiles_are_refused` | black-box; kn-core DB test |
| R3, C2 | `assignments.spec.ts › users.profileId is the root assignment`; `kn_core::schema::tests::profile_id_has_one_writer` (a direct `UPDATE platform_user SET profile_id` is refused); `kn_core::scans::profile_id_readers_are_classified` | black-box; kn-core DB test; kn-core scan test |
| R4 | `migrate::it::every_profiled_user_gets_a_root_assignment` (a tenant without a root gets one; a user without a profile gets none), `migrate::it::pats_are_bound_or_revoked` | kn-core DB tests |
| R5 | `assignments.spec.ts › a portal user holds assignments` | Kelta Next suite (black-box) |
| R6 | `assignments.spec.ts › a node an assignment names is not deleted` | Kelta Next suite (black-box) |
| R7 | `assignments.spec.ts › a member neither writes nor lists assignments` (needs `MEMBER_TOKEN`); `kn_core::wiring::tests::agent_tiers_match_the_write_permission` | black-box; kn-core unit test |
| R8 | `core_org_tree::assignments::it::the_last_administrator_is_kept`, `…::a_non_root_admin_does_not_count` | kn-core DB tests |
| R9 | `core_org_tree::assignments::it::each_write_audits_and_invalidates`; kn-protocol `schemas/events/examples/audit.org-assignment.*.json` validate | kn-core DB test; kn-protocol check |
| R10 | `assignments.spec.ts › another tenant's user, node or profile is not a reference` (needs tenant B) | Kelta Next suite (black-box) |
| R11, C15 | `sign-in.spec.ts › one assignment signs in without a picker`, `sign-in.spec.ts › several assignments show the picker once, then the last used`, `sign-in.spec.ts › prompt=select_account shows the picker`; `kn_identity::it::consent::the_pick_comes_before_consent` | black-box; kn-identity DB test |
| R12 | `sign-in.spec.ts › the picker refuses an assignment that is not the user's`; `kn_identity::it::picker::ticket_is_bound_to_the_browser`, `…::a_spent_ticket_spends_nothing` | black-box; kn-identity DB tests |
| R13 | `sign-in.spec.ts › no live assignment answers access_denied` | Kelta Next suite (black-box) |
| R14 | `sign-in.spec.ts › prompt=none that needs the picker answers account_selection_required` | Kelta Next suite (black-box) |
| R15 | `kn_identity::it::headless::link_code_takes_the_default_rule`, `kn_identity::it::direct::direct_login_takes_the_default_rule` | kn-identity DB tests |
| R16, C6 | `sign-in.spec.ts › several assignments show the picker once, then the last used` (`lastUsedAt` is set) | Kelta Next suite (black-box) |
| R17 | `kn_identity::it::token::redemption_refuses_an_assignment_suspended_after_the_code` | kn-identity DB test |
| R18 | `sign-in.spec.ts › the access token names the assignment and its profile`; `kn_identity::it::service_tokens::carry_the_root_assignment`, `kn_identity::it::delegation::carries_the_source_binding`, `kn_identity::it::connected_apps::machine_token_carries_the_root_assignment`; kn-protocol `access-token-claims.v1` examples validate | black-box; kn-identity DB tests; kn-protocol check |
| R19, C9 | `switch.spec.ts › a switch answers RFC 8693's shape`, `switch.spec.ts › another client's token is not exchanged` | Kelta Next suite (black-box) |
| R20 | `switch.spec.ts › a target that is not the user's live assignment is invalid_target` | Kelta Next suite (black-box) |
| R21, C10 | `switch.spec.ts › a switch rebinds the grant and ends the old token`, `switch.spec.ts › a refresh after a switch keeps the new assignment`; `kn_identity::it::exchange::rotates_the_refresh_family`, `…::dpop_bound_grant_needs_a_proof` | black-box; kn-identity DB tests |
| R22 | `kn_identity::it::exchange::audits_the_switch` | kn-identity DB test |
| R23 | `kn_identity::it::refresh::a_suspended_assignment_ends_the_grant`, `…::a_grant_without_assignment_takes_the_default_rule` | kn-identity DB tests |
| R24 | `kn_core::authz_it::pats::a_pat_is_bound_to_the_minting_assignment`; `kn_edge_core::pat::tests::lookup_carries_the_binding` | kn-core DB test; kn-edge unit test |
| R25, C14 | `kn_edge_core::pipeline::tests::a_token_without_binding_is_refused`, `…::a_suspended_assignment_is_revoked`, `…::another_users_assignment_is_revoked`, `…::cache_is_keyed_by_assignment`; `kn_core::authz_it::principal::answers_the_assignment_profile` | kn-edge unit tests; kn-core DB test |
| R26, C13 | `kn_service::assertion::tests::sub_without_nid_is_refused`; `kn_core::authz_it::caller::profile_comes_from_the_assignment`, `…::a_suspended_node_is_refused_at_once` | kn-sdk-rust unit test; kn-core DB tests |
| R27 | `sign-in.spec.ts › /api/me names the active assignment`, `switch.spec.ts › /api/me/org-assignments lists only the caller's live assignments` | Kelta Next suite (black-box) |
| R28, C12 | `switch.spec.ts › a non-root binding passes only the allow-list`; `kn_edge_core::tree_guard::tests::every_entry_names_its_slice` | black-box; kn-edge unit test |
| R29 | `revocation.spec.ts › removing an assignment ends its tokens`, `revocation.spec.ts › suspending an assignment ends its tokens`; `kn_core::authz_it::pats::removing_the_assignment_revokes_its_pats` | black-box; kn-core DB test |
| R30, C7 | `revocation.spec.ts › suspending a node ends the tokens below it`; `kn_identity::it::sweeps::node_rule_ends_the_subtree`, `kn_core::org_tree_it::status_change_enqueues_a_node_event`, `…::a_move_under_a_suspended_node_enqueues_one` | black-box; kn-identity and kn-core DB tests |
| R31 | `revocation.spec.ts › a profile change applies to the next request and ends nothing` | Kelta Next suite (black-box) |
| R32 | `kn_core::realtime::it::a_suspended_assignment_closes_the_socket` | kn-core DB test |
| C3, C5 | R1's and R3's tests | black-box |
| C4, C8 | `kn_identity::it::revoke::assignment_and_node_selectors`, `kn_identity::store::tests::reasons_match_the_check` | kn-identity DB and unit tests |
| C11 | R11's and R14's tests | black-box |
| C16 | `kn-shell src/auth/switch.test.ts › switch exchanges under the refresh lock and reboots`, `kn-shell src/chrome/UserMenu.test.tsx › switch action shows only with several assignments` | kn-shell unit tests (vitest) |

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `schemas/identity/access-token-claims.v1.schema.json`: `org_node`, `org_assignment` (UUIDs),
  required on every `auth_method` (R18); the examples gain them.
- `schemas/internal/kn-assertion.v1.schema.json`: `nid` (UUID), required with `sub` (C13).
- `schemas/internal/principal.v1.schema.json`: the `orgAssignment` query parameter and an
  `assignment` member `{id, orgNodeId, status, effectivelySuspended}` (C14).
- `schemas/internal/user-lookup.v1.schema.json`: `assignments`, the user's live ones with node
  name, node type display name, profile name and `lastUsedAt` (R11, R12); `$defs/login` gains
  `orgAssignmentId` (R16).
- `schemas/internal/pat-lookup.v1.schema.json`: `orgAssignmentId`, `orgNodeId` (R24).
- `schemas/internal/org-node-subtree.v1.schema.json` (new) and its route in
  `openapi/internal/tenancy.yaml` (C7).
- `schemas/identity/clients.v1.schema.json`: `idTokenClaims` may list `org_node` and
  `org_assignment` (R18).
- `openapi/identity/oidc.yaml`: the token-exchange grant, its parameters and errors (R19–R21);
  `prompt=select_account` and `account_selection_required` (R11, R14); discovery's lists.
- `openapi/core/me.yaml`: `/api/me`'s two relationships and `GET /api/me/org-assignments` (R27).
- `errors.yaml`: `ORG_NODE_NOT_ENFORCED` (403, the edge, R28); the field codes
  `delegationProfileNotAssignable`, `servicePrincipalAssignment` (R2); `IN_USE` gains a sentence
  for a node an assignment names (R6).
- `schemas/events/event-types.v1.yaml`: `org-assignment.created`, `.updated`, `.deleted` and
  `session.assignment-switched`, with examples (R9, R22); the invalidation subject
  `kn.inval.org-node.<nodeId>` (C7).
- The record routes' OpenAPI is generic; `org-assignments` needs no path of its own.

## 8. Docs to update

In the implementation PR:

- `.github/security-paths.yaml` (spec p9/02), then `scripts/codeowners.py`:
  - `/kn-core/metadata/system/collections/org-assignments.json`: who may grant a profile at a node.
  - `/kn-core/crates/kn-core/migrations/<n>_org_assignments.sql`: the table, its policy, the
    projection's one-writer triggers, the moved profile triggers.
  - `/kn-core/crates/core-identity-data/src/users.rs`: R3's write-through and the invalidation
    (if not already listed whole).
  - kn-identity and kn-edge are security paths whole already; so are `core-org-tree` (01),
    `core-authz` and kn-sdk-rust's `kn-service` assertion and `kn-revocation`. kn-shell's
    `src/auth/**` is listed already (spec p5/10).
- kn-core `CLAUDE.md` and `docs/schema.md` (the table, C2's projection), `docs/system-collections.md`
  (generated), `docs/authorization.md` (the caller's profile from the assignment).
- kn-identity `.claude/docs/`: `oidc.md` (the picker, the exchange), `revocation.md` (the reasons,
  the selectors, the node rule), `sessions.md` (the user rule and the node rule).
- kn-edge `CLAUDE.md` (the principal key, `nid`, the allow-list).
- kn-sdk-rust's `kn-service` docs (`nid`).
- `acceptance/org-tree/README.md` (its environment and files) and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `core.authz.org-assignments` turns green, with the tests above.
- [`README.md`](README.md): slice 02's row.
- This status line.

## 9. Reviewer bot

Security slice: the reviewer bot reviews this spec and its cases on the spec's PR, before Craig.
Its findings, and where each is answered, go here.
