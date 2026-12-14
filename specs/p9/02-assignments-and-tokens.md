# P9.02 — Assignments and tokens

> **Status:** ✅ Built (implementer, 2026-12-12; Craig reviews the PR, CLAUDE.md rule 10). Every
> rule of the test map has a passing test; the gaps the build found are settled in §6 → What the
> build settled. Spec: Craig decided §5 Q1–Q5 as recommended ("accept all five
> recommendations", 2026-12-12); Q5 replaces design call 8's RFC 8693 exchange with the
> refresh-based switch. The reviewer bot reviewed it at `081c5f58` (7 blockers, 13 should fix,
> 13 nits); every finding is answered (§9).
> **Security slice:** it changes kn-identity's tokens, kn-edge's assertion and kn-core's caller,
> all security paths (CLAUDE.md rule 10; §8 lists the new ones). Craig reviews this spec and the implementation PR.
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
> **Extended by** [p9/09](09-customer-identity.md): R26–R28, R34 amend R33 and R20: a method allows an assignment only when its method node is on the assignment's path and the node's `identity.sign-in.allowed-methods` lists it; node MFA; a session and a grant record their method by id and node.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach.
"Slice 01" is [`01-org-tree-model.md`](01-org-tree-model.md); its rules are "01 R<n>". C1–C17
are this spec's changes (§3). R33 and R34 were added after the reviewer bot's review and sit in
their sections out of order, so the cases' citations hold. A **live** assignment is one whose
`status` is `ACTIVE`, whose node is not effectively suspended (01 R14), and whose user is
`ACTIVE`.

## 1. Scope

Inventory row: `core.authz.org-assignments` (turns green when this slice is built).

A user holds one or more assignments, each a node plus the profile the user holds there. Every
credential is bound to one of them, and that binding decides the caller's profile:

- the `org-assignments` system collection (`public.org_assignment`), and every existing user's
  **root assignment** carrying today's `users.profileId`, which stays in the API as that
  assignment's profile (C2);
- the access token claims `org_node` and `org_assignment`; `profile_id` and `profile_name` from
  the assignment;
- the assignment picker at sign-in, with today's profile-keyed MFA and sign-in method rules judged
  on the picked assignment, and the **switch**, a refresh that names the target and rebinds the
  same grant;
- `nid` and `aid` in `Kn-Assertion`; kn-edge's principal read and kn-core's
  `Authenticator::signed_in` take the profile from the bound assignment and refuse one that is not
  live;
- PATs, service tokens and delegated tokens bound to an assignment;
- revocation when an assignment is removed or suspended, or its node is suspended, with a durable
  access cutoff so a resume restores nothing;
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
| R2 | **Create checks.** `user` names a user of the tenant that is not `ANONYMIZED` (else `400` `reference`); `orgNode` a node of the tenant (else `400` `reference`); `profile` a profile of the tenant (else `400` `reference`). A delegation profile (spec p5/01 C6) is held by nobody: `400` `delegationProfileNotAssignable` at `/data/relationships/profile`. A service-principal profile only by its `SERVICE` user, and a `SERVICE` user only at the root with its own profile: both `400` `servicePrincipalAssignment` (spec p4/02 C14). A `SERVICE` user's assignment is written only by the writer that owns the user, as its user row is today: the module host for a module's principal, `PlatformWriter::CONNECTED_APPS` for an app principal (spec p5/08). Any other writer gets that user's existing `403` (`MANAGED_BY_MODULE` or `MANAGED_BY_CONNECTED_APP`, core-identity-data `users.rs`). | spec p4/02, p5/01, p5/08 |
| R3 | **The root assignment is `users.profileId`.** A user's assignment at the root, when it has one, is its **root assignment**. `users.profileId` reads as that assignment's profile (`null` without one). A `users` create or `PATCH` that sets `profileId` creates the root assignment (`ACTIVE`) or changes its profile, in the same transaction and through the same checks as R2 and R8; setting it to `null` deletes the root assignment (R9). A write of the root assignment through `org-assignments` changes what `users.profileId` reads. Nothing else writes `platform_user.profile_id` (C2). | DC 4; README → "With one node, everything behaves as it does today" |
| R4 | **Every existing user keeps its access.** The migration gives every user with a `profileId` a root assignment carrying it, `ACTIVE`; a user without one gets none. Every existing PAT is bound to its user's root assignment; a PAT whose user has none is revoked. | DC 4, spec p2/01 |
| R5 | **`userType` is orthogonal.** An `INTERNAL` or `PORTAL` user may hold assignments at any nodes; a `SERVICE` user holds exactly its root assignment (R2). | DC 4 |
| R6 | **A node an assignment names cannot be deleted:** `409 IN_USE` (spec p2/08 G2), `meta.dependants` `{type: "org-assignments", key: <id>, path: "/orgNode"}`, from an `org-nodes` delete guard after 01 R9's and R13's. The foreign key `org_assignment (tenant_id, org_node_id) → org_node` backs it. A profile an assignment holds cannot be deleted (`409 PROFILE_IN_USE`, as for a user's profile today), at any node. | 01 R13 |
| R7 | **Who reads and writes.** Writes need `MANAGE_USERS` or `MODIFY_ALL_DATA` (today's `users` write permission, which sets a profile); reads need what reading `users` needs (`VIEW_ALL_DATA`, `MODIFY_ALL_DATA` or `MANAGE_USERS`). `GET /api/me/org-assignments` (R27) needs neither. Agent tier `{read: true, write: "plan"}`, as `users`. Slice 07 widens both to a node admin's reach. | spec p1/08 Q9, p8/06 |
| R8 | **The tenant keeps its administrators.** On a root assignment, the `org-assignments` hooks run the guards today's users write runs on `profileId` (core-authz `users.rs`), in the same order and through the same functions: spec p1/06 C23, under which only a platform admin changes a platform-admin grant holder's root assignment (`403`); `409 LAST_PLATFORM_ADMIN`, counted over effective platform-admin grants whose holder's root profile holds a usable `API_ACCESS`; and `409 AUTH_METHODS_LOCKOUT` (migration 0097). A non-root assignment never counts toward them and never trips them. R3's `users` write reaches the same guards. | spec p1/06 C10, C23; p2/04 |
| R9 | **Events.** Every pipeline write of an assignment emits its record event, and in its transaction one security audit event (spec p2/11): `org-assignment.created`, `org-assignment.updated` (`meta.fields`: which of `profile` and `status` changed), `org-assignment.deleted`. Each names the user, node, profile and assignment ids, never a name. Each also enqueues `kn.inval.principal.<userId>` on core's outbox (C7), and bumps the user's `user_epoch` (migration 0020, spec p2/17), root and non-root rows alike: an assignment is part of the principal. A `users` write of `profileId` emits these too, beside today's `user.profile-changed`. | spec p2/11, p2/17, p1/06 |
| R10 | **Tenant isolation.** Another tenant's assignment is `404` by id; another tenant's user, node or profile is an unknown reference (`400` `reference`). | CLAUDE.md rule 4 |

### Signing in

| # | Rule | Reference |
|---|---|---|
| R11 | **Sign-in picks one assignment.** After the user is authenticated (password, MFA, federation, a forced change, or an existing browser session), and before consent and the code, kn-identity picks the assignment the grant is bound to, from the user's live assignments: (a) with `prompt=select_account`, the picker; (b) else the one used last (`lastUsedAt`), when it is live and the sign-in method allows it (R33); (c) else, with exactly one live assignment that the method allows, it; (d) else the picker. The pick happens in `consent::step`, the one code issuer, so every interactive path takes it, silent sign-in from a session included. | DC 8 |
| R12 | **The picker** is an identity page ("Choose where to work — Kelta Platform"): one row per live assignment, each the node's name, its type's `displayName` and the profile's name, ordered by `lastUsedAt` (most recent first, never used last), then node name. Its one form, `form#assignment-picker`, posts a radio `org_assignment` (the chosen id) and a hidden single-use ticket, `assignment_request`, kept in `KN_IDENTITY_PENDING` and bound to the browser's session cookie, as the consent page's request is (spec p5/09). The post re-reads the live assignments: an id that is not one of them, another browser's ticket, or an expired ticket answers the page's `400` and spends nothing; a used ticket answers `400`. | spec p5/09 |
| R13 | **No live assignment, no code.** A user with none is redirected to the client with `error=access_denied` and `error_description` "No active assignment" (OIDC Core §3.1.2.6). The browser session stays; nothing is revoked. | §5 Q1 |
| R14 | **`prompt=none`** that would need the picker answers `error=account_selection_required` (OIDC Core §3.1.2.6) and shows nothing. | OIDC Core |
| R15 | **Non-interactive grants use the default rule** without a picker: R11 (b), else (c), else the live assignment created first that the method allows (R33). The headless link-code grant (spec p5/11) and direct login take it. The device grant (spec p8/03) takes the approving token's binding: `POST I/device-approvals` records the approver's `org_assignment` with the approval, and the redemption re-reads it under the user lock and answers `invalid_grant` when it is not live or the approval was made at or before its cutoff (R34). The approval route is on R28's list. | spec p5/11, p8/03 |
| R16 | **The binding is recorded.** Whenever kn-identity binds a grant (a code's redemption, the default rule, a device redemption, a switch) it sets that assignment's `lastUsedAt` through core's new `POST /internal/org-assignments/{tenantId}/{id}/uses`, after its commit, with the internal client's timeout. A failure is logged and decides nothing: `lastUsedAt` only orders the picker and R11 (b). The login record (`POST /internal/users/{id}/logins`) is unchanged: it runs before the pick (`finish_sign_in`), and a silent sign-in from a session records none. | C6 |
| R17 | **The code and the grant carry it.** The code's subject holds the assignment, its node and its profile. Redemption re-reads the assignment under the user lock: not live answers `invalid_grant` and issues nothing. The grant row stores `org_assignment_id`, `org_node_id` and `bound_at` (C4). | spec p1/09a |
| R33 | **Profile policy is judged on the picked assignment.** The MFA rule's `required: "profiles"` (kn-identity `mfa/rule.rs`) and a sign-in method's `profiles` (`auth-method-profiles.v1`) are judged against the profile of the assignment the grant is being bound to, never `platform_user.profile_id`. Authentication passes the method check when the method allows at least one of the user's live assignments (else it fails as today). The picker lists every live assignment; one the method does not allow is shown disabled, with "Sign in another way to use this", and its id is refused by the post. Picking one whose profile requires MFA the session's `amr` lacks runs the MFA step (challenge, or enrolment) before the code. The switch refuses such a target (R20). Core's sign-in lookup answers each live assignment's profile name for these checks (`user-lookup.v1`). | today's MFA and sign-in method rules |

### Tokens

| # | Rule | Reference |
|---|---|---|
| R18 | **Every user token carries its binding.** An access token whose `auth_method` is `internal`, `app`, `service` or `delegated` carries `org_node` and `org_assignment` (UUIDs), and `profile_id` and `profile_name` are that assignment's at mint. A `service` token's are its principal's root assignment; a connected app's machine token's (spec p5/08) its app principal's root assignment; a `delegated` token's the source credential's: the delegation grant request (`delegation-grant.v1`) carries the source's `orgAssignment`, which core takes from the PAT (R24) or from the assertion's `aid`, and kn-identity mints only when it equals the source's binding: an access-token source's grant, read under the locks of spec p5/01 C8 (12), or, for a `pat` source, the PAT's, which core checks (p5/01 C10 (3)). p5/01 C8 (11)'s source check also refuses a `grant_token` revoked by token (C4). An ID token may carry `org_node` and `org_assignment` when the client's `idTokenClaims` lists them. Discovery's `claims_supported` lists both. | DC 8 |
| R19 | **The switch is the refresh grant with one extension parameter:** `POST I/oauth2/token` with `grant_type=refresh_token`, the grant's refresh credential (the body's `refresh_token`, or the refresh cookie for a cookie client, with a DPoP proof when the grant is bound, spec p8/03) and `org_assignment`, the target's id. It runs every step of the refresh grant (spec p1/09b, kn-identity `refresh.md`): client authentication, the family and reuse checks, the user check (status, `statusChangedAt`, tenant), consent and the client checks, and it keeps the grant's scope, `aud` and `resource`. Only a grant whose client is `firstParty` (spec p5/01 C8 (11)) may switch: from any other client `org_assignment` answers `400 invalid_request`, and that client re-authorizes with `prompt=select_account`. A grant without a refresh family cannot switch either; its client re-authorizes the same way. A refused switch spends nothing and revokes nothing. | DC 8, RFC 6749 §6 |
| R20 | **The target**, read under the user lock at the refresh's step 9, is a live assignment of the grant's user; any other value, another user's assignment included, answers `400 invalid_target` (RFC 8707 §2) with the same description, so the answer says nothing about other users. A target whose profile the grant's sign-in method or `amr` does not satisfy (R33) answers `400 insufficient_user_authentication` (RFC 9470's registered code); the shell then re-authorizes with `prompt=select_account`, whose picker steps up. Neither spends anything. | RFC 8707, RFC 9470 |
| R21 | **A switch rebinds the same grant** in the refresh's transaction under the user lock: the grant's `org_assignment_id`, `org_node_id` and `bound_at` become the target's and now; every live access token of the grant is revoked by token (`grant_token.revoked_at`, reason `assignment-switch`, a `j.` marker each, spec p1/09b's bound), and with them every delegated grant sourced from one of them (spec p5/01's cascade, extended from revoked grants to revoked tokens); the refresh family rotates as any refresh does. The answer is the refresh grant's, its access token bound to the target. The session's `sid` does not change. Other grants of the user, on other devices or clients, keep their own assignment. A switch to the grant's own assignment is a refresh that also revokes the old access tokens. | DC 8, §5 Q2 |
| R22 | **The switch is audited:** `session.assignment-switched` (spec p2/11, from kn-identity), with the grant, the old and the new assignment ids. | spec p2/11 |
| R23 | **A refresh re-checks the binding** under the user lock (spec p1/09b step 9, where the grant is read again): the grant's assignment is re-read with the user; one that is not live, or a grant bound at or before its cutoff (R34), revokes the grant (reason as R29 or R30) and answers `invalid_grant`. So a refresh racing a switch or a suspension mints nothing at the old binding. | spec p1/09b |
| R24 | **A PAT is bound to a live assignment of its owner**, stored on the PAT. A self-service mint takes the caller's binding. The admin route (`POST /api/admin/users/{userId}/tokens`, spec p2/01) takes the relationship `orgAssignment` (default: the owner's root assignment) and refuses one that is not a live assignment of the owner (`400` `reference` at `/data/relationships/orgAssignment`). The edge's PAT lookup answers it (`orgAssignmentId`, `orgNodeId`, and the PAT's `createdAt` for R34) and the PAT acts as that assignment. | spec p2/01 |

### Requests

| # | Rule | Reference |
|---|---|---|
| R25 | **The edge checks the binding** of every user credential on every route it verifies (`required`, `optional` and `guest`, module routes included): an access token without `org_node` and `org_assignment` answers `401`. It reads the principal with the token's (or the PAT's) assignment (`GET /internal/principals/{t}/{u}?orgAssignment=<id>`), cached per `(tenant, user, assignment)`. The answer's `profileId`, `profileName`, `systemPermissions` and platform-admin flag are the assignment's; the flag holds only with the root binding. The edge answers `401` `revoked` when the assignment is missing, another user's, on another node than `org_node`, not `ACTIVE`, or its node is effectively suspended, or when the credential was issued at or before its cutoff (R34: an access token's `iat`, a PAT's `createdAt`). A delegated token's caller side is read the same way. kn-identity's own bearer routes, which the edge passes as `public` (`I/userinfo`, `I/auth/password/change`), refuse a token without `org_node` and `org_assignment` in `verify_bearer` (`401`); they read nothing of the tree. | DC 8, spec p1/10 |
| R26 | **`Kn-Assertion` carries `nid` and `aid`**, the bound node and assignment, whenever it carries `sub`. Core's `Authenticator::signed_in` refuses (`401 UNAUTHORIZED`) an assertion with `sub` and without both, then reads the assignment `aid` in the request's `TenantTx` and refuses one that is missing, not `sub`'s, not at `nid`, or not live; a re-created assignment at the same node has another id, so it never stands in for a removed one. The caller's profile is that assignment's; `Caller` gains the node and the assignment, and `platform_admin` holds only when `nid` is the root. Core reads the assignment on every request, as it reads the principal today (never cached, spec p1/06 C18). Core never sees the credential's `iat`: the edge applies R34's cutoff before it. | DC 8 |
| R27 | **The caller learns its binding.** `GET /api/me` gains the to-one relationships `orgAssignment` (`org-assignments`) and `orgNode` (`org-nodes`); its `profile` is the active assignment's. `GET /api/me/org-assignments` lists the caller's own live assignments (`type` `org-assignments`), and `include=orgNode,profile` adds each node's `name` and `nodeType` and each profile's `name`, nothing else of them. It needs `API_ACCESS` only. | spec p1/06 |
| R28 | **Until slice 04, a non-root binding passes the edge only on an allow-list** of routes that read or change only the caller: the shell's boot loads (`GET /api/me`, `GET /api/me/settings`, `GET /api/ui/manifest`, `GET /api/ui/messages`, and their safe-mode forms `/api/ui/safe/…`), `GET /api/me/org-assignments`, and kn-identity's per-user routes, every method (`I/user-sign-outs`, `I/device-sessions`, `I/mfa-factors`, `I/federated-identities`, `I/app-consents`, `POST I/device-approvals`); their other-user branches answer `403 ORG_NODE_NOT_ENFORCED` in kn-identity itself (spec p9/07 C9, until slice p9/07). A credential whose `org_node` is not the tenant's root, on any other edge-verified route, answers `403 ORG_NODE_NOT_ENFORCED` at the edge, before the route check: `/ws/realtime`, module routes and kn-identity's admin routes (claim links, invitations, resets, unlocks) included. `I/userinfo` and `I/auth/password/change` are kn-identity's own (R25). Root bindings are unaffected. Each later slice that scopes a surface widens the list in its PR; slice 04 replaces it with the `x-kn-tree` tags (C12). | README → Order and waves |

### Ending access

| # | Rule | Reference |
|---|---|---|
| R29 | **Removing or suspending an assignment ends its credentials.** Suspending stamps the assignment's cutoff (R34) in the writing transaction; removing deletes the row, so no credential names a live assignment again (C5). Core revokes every PAT bound to it in that transaction (one user's; `pat.` and `pid.` markers, spec p2/01). kn-identity's user rule, on `kn.inval.principal.<userId>`, revokes every grant of the user bound to a missing assignment or bound at or before its assignment's cutoff (reason `assignment-removed` or `assignment-suspended`), with a `j.` marker per live access token (spec p1/09b). The rule reads cutoffs, not the current status, so its outcome does not depend on when it runs, and identity's gap sweep runs it for users whose events it missed. The edge refuses the tokens within spec p1/09b's bound (1 s p99) and the PATs within spec p2/01's, and goes on refusing them after a resume (R34). Core refuses them at once while the assignment is not live (R26). | DC 8 |
| R30 | **Suspending a node ends the credentials of every assignment in its subtree**, and so does a move that puts a node under an effectively suspended one: the node write stamps the node's cutoff (R34) and enqueues one `kn.inval.org-node.<nodeId>`. kn-identity's node rule reads the subtree's node ids and cutoffs from core and revokes, user by user, every grant bound at one of them at or before the cutoff (reason `node-suspended`); the gap sweep runs it too. Core revokes the subtree's PATs in a job (C7). The edge drops the tenant's cached principals on the node event, and core refuses at once while the node is suspended (R26). Returning the node to `ACTIVE` ends nothing more and restores nothing: credentials bound before the cutoff stay dead (R34), and the users sign in again. | DC 8, 01 R14 |
| R31 | **A profile change on an assignment ends nothing.** The new profile applies to the next request: the edge's cache entry is dropped by `kn.inval.principal.<userId>`, and core reads it per request. A token's `profile_id` claim stays stale until its refresh and is never read for authorization (C1). | spec p1/06, §5 Q3 |
| R32 | **A realtime socket** is bound to its token's assignment and closes with `4001` when the assignment stops being live (the hub's recompute on `kn.inval.principal` and on `kn.inval.org-node`, spec p2/02). Until slice 05 opens sockets to non-root bindings (R28 refuses `/ws/realtime`), only root sockets exist. | spec p2/02 |
| R34 | **An access cutoff is durable.** `org_assignment.access_cutoff_at` is set to the write's time when the assignment's `status` becomes `SUSPENDED`; `org_node.access_cutoff_at` when the node's status becomes `SUSPENDED`, and when a move puts it under an effectively suspended node. An assignment's **cutoff** is the latest of its own and of its node's and every ancestor's (through 01's closure). A credential bound to an assignment is dead when it was bound at or before the cutoff: a grant by `bound_at`, an access token by `iat`, a PAT by `createdAt`, a device approval by its time (compared in whole seconds; equal counts as before, so it fails closed). The edge (R25), kn-identity's redemption, refresh, switch, rules and gap sweep (R15, R17, R20, R23, R29, R30) and core's PAT job (C7) apply it. A cutoff is never cleared: resuming restores nothing. | spec p1/09b (`statusChangedAt`) |

## 3. Deliberate changes

No reference: these are the extractor's design calls on top of the README's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The profile is read on the server from the bound assignment; the token only names the assignment.** The token's `profile_id` and `profile_name` stay informational, as today. | no | Kelta Next already never authorizes from the token's `profile_id` (edge `principal.rs:56`, core `principal::read`); today's Kelta did, and a reassigned user kept the old profile until expiry. Naming the assignment and reading its profile keeps that fix and makes the switch the only thing a token decides. |
| C2 | **`org_assignment` is the one store; `platform_user.profile_id` becomes its projection.** The column stays, written only by the projection function `org_assignment_project()`, an `AFTER INSERT OR UPDATE OR DELETE` trigger on `org_assignment` for root rows. It sets the transaction-local flag `kn.profile_projection` around its write, and a `BEFORE INSERT OR UPDATE OF profile_id` trigger on `platform_user` refuses a non-null `profile_id` written without it (a depth test such as `pg_trigger_depth() = 1` would pass any other trigger's write). Every creation path inserts the user with `profile_id` null, then its root assignment, in one transaction. The projection's `UPDATE` fires `user_identity_security` (migration 0020) as a users write does, so the `org-assignments` hooks take the users write's early guards for a root row (`kn_identity_require_admin_guard()`, `kn_identity_require_guard()`, spec p2/20), in the users write's lock order. The `users` hook of R3 writes the root assignment through the same check functions as the `org-assignments` hooks (one implementation in `core-org-tree`). Every reader of `platform_user.profile_id` is classified in the PR: one that means "the caller" reads the bound assignment (core's principal read, config plans' actor, record writes' actor); one that means "who holds this profile" reads `org_assignment` at any node (`PROFILE_IN_USE`, the delegation-profile and service-profile triggers, spec p2/14's profile bindings); one that means tenant-wide authority keeps reading the projection, which is the root assignment's (R8). A scan test lists the classified readers. | yes (`users.profileId` reads the root assignment) | The README promises that with one node everything behaves as today, so the users API, its admin pages, invitations, JIT and every fixture keep setting `profileId`. A projection written by one trigger keeps a single source of truth, and the readers that mean "tenant-wide" (the root assignment) need no rewrite. Dropping the column would rewrite every creation path in a security slice for no new job. |
| C3 | **The root assignment is only the one at the root node;** there is no special flag. | yes | One rule (`orgNode` = the tenant's root, whose id is the tenant's, 01 C2) instead of a second marker that could disagree. |
| C4 | **kn-identity's grant stores the binding** (`identity.grant.org_assignment_id`, `org_node_id` and `bound_at`, all `NOT NULL`, no foreign key across services), so revocation selects by assignment or node: `Selector::Assignment(id)` and `Selector::Nodes(ids)`, still one user under the lock (spec p1/09b). kn-identity's migration revokes every live grant that has no binding (reason `binding-missing`); nothing is in production, and their access tokens, which carry no `org_node`, are refused by R25 anyway. `identity.grant_token` gains `revoked_at` and `revoke_reason` for a revoke by token (R21), which the refresh, the delegated cascade and spec p5/01 C8 (11)'s source check read. | no | The revoke procedure is per user and per selector today; the binding on the grant is what lets R29 and R30 pick exactly the affected grants. A switch keeps the grant live, so ending its old access tokens needs a revoke by token. |
| C5 | **An assignment's user and node never change.** | yes (R1) | A token names an assignment id; if the id could move to another node, a token minted at one node would act at another. Delete and create makes every move a revocation. |
| C6 | **`lastUsedAt` on the assignment** decides R11 (b) and the picker's order, written by core's existing login recording. | yes (read-only attribute) | One place, already called at every sign-in, and readable by the shell and the provider console. No per-browser "last assignment" state: a switch in one tab is what the next silent sign-in picks. |
| C7 | **Invalidation reuses `kn.inval.principal.<userId>`** for every assignment write, and adds **`kn.inval.org-node.<nodeId>`** for a node's status change and for a move, enqueued in the node write's transaction (01's `core-org-tree` hooks). kn-identity's user rule ends grants whose assignment is no longer live; its new node rule reads the subtree's node ids from core (`GET /internal/org-nodes/{t}/{id}/subtree`, at most `quota.max-org-nodes` ids, 01 R23) and ends, user by user, every grant bound to one of them. The edge drops the tenant's principals on a node event. Core revokes an assignment's PATs in the writing transaction (one user's), and a node's subtree PATs in a job the node write enqueues (`org-node-pat-revoke`, batches of 500, one `TenantTx` each). Both rules and the job read cutoffs (R34), never the current status. | no | The principal event already drives identity's user rule, the edge's cache and the realtime recompute: an assignment is part of the principal. A node suspension can touch thousands of users and their PATs, so the node write holds one cutoff and one event, not one row per user; the cutoff refuses every affected credential at the edge before the revokes finish. |
| C8 | **New revocation reasons:** on a grant `assignment-removed`, `assignment-suspended`, `node-suspended` and `binding-missing` (C4); on a `grant_token`, `assignment-switch` (R21). kn-identity's `Reason` and both `revoke_reason` `CHECK`s. | no | The audit trail and `identity_grants_revoked_total{reason}` say why access ended. |
| C9 | **The switch is the refresh grant plus one parameter, `org_assignment`,** not an RFC 8693 token exchange. The parameter is not `audience` or `resource`, which name where a token is used, not as whom. | yes | The refresh credential proves the caller holds the grant; an access token alone does not, and an exchange on one would let a leaked access token buy the grant's next refresh token and spend the victim's. The refresh grant already has every check a switch needs (user, consent, client, DPoP, reuse) and the user lock; a second grant would copy them. Any OAuth library sends an extra form field on a refresh. |
| C10 | **A switch rebinds the grant instead of minting a second one.** | yes (old access tokens stop working) | "A session has one active assignment" (README → The model). Two grants would let one sign-in act at two nodes at once and would double every revocation. |
| C11 | **`prompt=select_account` and `account_selection_required`** are OIDC Core's own values, not new ones. | yes | Clients already know them. |
| C12 | **The interim edge allow-list (R28)** (replaced by slice p9/04: the edge now decides by each operation's `x-kn-tree` tag, and `NON_ROOT_ROUTES` is deleted) lives in kn-edge as one constant, `NON_ROOT_ROUTES`, with a test that names each entry and the slice that added it. | yes (`403` for a non-root binding) | Every service but core ignores `nid` until slices 03–07; without the guard a non-root assignment whose profile holds `MANAGE_USERS` would act tenant-wide in kn-identity's admin routes, kn-files or a module route. The edge is the one place every service's traffic passes, so one list fails closed everywhere. It is a mechanism, not configuration: no tenant or operator wants it different (CLAUDE.md rule 1). |
| C13 | **`nid` and `aid` are optional in the assertion schema but both required with `sub`.** kn-sdk-rust's `kn_service::assertion::Assertion` gains `nid` and `aid` (`Option<Uuid>`); its verifier refuses `sub` without both. | no | Every service reads the binding the same way from one verifier, and an old edge (no `nid`) is refused, not trusted. `aid` tells a re-created assignment from the removed one (R26). |
| C14 | **The principal read takes `orgAssignment`** and answers the assignment's profile, permissions, platform-admin flag, status and cutoff. Without the parameter it answers the user's status fields only: no profile, empty `systemPermissions`, the platform-admin flag false. kn-identity's `authority::read` passes the assertion's `aid`. | no | One internal route and one cache shape for both callers, and a reader that forgets the binding gets nothing rather than the root's permissions. |
| C15 | **The picker is not a consent:** it runs before consent and is never remembered per client. | yes | The choice is where to work, not what a client may do; remembering it per client would make two clients of one user disagree. |
| C16 | **The shell switches through the auth port.** kn-shell gains `switchAssignment(id)` in `src/auth/` (a refresh with `org_assignment` under the refresh Web Lock, `writeSession`, the token change feed, then a reboot that re-reads `/api/me` and the manifest), and a user-menu action, `shell.switch-assignment`, shown only with more than one live assignment, listing `GET /api/me/org-assignments`. On `insufficient_user_authentication` it re-authorizes with `prompt=select_account`. It maps `error=access_denied` with "No active assignment" to §5 Q1's message (`src/auth/login.ts`), and its boot error page for a `403 ORG_NODE_NOT_ENFORCED` offers "Choose where to work", which re-authorizes with `prompt=select_account`. | yes | The plumbing every switcher needs lives in the auth port, which already serializes refreshes across tabs. The provider console's tree switcher, and kn-apple's, are slice 13's. |
| C17 | **Ending access is a durable cutoff, not a check of the current state** (R34). | yes (a resume restores nothing) | Identity's rules run after an asynchronous hop; read from the current status, a suspend followed by a resume before they run would revoke nothing, and a resume that revokes would end access it should not. A cutoff stamped at the write, as spec p1/09b's `statusChangedAt` does for users, gives the same answer whenever and however often a rule runs, and lets the edge refuse at once without waiting for the revokes. |

### The shape

```sql
CREATE TABLE org_assignment (
    id           uuid PRIMARY KEY,                      -- UUIDv7
    tenant_id    uuid NOT NULL REFERENCES tenant (id) ON DELETE RESTRICT,
    user_id      uuid NOT NULL,
    org_node_id  uuid NOT NULL,
    profile_id   uuid NOT NULL,
    status       text NOT NULL DEFAULT 'ACTIVE' CHECK (status IN ('ACTIVE', 'SUSPENDED')),
    access_cutoff_at timestamptz,                                              -- R34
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

ALTER TABLE org_node ADD COLUMN access_cutoff_at timestamptz;                  -- R34
```

RLS enabled and forced with the one `tenant_isolation` policy in 01 C6's form. The table is
tenant-scoped in this slice; whether slice 03 gives it the reach policy (so a node admin sees only
assignments in reach) is slice 03's and 07's call, and the `org_node_id` column is named so it can.
`docs/schema.md` wins on convention names, as in 01.

The migration, in one transaction: the table and its policy; `org_node.access_cutoff_at`; the C2
triggers; the delegation- and service-profile triggers moved from `platform_user` to
`org_assignment`. It writes no rows: a root needs the `root` type, which the core package load
brings after the migrations, and 01 R7 makes `create_root` the one writer of a root.

A post-migrate step, `create-root-assignments`, runs after 01's `create-org-tree-roots`, one
`TenantTx` per tenant that is not `DECOMMISSIONED`. It refuses a tenant without a root. It creates
one root assignment per user with a `profile_id`, through R3's write path with its audit events
(R4; the projection already holds that value); binds every PAT to its user's root assignment, and
revokes one whose user has none (markers through the outbox). It is idempotent. kn-identity's
migration revokes every grant without a binding (C4).

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| `org_node_id` on records, the node binding of `TenantTx`, the reach policy, the root role | Data-plane enforcement | slice 03 |
| `x-kn-tree` on every operation; the end of the interim allow-list (R28) | Fail-closed tagging | slice 04 |
| Node admins writing assignments inside their reach; `assignableProfiles`; invitations to a node | Delegated administration | slice 07 |
| A node's own sign-in methods, password and MFA policy (today's profile-keyed rules already apply to the picked assignment, R33) | Node settings and SSO | slices 08, 09 |
| An authorization parameter that preselects a node (a deep link, a custom domain's default node) | It needs the host-to-node mapping | slice 10 |
| `orgNodeId` in the event envelope, module calls' caller node, kn-files and kn-mcp honoring `nid` | Async and module surfaces | slice 06 |
| The provider console's tree switcher; kn-apple's switcher; `kn auth switch` in kn-cli | Console | slice 13 |
| Guests: a guest request has no `sub`, so no assignment and no `nid` | Slice 03 decides which node a guest reads at | slice 03 |
| A quota on assignments per user or per tenant | Bounded by users × nodes, both bounded; nothing measured needs it | slice 11, if a provider asks |

## 5. Open questions

For Craig: product calls only, each with a recommendation. All five are decided as recommended:
Craig, 2026-12-12, "accept all five recommendations".

- **Q1. What does a user with no live assignment get at sign-in?** ✅ Decided as recommended (Craig, 2026-12-12). *Recommendation:* the client
  gets `access_denied` ("No active assignment", R13), and the shell shows "Your account has no
  access to this workspace. Contact your administrator." with a sign-out button. The user is still
  signed in to kn-identity, so they can manage their password and MFA. The alternative, refusing
  the sign-in form itself, would tell an attacker which emails have no assignment.
- **Q2. Does a switch move only this sign-in, or every device's?** ✅ Decided as recommended (Craig, 2026-12-12). *Recommendation:* only this grant
  (this browser's shell, or this app install), R21. A person working for two customers on two
  devices keeps each where it is; tabs of one browser share the shell's session and move together.
  The next silent sign-in on any device starts at the last assignment used (C6).
- **Q3. Does changing the profile of a live assignment end its sessions?** ✅ Decided as recommended (Craig, 2026-12-12). *Recommendation:* no, as
  today for `users.profileId` (R31): the new profile applies to the next request on the server,
  which is stricter than ending sessions would be for a downgrade and smoother for an upgrade.
  Removing or suspending the assignment does end them (R29).
- **Q4. May slice 02 merge before slice 03?** ✅ Decided as recommended (Craig, 2026-12-12). *Recommendation:* yes, as its own security PR, once
  its tests pass. The interim edge allow-list (R28) means a non-root assignment can sign in,
  switch, boot the shell (its own `/api/me`, settings and UI) and manage its own sessions and
  factors, and nothing else, until slices 03–07 scope each surface; root
  bindings, which every existing user holds, behave as today. Two reviews of half the size each
  are easier to check than one. The alternative is one PR for both, which the README allows.
- **Q5. May the switch be a refresh instead of the RFC 8693 exchange the README's design call 8
  names?** ✅ Decided as recommended (Craig, 2026-12-12): the refresh-based switch replaces the
  exchange, and the README's design call 8 now says so. The reviewer bot showed (§9 B1) that an exchange on an access token lets a leaked one
  buy the grant's next refresh token and spend the victim's, and renews grants that have no
  refresh family. *Recommendation:* yes: the switch is the refresh grant plus the parameter
  `org_assignment` (R19, C9), from first-party clients only. Users see the same thing; a
  third-party app re-authorizes with `prompt=select_account` instead. The alternative, an exchange
  that issues only an access token and never rotates, still trusts a bearer token to pick the
  user's strongest assignment.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/` (every case `forSlice('p9/02')`). Internal
rules are tests the implementer writes; the names below are the ones this spec expects, and the
PR may rename them by updating this table. Cases that need `GET /api/me` to answer `200` bind
"Marketing User", a built-in profile that holds `API_ACCESS` and is not Standard User ("Read Only"
lacks `API_ACCESS`).

| Rule | Test | Where |
|---|---|---|
| R1 | `assignments.spec.ts › one assignment per user per node` (the pointer `/data/relationships/user`), `assignments.spec.ts › user and node are immutable` | Kelta Next suite (black-box) |
| R2 | `assignments.spec.ts › references are checked`; `core_org_tree::assignments::it::service_and_delegation_profiles_are_refused`, `…::service_principal_assignments_are_their_owners` | black-box; kn-core DB tests |
| R3, C2 | `assignments.spec.ts › users.profileId is the root assignment`; `kn_core::schema::tests::profile_id_has_one_writer` (a direct `UPDATE` or `INSERT` of `platform_user.profile_id` is refused), `…::another_trigger_cannot_write_profile_id`; `core_org_tree::assignments::it::a_root_write_takes_the_identity_guards`; `kn_core::scans::profile_id_readers_are_classified` | black-box; kn-core DB tests; kn-core scan test |
| R4 | `migrate::it::root_assignments_follow_the_roots` (a user without a profile gets none), `…::refuses_a_tenant_without_a_root`, `…::pats_are_bound_or_revoked`, `…::create_root_assignments_is_idempotent`; `kn_identity::migrate::it::unbound_grants_are_revoked` | kn-core and kn-identity DB tests |
| R5 | `assignments.spec.ts › a portal user holds assignments` | Kelta Next suite (black-box) |
| R6 | `assignments.spec.ts › a node an assignment names is not deleted`; `core_org_tree::assignments::it::a_profile_held_only_below_the_root_is_in_use` | black-box; kn-core DB test |
| R7 | `assignments.spec.ts › a member neither writes nor lists assignments` (needs `MEMBER_TOKEN`); `kn_core::wiring::tests::agent_tiers_match_the_write_permission` | black-box; kn-core unit test |
| R8 | `core_org_tree::assignments::it::a_tenant_admin_cannot_change_a_grant_holders_root_assignment`, `…::the_last_platform_admin_is_kept`, `…::auth_methods_lockout_is_kept`, `…::a_non_root_assignment_does_not_count` | kn-core DB tests |
| R9 | `core_org_tree::assignments::it::each_write_audits_and_invalidates`, `…::every_write_bumps_the_user_epoch`; kn-protocol `schemas/events/examples/audit.org-assignment.*.json` validate | kn-core DB tests; kn-protocol check |
| R10 | `assignments.spec.ts › another tenant's user, node or profile is not a reference` (needs tenant B) | Kelta Next suite (black-box) |
| R11, C15 | `sign-in.spec.ts › one assignment signs in without a picker`, `sign-in.spec.ts › several assignments show the picker once, then the last used`, `sign-in.spec.ts › prompt=select_account shows the picker`; `kn_identity::it::consent::the_pick_comes_before_consent`, `kn_identity::it::picker::the_pick_is_not_remembered_per_client` | black-box; kn-identity DB tests |
| R12 | `sign-in.spec.ts › the picker refuses an assignment that is not the user's`; `kn_identity::it::picker::ticket_is_bound_to_the_browser`, `…::a_spent_ticket_spends_nothing`, `…::an_expired_ticket_answers_400` | black-box; kn-identity DB tests |
| R13 | `sign-in.spec.ts › no live assignment answers access_denied` | Kelta Next suite (black-box) |
| R14 | `sign-in.spec.ts › prompt=none that needs the picker answers account_selection_required` | Kelta Next suite (black-box) |
| R15 | `kn_identity::it::headless::link_code_takes_the_default_rule`, `kn_identity::it::direct::direct_login_takes_the_default_rule`, `kn_identity::it::device::takes_the_approvers_binding`, `…::an_approval_before_the_cutoff_is_refused` | kn-identity DB tests |
| R16, C6 | `sign-in.spec.ts › several assignments show the picker once, then the last used` (`lastUsedAt` is set); `kn_identity::it::bind::every_binding_records_the_use`, `…::a_failed_record_decides_nothing` | black-box; kn-identity DB tests |
| R17 | `kn_identity::it::token::redemption_refuses_an_assignment_suspended_after_the_code` | kn-identity DB test |
| R18 | `sign-in.spec.ts › the access token names the assignment and its profile`; `kn_identity::it::service_tokens::carry_the_root_assignment`, `kn_identity::it::delegation::carries_the_source_binding`, `…::refuses_a_source_binding_that_differs`, `…::refuses_a_token_revoked_by_token`, `kn_identity::it::connected_apps::machine_token_carries_the_root_assignment`, `kn_identity::it::id_token::carries_the_binding_when_listed`; kn-protocol `access-token-claims.v1` examples validate | black-box; kn-identity DB tests; kn-protocol check |
| R19, C9 | `switch.spec.ts › a switch is a refresh that names the assignment`, `switch.spec.ts › a client that is not first-party cannot switch`; `kn_identity::it::switch::runs_every_refresh_check`, `…::a_grant_without_refresh_cannot_switch`, `…::dpop_bound_grant_needs_a_proof` | black-box; kn-identity DB tests |
| R20 | `switch.spec.ts › a target that is not the user's live assignment is invalid_target`; `kn_identity::it::switch::a_target_the_sign_in_does_not_satisfy_needs_step_up` | black-box; kn-identity DB test |
| R21, C10 | `switch.spec.ts › a switch rebinds the grant and ends the old token`, `switch.spec.ts › a refresh after a switch keeps the new assignment`; `kn_identity::it::switch::revokes_the_old_access_tokens_by_token`, `…::cascades_to_delegated_grants_of_those_tokens` | black-box; kn-identity DB tests |
| R22 | `kn_identity::it::switch::audits_the_switch` | kn-identity DB test |
| R23 | `kn_identity::it::refresh::a_suspended_assignment_ends_the_grant`, `…::a_refresh_racing_a_switch_never_mints_the_old_binding` | kn-identity DB tests |
| R24 | `kn_core::authz_it::pats::a_pat_is_bound_to_the_minting_assignment`, `…::the_admin_route_binds_an_assignment_of_the_owner`; `kn_edge_core::pat::tests::lookup_carries_the_binding` | kn-core DB tests; kn-edge unit test |
| R25, C14 | `kn_edge_core::pipeline::tests::a_token_without_binding_is_refused`, `…::a_suspended_assignment_is_revoked`, `…::another_users_assignment_is_revoked`, `…::a_token_on_another_node_is_revoked`, `…::cache_is_keyed_by_assignment`; `kn_core::authz_it::principal::answers_the_assignment_profile`, `…::without_an_assignment_answers_no_permissions`, `…::platform_admin_needs_the_root_binding`; `kn_identity::it::bearer::verify_bearer_refuses_an_unbound_token` | kn-edge unit tests; kn-core and kn-identity DB tests |
| R26, C13 | `kn_service::assertion::tests::sub_without_nid_or_aid_is_refused`; `kn_core::authz_it::caller::profile_comes_from_the_assignment`, `…::a_recreated_assignment_is_not_the_old_one`, `…::a_suspended_node_is_refused_at_once` | kn-sdk-rust unit test; kn-core DB tests |
| R27 | `sign-in.spec.ts › /api/me names the active assignment`, `switch.spec.ts › /api/me/org-assignments lists only the caller's live assignments` | Kelta Next suite (black-box) |
| R28, C12 | `switch.spec.ts › a non-root binding passes only the allow-list` (the boot loads, own sessions and factors pass; a claim link is refused); `kn_edge_core::tree_guard::tests::every_entry_names_its_slice`, `…::refuses_realtime_and_module_routes` | black-box; kn-edge unit tests |
| R29 | `revocation.spec.ts › removing an assignment ends its tokens` (a re-created assignment at the node revives nothing), `revocation.spec.ts › suspending an assignment ends its tokens`; `kn_core::authz_it::pats::removing_the_assignment_revokes_its_pats`; `kn_identity::it::sweeps::the_user_rule_reads_the_cutoff`, `…::the_gap_sweep_runs_the_assignment_rules` | black-box; kn-core and kn-identity DB tests |
| R30, C7 | `revocation.spec.ts › suspending a node ends the tokens below it`; `kn_identity::it::sweeps::node_rule_ends_the_subtree`, `…::a_resume_before_the_node_rule_still_revokes`; `kn_core::org_tree_it::status_change_enqueues_a_node_event`, `…::a_move_under_a_suspended_node_stamps_the_cutoff`, `kn_core::jobs_it::node_pat_revoke_runs_in_batches` | black-box; kn-identity and kn-core DB tests |
| R31 | `revocation.spec.ts › a profile change applies to the next request and ends nothing` | Kelta Next suite (black-box) |
| R32 | `kn_core::realtime::it::a_suspended_assignment_closes_the_socket`, `…::a_node_event_recomputes` | kn-core DB tests |
| R33 | `kn_identity::it::mfa::the_picked_profile_decides_mfa` (a non-root administrator with no root assignment is asked for a factor), `kn_identity::it::sign_in::the_method_is_judged_on_the_picked_profile` (a password sign-in restricted to Standard User cannot pick or switch to an administrator assignment) | kn-identity DB tests |
| R34, C17 | `revocation.spec.ts`'s three ending cases (still refused after a resume or a re-create); `kn_core::org_tree_it::the_cutoff_is_inherited_through_the_closure`; `kn_edge_core::pipeline::tests::a_credential_at_the_cutoff_is_refused` | black-box; kn-core DB test; kn-edge unit test |
| C1 | `revocation.spec.ts › a profile change applies to the next request and ends nothing` (the claim is stale and unread); `kn_core::scans::no_reader_of_the_profile_id_claim` | black-box; kn-core scan test |
| C3, C5 | R1's and R3's tests | black-box |
| C4, C8 | `kn_identity::it::revoke::assignment_and_node_selectors`, `kn_identity::store::tests::reasons_match_the_checks` (grant and token) | kn-identity DB and unit tests |
| C11 | R11's and R14's tests | black-box |
| C16 | `kn-shell src/auth/switch.test.ts › switch refreshes under the refresh lock and reboots`, `…› step-up re-authorizes with select_account`, `src/auth/login.test.ts › no active assignment shows its message`, `src/boot/machine.test.ts › a refused boot offers choose where to work`, `src/chrome/UserMenu.test.tsx › switch action shows only with several assignments` | kn-shell unit tests (vitest) |

### What the build settled

The implementation PR found these gaps and settled them here. None changes a design call.

- **Where the tests live.** The tests this table names under `core_org_tree::assignments::it`
  and `authz_it::{pats, principal, caller}` need the HTTP gate, so they are in
  `kn_core::authz_it::org_assignments` under the same names; `migrate::it` and `jobs_it`'s are in
  `kn_core::org_tree_it::assignments`. kn-identity's are in `kn_identity::it::{picker, switch,
  bind, token, bearer, id_token, direct, mfa, sign_in, sweeps, revoke}`.
- **The delegation grant's claim** is `org_assignment`, snake_case like every claim of the grant
  (`tenant_id`, `source`), not R18's `orgAssignment`.
- **The menu action `shell.switch-assignment`** (C16) is a `ui-menus` action, so ops/ui-portability
  R14c needs every renderer that draws ui-menus to implement it. The apple renderer's form is
  the one §5 Q5 gives a client that cannot switch in place: it signs the workspace in again with
  `prompt=select_account`, kn-identity's picker chooses, and the new session replaces the old,
  whose refresh grant is revoked as sign-out revokes it. Its in-app switcher stays slice 13's.
- **`GET /api/me/org-assignments`** is an agent tool (`listMyOrgAssignments`, read, toolset `me`),
  as `/api/me` is; it needs `API_ACCESS` only. R27's included node carries `nodeType` as
  `org-nodes` serves it, an attribute holding the type's name.
- **R1's conflict** answers at `source.pointer` `/data/relationships/user`, with `meta.fields`
  `["user", "orgNode"]`.
- **A PAT's binding.** The self-service mint binds the caller's own assignment and ignores an
  `orgAssignment` relationship; the admin mint reads it and defaults to the user's root.
- **kn-shell's switch** reboots with a full load of `/{slug}/app`; the other tabs follow through
  the storage key `kelta_auth_assignment_switched:<slug>` (Q2: one browser, one assignment).
- **The edge.**
  - A delegated token's acting principal (`act.sub`) is read without `orgAssignment` (status and
    delegation profile only); the caller is read with the token's `aid`, and the cutoff uses the
    delegated token's own `iat`.
  - `NON_ROOT_ROUTES` matches the base, the method and the exact path (one `*` segment), since
    `core.api` is a catch-all; safe mode's entries are `GET /api/ui/safe/manifest` and
    `/messages`, and a `GET` entry does not admit `HEAD`.
  - The binding checks (`401`) run before the tree guard (`403`), both before the route check; a
    guard refusal is not `access.denied`. Reasons: a binding that is no longer live `revoked`,
    missing claims `binding`, the guard `org-node-not-enforced`.
  - A node invalidation the platform owns drops every cached principal (fail closed).
- **kn-identity.**
  - A pick carries the time it was read; redemption judges the cutoff against it, and a grant's
    `bound_at` is the database clock.
  - Revoke reasons: a missing assignment or one at another node `assignment-removed`; an
    effectively suspended node `node-suspended`; anything else `assignment-suspended`; the
    delegated grants a switch cascades to `assignment-switch`.
  - The node rule is its own durable consumer, `kn-identity-org-nodes`.
  - R20's method check reads `grant.sign_in_method` (migration `0019`; null is password). R33's
    step-up is a fresh sign-in (`prompt=login`, the target preselected).
  - R33 holds on every authentication path through one check (`assignments::method_allows`):
    password, recovery, magic link, MFA, federation, delivery and headless. A path that cannot
    know the pick yet judges the default pick, or the root when the picker decides; an unmet MFA
    rule at the pick asks a fresh sign-in. A user with no live assignment is judged by the user
    type alone, as a user without a profile was (a method that names profiles refuses them), so
    an unrestricted method authenticates and R13 answers `access_denied` at the pick, not a
    failed sign-in (`assignments::method_allows`).
    Headless signup judges the app's signup profile, its only assignment.
  - No live assignment: direct login `403 access_denied`; a headless link code `invalid_grant`,
    the link unspent; a device approval made before this slice `invalid_grant`. Service and
    machine tokens need a live root assignment.
- **kn-core.**
  - Deleting a profile an assignment holds answers `409 REFERENCED_RECORD`, today's code.
  - While a root assignment is suspended, `platform_user.profile_id` reads null, so the
    last-admin and lockout guards count live roots only; `org-assignments` is one of the
    collections the lockout guard runs on (`409 AUTH_METHODS_LOCKOUT`).
  - `create-root-assignments` gives anonymized and service users a root assignment too, and
    revokes unbound PATs as `assignment-removed`.
  - A node event's PAT revocation acts as the node's writer, or as the system grant cleanup when
    there is none; the cutoff is stamped only when a strict ancestor is suspended.
  - A users create audits `org-assignment.created` (R9), so provisioning emits one per admin.
  - A `profileId` write enqueues two `kn.inval.principal` messages (users and the assignment);
    that is harmless.
  - `org_assignment` → `platform_user` restricts a delete, as PATs do.
  - `/internal/principals` without `?orgAssignment` answers without a profile, permissions or
    admin flag; a caller that needs them passes `?orgAssignment=root`.
  - Realtime groups sockets by access token (`jti`), not by user, so a user's two sockets on two
    assignments are judged each on its own.

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `schemas/identity/access-token-claims.v1.schema.json`: `org_node`, `org_assignment` (UUIDs),
  required on every `auth_method` (R18); the examples gain them.
- `schemas/internal/kn-assertion.v1.schema.json`: `nid` and `aid` (UUIDs), both required with
  `sub` (C13).
- `openapi/internal/tenancy.yaml`: the principals route's `orgAssignment` query parameter (C14);
  `POST /internal/org-assignments/{tenantId}/{id}/uses` (R16); `GET
  /internal/org-nodes/{tenantId}/{id}/subtree` (C7).
- `schemas/internal/principal.v1.schema.json`: an `assignment` member `{id, orgNodeId, status,
  effectivelySuspended, accessCutoffAt}`; without `orgAssignment` no profile and empty
  `systemPermissions` (C14).
- `schemas/internal/org-node-subtree.v1.schema.json` (new): node ids with their cutoffs (C7, R34).
- `schemas/internal/user-lookup.v1.schema.json`: `assignments`, the user's live ones with node
  name, node type display name, profile id and name and `lastUsedAt` (R11, R12, R33).
- `schemas/internal/pat-lookup.v1.schema.json`: `orgAssignmentId`, `orgNodeId`, `createdAt` (R24,
  R34).
- `schemas/modules/delegation-grant.v1.schema.json`: the source's `orgAssignment` (R18).
- `schemas/identity/clients.v1.schema.json`: `idTokenClaims` may list `org_node` and
  `org_assignment` (R18).
- `openapi/identity/oidc.yaml`: the refresh grant's `org_assignment` parameter and its errors
  `invalid_target` and `insufficient_user_authentication` (R19–R21); `prompt=select_account` and
  `account_selection_required` (R11, R14); discovery's `claims_supported`.
- `openapi/core/me.yaml`: `/api/me`'s two relationships and `GET /api/me/org-assignments` (R27).
- The admin PAT route's OpenAPI (spec p2/01): the `orgAssignment` relationship (R24).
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
    projection's one-writer triggers, the moved profile triggers, the node cutoff.
  - `/kn-core/crates/core-identity-data/src/me.rs`: R27, what a caller learns about its own
    binding and assignments.
  - `/kn-core/crates/core-realtime/`: R32, which socket stays open for which binding.
  - `core-identity-data/src/users.rs` and `pats.rs` are listed already; so are kn-identity and
    kn-edge whole, `core-org-tree` (01), `core-authz`, and kn-sdk-rust's `kn-service` assertion and
    `kn-revocation`. kn-shell's `src/auth/**` is listed already (spec p5/10).
- kn-core `CLAUDE.md` and `docs/schema.md` (the table, C2's projection, the cutoffs),
  `docs/system-collections.md` (generated), `docs/authorization.md` (the caller's profile from the
  assignment).
- kn-identity `.claude/docs/`: `oidc.md` (the picker, R33), `refresh.md` (the switch),
  `revocation.md` (the reasons, the selectors, revoke by token, the node rule), `sessions.md` (the
  user rule, the node rule, the cutoffs).
- kn-edge `CLAUDE.md` (the principal key, `nid` and `aid`, the cutoff, the allow-list).
- kn-sdk-rust's `kn-service` docs (`nid`, `aid`).
- `acceptance/org-tree/README.md` (its environment and files) and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `core.authz.org-assignments` turns green, with the tests above.
- [`README.md`](README.md): slice 02's row.
- This status line.

## 9. Reviewer bot

Security slice: the reviewer bot reviewed this spec and its cases at `081c5f58` on the spec's PR
([#1027](https://github.com/kelta-io/kn-dev/pull/1027), "Reviewer bot: spec p9/02"): 7 blockers,
13 should-fix, 13 nits. Each is answered below, in this spec and its cases.

| # | Finding | Disposition |
|---|---|---|
| B1 | The exchange takes a bare access token, so a leaked one buys the next refresh token, spends the victim's, and renews grants with no refresh family; grant-level revocation cannot end the switched-away token | **Fixed differently: the switch is the refresh grant plus `org_assignment`** (R19, C9). The refresh credential proves possession, a grant without a refresh family cannot switch, and every refresh check comes with it. Old access tokens are revoked by token (`grant_token.revoked_at`, C4, R21), which the delegated cascade and p5/01 C8 (11) read. `assignment-switch` is a token-level reason (C8). Cases rewritten (`switch.spec.ts`). It departs from design call 8's RFC 8693, so it went to Craig as §5 Q5, decided as recommended. |
| B2 | Revocation reads the current state after an async hop, so a suspend then resume revokes nothing | **Accepted.** Durable cutoffs on the assignment and the node, inherited through the closure (R34, C17), applied by the edge, identity's redemption, refresh, switch, rules and gap sweep, and core's PAT job; R29 and R30 revoke by cutoff. Core's check stays liveness: it never sees the credential's `iat`, and the edge sits in front of every service. The cases now assert "still refused after the bound". |
| B3 | Profile-keyed MFA and sign-in method rules are judged on the projection before the pick | **Accepted.** R33 judges both on the picked assignment, in the picker, the default rule and the switch (`insufficient_user_authentication`, R20); tests for both scenarios in §6. |
| B4 | The migration inserts roots before the package brings the `root` type, and writes a root outside `create_root` | **Accepted.** The migration writes no rows; the post-migrate step `create-root-assignments` runs after `create-org-tree-roots` and refuses a tenant without a root (§3 The shape). |
| B5 | "Read Only" lacks `API_ACCESS`, so cases expecting `/api/me` 200 cannot pass | **Accepted.** The switch and revocation cases bind "Marketing User"; "Read Only" stays only where claims or assignment rows are checked. |
| B6 | The removal case's second sign-in lands on the last-used reseller | **Accepted.** `tokenFor` always signs in with `prompt=select_account` and picks; the case no longer switches. |
| B7 | `tearDown` deletes the type before the extra node | **Accepted.** `tearDown` takes extra nodes and deletes them first. |
| S1 | R28 misses identity's own bearer routes and blocks the per-user security routes | **Accepted.** R25 covers every edge-verified route and `verify_bearer` refuses an unbound token; the per-user routes and the device approval are on the list; the case adds the boot loads, own sessions and factors, and a refused claim link; realtime and module routes are an edge unit test (they need a socket and a module in the stack). |
| S2 | A non-root binding cannot boot the shell, and R11 (b) makes that permanent | **Accepted, both fixes.** The boot loads are on the list (R28), and the shell's refused boot offers "Choose where to work" (C16). |
| S3 | A principal read without a binding answers the root's permissions; `platform_admin` ignores the binding | **Accepted.** Fail closed without `orgAssignment` (C14); identity passes `aid`; `platform_admin` only with the root binding (R25, R26). |
| S4 | `nid` alone cannot tell a re-created assignment from the removed one | **Accepted.** `aid` in the assertion (R26, C13); the removal case re-creates one at the node. |
| S5 | The one-writer trigger misses `INSERT`; the projection trips 0020's guards; `user_epoch` unsaid | **Accepted.** `BEFORE INSERT OR UPDATE OF profile_id`, users inserted with `profile_id` null, the early guards in the users write's order (C2); every assignment write bumps `user_epoch` (R9). |
| S6 | R8 names a guard that does not exist and skips C23, `LAST_PLATFORM_ADMIN` and `AUTH_METHODS_LOCKOUT` | **Accepted.** R8 lists exactly those, run by the hooks on root rows; the test names follow. |
| S7 | R2 gets the `SERVICE` writers and their answers wrong | **Accepted.** Each owner writes its principals' assignments; others get the existing `403`s (R2). |
| S8 | An admin-minted PAT would bind the admin's assignment | **Accepted.** A PAT is bound to a live assignment of its owner; the admin route takes `orgAssignment` (R24). |
| S9 | A delegated token from a PAT cannot learn its binding | **Accepted.** The delegation grant carries the source's `orgAssignment`; identity checks it against the source (R18, §7). |
| S10 | The device grant never goes through R11 | **Accepted.** It takes the approver's binding, re-checked at redemption (R15). |
| S11 | The switch lacks the refresh grant's checks; third-party apps could rebind; the refresh reads the binding without the lock | **Accepted**, mostly by B1's design: the switch is a refresh, limited to first-party clients; `actor_token` no longer applies. R23 reads the binding under the lock at step 9. |
| S12 | The removal case passes even if nothing is revoked | **Accepted.** It re-creates an assignment at the node and expects the old token still `401` past the bound. |
| S13 | `ADMIN_TOKEN` must be an OIDC access token | **Accepted.** The suite README says so, with its lifetime. |
| N1 | README spacing | Fixed. |
| N2 | §6 lacks rows for C1, R6's non-root `PROFILE_IN_USE`, R25's other node, R30's move, R12's expired ticket, R18's ID token, C15 | Fixed: each has a test in §6; R30's move is a kn-core DB test. |
| N3 | §7 misplaces the principals parameter and misses the logins and delegation contracts | Fixed. The login record is unchanged (R16); the use is recorded by a new route listed in §7. |
| N4 | The README's R1–R7 cites R4 | Fixed (R1–R3, R5–R7). |
| N5 | `UNIQUE_VIOLATION`'s pointer for relationships | Fixed: `/data/relationships/user`, checked by the case (R1). |
| N6 | The delegation-profile check skips silently | Fixed: removed from the case; it is a kn-core DB test with its own fixture (§6 R2). |
| N7 | `NOT NULL` for new grants needs a constraint trick | Fixed as suggested: identity's migration revokes unbound grants (C4); R23's upgrade path is gone. |
| N8 | Where the pick is recorded | Fixed: at every binding, through a new internal route (R16). |
| N9 | The realtime hub needs the node event | Fixed (R32). |
| N10 | One node event does not keep the transaction small if it revokes every PAT | Fixed: subtree PATs in a batched job; the cutoff refuses them meanwhile (C7). |
| N11 | Q1's shell message has no change | Fixed (C16). |
| N12 | `me.rs` and `core-realtime/` are not security paths | Fixed: both listed (§8). |
| N13 | `pg_trigger_depth() = 1` passes other triggers | Fixed: a transaction-local flag set by the projection function, with a test (C2, §6). |
