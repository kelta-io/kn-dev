# P9.07 — Delegated node administration

> **Status:** 🟢 Built (2026-12-13), R28–R30, R22's branding at the invited node and R22's
> invitee activation included (the follow-up PR, Craig's decisions of 2026-12-13 in R22 and §5
> Q7–Q8). Craig decided §5 Q1–Q6 as
> recommended ("accept all eight", 2026-12-13, with p9/05's Q1–Q2). The reviewer bot reviewed it at
> `f51f0d271`; every finding is answered (§9).
> **Security slice:** it lets a caller bound below the root create nodes, people and assignments,
> reset accounts and revoke tokens. It changes core's authorization of `users`, `org-nodes` and
> `org-assignments`, kn-identity's admission of its admin and per-user routes, the tree tags and
> the shell's setup area. All are security paths (CLAUDE.md rule 10; §8 lists them and the new ones).
> **Found while extracting (needs a fix before this slice):** 02 R28 admits a non-root binding on
> kn-identity's per-user routes, and their other-user branches decide on two different profiles.
> The MFA factor list (`mfa/api.rs:152`) and the federated-identity list and unlink
> (`federation/api.rs`) check `MANAGE_USERS` on the *bound* profile, so an admin profile assigned
> at a customer node lists any tenant user's factors and links and unlinks them. The MFA reset,
> `I/device-sessions` and `I/user-sign-outs` ask core, whose `admit_once` judges the *root
> projection* (`platform_user.profile_id`): a person whose root profile holds `MANAGE_USERS` is
> admitted there while bound at any node, even with a member profile (a node-only admin gets `503`).
> C9 asked for a small fix now, independent of this slice, closing both: it is built
> ([#1044](https://github.com/kelta-io/kn-dev/pull/1044), `authority::other_user_at_root`).
> **Repos:** kn-core, kn-identity, kn-shell, kn-protocol; tests in kn-dev `acceptance/org-tree/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session (CLAUDE.md → Spec workflow). It needs slices 03 and 04 built (A1, A2).
> **Reference:** `kelta-io/kelta` at `00540fe92cdcefaa7fc14b8271222197dbc1e1c8`, read only for the
> jobs its delegated administration does: `DelegatedAdminService.java` (the scopes, the effective
> scope as a union, the per-request re-filter of profiles that grant `PrivilegedPermissions`),
> `PrivilegedPermissions.java`, `DelegatedUserAdminController.java` (`/api/admin/delegated/**`:
> list, create, update, re-invite, reset password; self-edit refused; an out-of-scope target is
> `404`; `SERVICE` users never managed; email, manager and MFA never changed by a delegate),
> `DelegatedAdminScopeValidationHook.java` and `V157__add_delegated_admin_scope.sql`. Kelta Next
> does that job through the tree (README design call 9), with no scope rows.

Terms are the README's (→ Terms): provider, org tree, node, assignment, active node, reach.
"Slice 0N" is `0N-*.md` in this folder, and "0N R<n>" its rule. In this spec:

- **binding node**: the node of the caller's bound assignment (02 R26's `nid`);
- **node admin**: a caller whose binding node is not the root;
- **below**: strictly inside the binding node's subtree, the binding node itself left out (01's
  closure, `depth ≥ 1`). **In reach** keeps 03's meaning: the binding node and everything below;
- **directory**: the users a node admin may see (R16);
- **owned user**: a user every one of whose assignments is below the binding node (R18);
- **ceiling**: the profiles a binding may grant (R5).

## 1. Scope

Inventory row: `core.authz.delegated-node-admin` (turns green when this slice is built). It does
the job of `core.authz.delegated-admin`, which stays `later` (README design call 9).

A provider's customer runs its own part of the tree. This slice builds, for a caller bound below
the root:

- **child nodes**: create, rename, move, suspend and delete nodes below its binding node;
- **people**: a directory of the users who hold an assignment in its reach; invitations by
  email to a node below it; names and status of the users it owns;
- **assignments**: create, change and remove assignments below its binding node, granting only
  profiles inside its ceiling, the new profile attribute `assignableProfiles`;
- **account actions** in kn-identity (first-password invitation again, password reset, unlock,
  email verification, MFA reset, sessions, sign-out, federated links) for the users it owns;
- **tokens**: list and revoke the personal access tokens bound below it;
- **branding**: the node settings marked `nodeAdminEditable`, at its own node and below
  (08 R6, 08 Q2);
- **the shell's node-admin area**, as seeded routes and views;
- the tags that open these operations (04), with kn-identity joining `enforcingOwners`.

A root binding keeps today's behavior everywhere (03 R37, 04 R19): no ceiling, the whole tenant.

### What this slice assumes

| # | Assumption | From |
|---|---|---|
| A1 | Slice 03 is built: `TenantTx` carries the binding, `treeScope`/`treeReads`, the `org_node_reach` policy set and kn-db's `policy::tree_policies` that renders it, `orgNodeNotInReach`, 03 R20's closure condition. This slice adds no labelled root binding. | 03 |
| A2 | Slice 04 is built: `x-kn-tree`, `subtree-admin`, `tree-state.json`'s three lists, `generated/tree-operations.json`, the edge's and core's tree gate, and 04 C2's rule that a literal contract operation wins over `/api/{collection}`. This slice changes tag values and adds operations; it adds no scope. | 04 |
| A3 | Slice 05 decides which `app` routes and record pages a non-root binding sees, and opens collection metadata (`GET /api/collections…`) to it. This slice decides only `setup` routes (R35). | 05 |
| A4 | Slice 06 gives the audit log its node and handles delegated (kn-mcp) callers. `MANAGE_USERS` and `MANAGE_ORG_TREE` are not `delegationGrantable` (p5/01 C2), so no delegated token administers nodes in this slice. | 06, p5/01 |
| A5 | Slice 08 is built: the `org-node` settings scope, the four keys of R28 with that scope, and node values at `/api/admin/setting-values`. | 08 |

## 2. Behavior

### Who administers

| # | Rule | Reference |
|---|---|---|
| R1 | **A node admin administers through the permissions it already has.** At a non-root binding: `MANAGE_USERS` on the bound profile lets it manage users, assignments and account actions (R14–R26); `MANAGE_ORG_TREE` lets it manage nodes (R10–R13). Reads use the permissions they use today (01 R20, 02 R7, `users`' read permission), limited to reach. `MODIFY_ALL_DATA` does **not** administer people or assignments below the root: at a non-root binding it is a records permission only. No permission is new. | DC 9; 01 R20; 02 R7 |
| R2 | **The bound profile decides, never the root projection.** Every check of this slice reads the profile of the bound assignment (02 C1), in core and through core's admission for kn-identity (R24). `users.profileId` (the root assignment's projection, 02 C2) is never read to authorize a node admin. | 02 C1 |
| R3 | **Never at or above the binding node.** A node admin's writes reach only targets below its binding node: an assignment whose node is below, a node that is below, a user it owns. A target in reach but at the binding node itself is refused `403 ORG_NODE_NOT_BELOW` at the pointer of the field that names it. A target out of reach is not found (`404` by id) or not a reference (`400 orgNodeNotInReach`, or `400 reference` for a user), exactly as an id of another tenant. The one exception is branding (R29). | DC 9; 03 R24 |
| R4 | **Never its own user.** A node admin never writes its own user's row, or any assignment of its own user, and never invites its own email (R20): `403 NODE_ADMIN_SELF`. Its own assignments are visible to it at every node (R14's self branch), so this answer leaks nothing; it is checked before R3, so the answer for one's own assignment is always `NODE_ADMIN_SELF`. Its own assignment is changed by an admin above it, or by a root binding. | reference `DelegatedUserAdminController` (self-edit refused) |

### The ceiling

| # | Rule | Reference |
|---|---|---|
| R5 | **`profiles.assignableProfiles`** is a new config attribute of `profiles`: an array of 0–100 distinct profile names, sorted on write, default empty. Each name is a `by: key` reference to a profile of the tenant (`x-kn-ref`, `onDelete: restrict`), so a listed profile cannot be deleted (`409 IN_USE`, spec p2/08 G2) unless the same write or plan drops the name. A name that is a service profile or a delegation profile (02 R2) is `400 profileNotAssignable` at `/data/attributes/assignableProfiles/<i>`. It is written as any `profiles` attribute (today's `profiles` write permission, a root binding: profiles are `root` config). It travels in the config tree with its profile. | DC 9; rule 1 |
| R6 | **The ceiling is computed at each grant.** A node admin bound with profile P may grant profile Q (on an assignment create, an assignment profile change, or an invitation) only when all hold, read in the write's transaction: (a) Q's name is in P's `assignableProfiles`; (b) every system permission Q holds, P holds; (c) every name in Q's `assignableProfiles` is in P's. Otherwise `403 PROFILE_NOT_ASSIGNABLE` at `/data/relationships/profile`, with `meta.reason` `not-listed`, `exceeds-permissions` (and `meta.permissions`, the names P lacks) or `exceeds-ceiling`. Object and field grants are not compared (§5 Q1). A root binding has no ceiling. | DC 9; reference's per-request re-filter |
| R7 | **A profile change never revokes.** When P or Q changes later, existing assignments stay; the next grant is judged by R6 again (02 R31: a profile change ends no credential). | 02 R31 |
| R8 | **`GET /api/assignable-profiles`** lists the caller's ceiling now: for a node admin the profiles that pass R6 for its bound profile; for a root binding every profile but service and delegation profiles. Each resource carries `name` and `description` only, never a grant. It needs `MANAGE_USERS`. Tag `self` (it reads what the caller's own profile gives it). | rule 9 |
| R9 | **`PrivilegedPermissions` is not a list in code.** The reference refused privileged profiles from a list. Here R6 (b) is the bound: no one grants a permission they do not hold, whatever it is. | rule 1 |

### Nodes

| # | Rule | Reference |
|---|---|---|
| R10 | **Reads.** A node admin with `MANAGE_ORG_TREE` or `VIEW_SETUP` lists and reads the nodes in its reach: its binding node and every node below. Every other node, the root and the binding node's ancestors and siblings included, is `404` by id and absent from lists, `include` and `meta.page.total`. The binding node's `parent` relationship is served with its id (an id is not a secret, 03 R28); `include=parent` leaves it out. Found while building: a write is held to the same reach. An update or delete of a node, an assignment or a user outside the subtree or the directory is `404`, before any other refusal (`USER_NOT_OWNED`, `ORG_NODE_NOT_BELOW`): the write's locked read carries no subtree or directory condition, so `node_admin`'s validator and delete guard check the stored row in SQL (`node_admin::target_in_reach`, `in_directory`). | 01 R20; DC 9 |
| R11 | **Writes.** With `MANAGE_ORG_TREE`, a node admin creates a node whose `parent` is in reach (so the new node is below), and updates, moves, suspends, resumes and deletes a node that is below. A move's new `parent` must be in reach. A `parent` out of reach (the root and every ancestor included) is `400 orgNodeNotInReach` at `/data/relationships/parent`; the binding node as the target of a `PATCH` or `DELETE` is `403 ORG_NODE_NOT_BELOW`. **A suspension is undone only from where it was made, or above:** a suspend stamps `org_node.suspended_by_node` with the suspender's binding node; a node admin resumes only a node whose stamp is at or below its binding node (a stamp outside its reach, or none, which means the root, is `403 SUSPENDED_ABOVE` at `/data/attributes/status`), and never moves a node out from under an effectively suspended node (`409 ORG_NODE_SUSPENDED`, 01's `effectively_suspended`). 01's rules (the tree lock, types' allowed parents, cycles, `quota.max-org-nodes`, `quota.max-tree-depth`, 01 R9's and 02 R6's delete guards, 03 R30) apply unchanged. | 01 R5–R14 |
| R12 | **`externalKey` is the provider's.** A node admin's create or update that sets or changes `externalKey` is `403 FORBIDDEN` at `/data/attributes/externalKey`. It reads it. | 01 R10 (unique per tenant) |
| R13 | **Node types are readable.** `GET /api/org-node-types` and `/{id}` admit a node admin with `MANAGE_ORG_TREE`, read-only: it needs each type's `allowedParents` to create a child. Types stay `root` config; every write stays `root-only`. | 01 C4 |

### Assignments

| # | Rule | Reference |
|---|---|---|
| R14 | **`org-assignments` becomes tree-scoped.** Its package sets `treeScope: node`, `treeReads: down`. `org_assignment` is one `public` table, so its policies are not `ReplaceTreePolicies`' (a tenant data-schema op): a kn-core migration renders 03's `org_node_reach` policy set for it with kn-db's `policy::tree_policies(node, down)`, 03 R8's root insert and update policies, and the index `no_org_assignment` on `(tenant_id, org_node_id, created_at, id)` (03 R12), placed by its existing `org_node_id`. Its read policy has one more branch, **the bound user's own rows** (`user_id` = the binding's user, which 03's `SET LOCAL` gains for this table): `GET /api/me/org-assignments` and R4's self check see every assignment of the caller with no root binding. A second read branch takes **a service principal's root assignment** (`org_assignment.service_principal`, kept from the profile by a trigger; never a write): a module's or connected app's principal runs in the write's own transaction at the caller's binding (03 R33), so its one assignment must be readable at every node (found while building: without it a capability's principal had no profile below the root). No labelled root binding is added; core's internal routes keep their own platform reads. `core_authz::node_admin` refuses `org-assignments` on every surface but R31's literal operations (`403 ORG_NODE_NOT_ENFORCED`): record routes, realtime, search, exports, bulk jobs and the flow record tools, which slices 05 and 06 must keep refusing (their work lists gain the line). | 03 §4 ("`org-assignments` with a reach policy: slice 07"); rule 4 |
| R15 | **Node admin writes.** With `MANAGE_USERS`, a node admin creates an assignment whose `orgNode` is below and whose `user` is in its directory (R16), and changes the `profile` and `status` of, or deletes, an assignment that is below. A `user` outside the directory is `400 reference` at `/data/relationships/user`, as an unknown id. The `profile` passes R6. An `orgNode` at the binding node is `403 ORG_NODE_NOT_BELOW`; out of reach, `400 orgNodeNotInReach`. A suspension of an assignment stamps `org_assignment.suspended_by_node` and is undone only as R11's (`403 SUSPENDED_ABOVE`). 02's rules (R1 unique, R2 references, R9 audit, R29 revocation) apply unchanged, but one: `org_assignment` is now tree-scoped, so its `orgNode` is placed by 03 R24–R25 for every writer, the root included, and an `orgNode` that names no node of the reach (an unknown or deleted id) is `400 orgNodeNotInReach`, as for any record, not 02 R2's `reference` (found while building: `assignments.spec.ts › references are checked` expects it). A node admin never writes a root assignment (it is above), so 02 R8's guards never run for it. | DC 9; 02 R1–R10 |

### Users and the directory

| # | Rule | Reference |
|---|---|---|
| R16 | **The directory.** For a node admin, `users` lists and reads only the users who hold at least one assignment (live or suspended) in its reach. `read_scope` (the only maker of a `ReadScope`) adds one `EXISTS` on `org_assignment` that carries the reach condition itself (03 R20's closure condition on `org_node_id`), so the predicate isolates without RLS (design call 3, 03 R21); RLS repeats it. Every other user is `404` by id, absent from lists, counts and `include`, and is not a reference in its writes. `SERVICE` users are never in a node admin's directory. | DC 9; 03 R20, R21; reference (`SERVICE` never manageable) |
| R17 | **What the directory shows: an allow-list.** A node admin reads exactly these `users` members: `id`, `email`, `firstName`, `lastName`, `username`, `userType`, `status`, `locale`, `timezone`, `emailVerifiedAt`, `mfaEnabled`, `createdAt`. Every other member, `profileId` (the root assignment), `managerId`, `lastLoginAt`, `loginCount`, `retiredAt`, `signupPendingUntil`, `createdBy`, `updatedBy`, `updatedAt` and any member added later included, is hidden: absent from the document, and a filter, sort or sparse field on it is refused as on a hidden field (spec p2/24). The user's assignments it lists are only those in reach (R14). | README Q3 |
| R18 | **Owned users.** A user is owned by a binding when the user has at least one assignment, every assignment of the user is below the binding node, the user is not the caller, not `SERVICE`, and holds no platform-admin grant. No out-of-reach row is read: `platform_user.assignment_count` (new, kept by a trigger on `org_assignment` insert and delete, so every writer, `write_root` included, keeps it) must equal the number of the user's assignments below the binding node, counted under the reach policy. The check takes `FOR UPDATE` on the user's `platform_user` row first; the trigger updates that row, so an assignment created anywhere at the same time waits for it, and the count is read after the lock. kn-identity acts on an admission up to its `expiresAt` (30 s): an assignment granted above in that window does not stop an action already admitted. That window is accepted: it needs a concurrent write by an admin above, and the same window holds today for a profile change. | reference (account actions only on managed users); rule 4 |
| R19 | **User writes.** A node admin `PATCH`es only an owned user, and only `firstName`, `lastName`, `locale`, `timezone`, and `status` from `ACTIVE` to `INACTIVE` or back. Any other attribute or relationship, `email`, `username`, `profileId` and `managerId` included, is `403 FORBIDDEN` at its pointer, `meta.reason: "nodeAdmin"`. A user in the directory that it does not own is `403 USER_NOT_OWNED` (§5 Q6); its own user, `403 NODE_ADMIN_SELF` (R4). A deactivation stamps `platform_user.deactivated_by_node` (the deactivator's binding node; a root binding or any other writer stamps none). A node admin reactivates only a user whose stamp is at or below its binding node; otherwise `403 SUSPENDED_ABOVE` at `/data/attributes/status`. So an account the provider deactivated, and one an invitation matched (R21), stays as the provider left it. `POST /api/users` stays `root-only`: a node admin adds people only by invitation (R20). Users are never deleted (today). | reference (email, manager immutable: email plus a reset is a takeover) |

### Invitations to a node

| # | Rule | Reference |
|---|---|---|
| R20 | **`POST /api/org-node-invitations`** (a command, `x-kn-no-location`) takes `email`, optional `firstName`, `lastName`, `locale`, `timezone`, `userType` (`INTERNAL` default, or `PORTAL`), and the relationships `orgNode` and `profile`. It needs `MANAGE_USERS`. In one `TenantTx`: (1) a node admin's `orgNode` must be below (R3) and its `profile` pass R6; a root binding may name any node; (2) the user with that email (case-insensitive, tenant-unique) is found, or created with the given attributes, no `profileId` and status `PENDING_ACTIVATION`; a found user that is the caller is `403 NODE_ADMIN_SELF` (R4); (3) the assignment `(user, orgNode, profile)` is created (02 R1: an existing one is `409 UNIQUE_VIOLATION`, which a node admin could already see in its directory); (4) a row of the new table `org_node_invitation` is written (id, inviter, binding, node, profile, assignment, user, `existingUser`, time): it is the invitation's id, R22's delivery receipt and R23's count, and has no read route; (5) the invitation is queued for delivery (R22) through the outbox; (6) `org-node-invitation.sent` is audited (R36). It answers `202` with `{type: "org-node-invitations", id, relationships: {user, orgAssignment}}`. | DC 9; README Q3; spec p2/17, p5/10 |
| R21 | **The answer is the same whether the email had a user.** The `202` and its shape do not differ. For an existing user the given names, locale, timezone and `userType` are not written, and its status is not changed: the person's own account is not the inviter's to change. The inviter then sees the user in its directory with the user's own members (R17): its names, `createdAt`, `status`, `emailVerifiedAt` and `mfaEnabled` can tell it the account existed before, which README Q3 accepts (it sees the person, never their other assignments). A full `quota.max-users` answers `409` for a new email and `202` for an existing one: the quota tells the same bit, and is the tenant's own limit. An email whose user is `ANONYMIZED` or `SERVICE` does not match (neither has an email): a new user is created. | README Q3 |
| R22 | **The mail.** kn-identity receives the invitation through its automatic-delivery path (spec p2/17's trigger) with the new origin `NODE_INVITATION`. Core's creation receipt holds one immutable row per user and cannot carry it (`identity_creation_receipt`: `UNIQUE(tenant_id, user_id)`, origin `RUNTIME_USER` or `RUNTIME_FIRST_ADMIN`), so the trigger names the `org_node_invitation` row and kn-identity verifies it with a new internal read, `GET /internal/tenants/{tenantId}/org-node-invitations/{id}` (`KN_INTERNAL_TOKEN`, kn-protocol `openapi/internal/org-node-invitations.yaml`), one invitation per delivery. It sends, branded at the invited node (08 R18): the first-password invitation to an `INTERNAL` user with no password credential and no federated identity; spec p5/10's portal invitation to a `PORTAL` user; otherwise the new linkless notice `access-granted` ("You now have access to {node}") with the tenant's sign-in link. A user whose status admits no sign-in (`INACTIVE`, `LOCKED`) gets no mail. `identity.auto-invite-on-create` does not apply: the invitation is the request to send. Found while building: the `org_node_invitation` row also stores the user's subject generation and the inviter's credential (`OIDC` for a session, `PAT` for any other, which never issues a link, as p2/17); the read answers the node's current name and a 30-second lease; a second invitation of one user at one generation is work of its own (kn-identity's one-work-per-generation key holds only for the creation origins, kn-identity migration `0021`; core's columns are migration `0136`); a protected target or one with an open link gets the notice. **Decided (Craig, 2026-12-13): redeeming the invitation's link activates the invitee** (§5 Q7). The internal read answers `existingUser`; only an invitation that created its user (`existingUser: false`) mints a link that activates, and only while that user is `PENDING_ACTIVATION`, `INTERNAL` or `PORTAL` and not a self-signup user. Its link is the first-password link (`INTERNAL`) or the portal invite (an offered `PORTAL` user: the offer reads the pending user's assignments under its lock, since core's lookup answers only an `ACTIVE` user's); the link row carries `activates_user` (kn-identity migration `0050`, written with the link, never changed), and the dispatcher mails a pending user only such a link. Redeeming it moves the user to `ACTIVE` in the transaction that sets the password or starts the session, under the user lock (`core_identity_data::signin::activate_invitee`: a narrow write, as 09a's login record, with no record history or record event, `updated_at` moved; audited by kn-identity as `user.status-changed`, `PENDING_ACTIVATION` to `ACTIVE`, actor the user); no password-changed notice follows a first password. An expired, revoked or spent link, a user someone made `INACTIVE`, `LOCKED` or `ANONYMIZED`, and another user than the link's activate nothing; a pending invitee gets no linkless notice, a PAT inviter no link, and the claim-link sweep keeps an activating link while the user is pending with the link's email. A pending invitee whose link expired is activated by a root admin (`users` `status`), then invited again. **Decided (Craig, 2026-12-13): the mail is branded at the invited node** (§5 Q8), not the recipient's default node (08 R17 names this exception): the intent's node and `orgNode` are the invitation's `orgNodeId`, frozen with the intent, and a link carries it as `kn_org_node`; an invitation to the root brands nothing. | spec p2/17, p5/10, 08 R18 |
| R23 | **Invitations are rate limited per inviter.** At most `org-tree.invitations.max-per-hour` (new setting, platform/tier/tenant, default 100, 1–10000) per user per tenant: the count of the inviter's `org_node_invitation` rows of the last hour, read under an advisory lock on (tenant, inviter); past it `429 RATE_LIMITED` with `Retry-After`. Mail to arbitrary addresses is the abuse a node admin could commit that no one above it sees at once. The rows are kept 30 days (core's retention job `core.org-node-invitations.retention`, scheduled `49 3 * * *`; settings `org-tree.invitations.retention.max-age-days`, default 30, and `…retention.dry-run`). | rule 1 |

### Account actions in kn-identity

| # | Rule | Reference |
|---|---|---|
| R24 | **Core's admission judges the binding.** `identity-security.v1`'s request gains `actor.orgAssignmentId` (required for a user actor), the action `FEDERATED_IDENTITY` (list and unlink another user's links) and `credentialKind` `PAT` beside `OIDC` (a PAT is bound to an assignment, 02 R24). `I/user-sign-outs` keeps `DEVICE_SESSIONS`, and the other-user factor list uses `MFA_RESET`. `identity_security::admit` reads that assignment (live, of the actor) and judges its profile, never `platform_user.profile_id` (R2). In order: (1) the `own` branch (the actor is the target: `EMAIL_VERIFICATION` and the caller's own sessions) is admitted for every binding, as today; (2) a root binding is admitted as today (`MANAGE_USERS` in the tenant, a platform admin across tenants); (3) a non-root binding whose profile lacks `MANAGE_USERS` is `403`; (4) a non-root binding is admitted only when the target is a user it owns (R18) and the action is not `CLAIM_FIRST_PASSWORD`; any other target answers as a missing target (`404`), so existence does not leak. A non-root binding's answer always carries `platformAdmin: false`. `VIEW_DELIVERY_WORK` names a work id, not a user: kn-identity sends the work's `userId` with it, and core judges that user. | 02 C1; reference (`404` outside the scope) |
| R25 | **Every other-user branch asks core.** kn-identity's admin routes (`I/user-invitations`, `I/admin-password-resets`, `I/account-unlocks`, `I/email-verifications`, `I/user-delivery-work/{id}`) and the other-user branch of its per-user routes (`I/mfa-factors` with another `filter[user]` and its reset, `I/device-sessions` with another `filter[user]`, get and end, `I/user-sign-outs` for another user, `I/federated-identities` with another `filter[user]` and its delete) call R24's admission with the caller's binding, for root and non-root bindings and for OIDC and PAT credentials alike. The local `MANAGE_USERS` checks of `mfa/api.rs` (the factor list) and `federation/api.rs` (list and unlink) are removed: one decision, in core. A target the admission answers `404` gets the route's answer for an unknown user: `404` for the commands, `I/device-sessions` and the deletes, and `200` with an empty list for the `I/mfa-factors` and `I/federated-identities` lists (what each answers for an id that is no user's today). The caller's own branch is unchanged. | rule 9; 04 R2 (`self` never reads another user's rows) |
| R26 | **Claim links stay `root-only`.** `I/claim-links` hands the caller a link that sets a user's password: for a node admin it would be a takeover tool. A node admin re-sends the invitation (`I/user-invitations`) instead. | spec p1/09a |

### Tokens

| # | Rule | Reference |
|---|---|---|
| R27 | **A node admin lists and revokes, never mints, another user's tokens.** On `/api/admin/users/{userId}/tokens` (spec p2/01) a node admin with `MANAGE_USERS` lists, reads and revokes the PATs of a user in its directory that are bound to an assignment below its binding node; every other PAT of that user is absent. `POST` (mint for another user) stays `root-only`, with no `until`. Its own PATs are `/api/me/tokens` (`self`, 04 Q2). | 02 R24; §5 Q3 |

### Branding

| # | Rule | Reference |
|---|---|---|
| R28 | **`nodeAdminEditable` on setting definitions.** A new boolean of the setting definition (kn-protocol `setting-definition` schema; default `false`). A definition may set it only when its `allowedScopes` include `org-node`, it is not `protected`, and its category is not `quota`; otherwise the definition check refuses it (`400 notApplicable` at `/nodeAdminEditable`). Core's packaged definitions set it on `ui.theme.active`, `ui.messages.set`, `ui.home.route` and `ui.brand.name` (08 Q2). `notify.from.name` and `notify.relay.from-address` stay unmarked (§5 Q5; 10 R34). A marked key whose value names a config row also names, in the new member `nodeAdminChoices`, the setting that lists the rows a node admin may pick (R30). | 08 R6, Q2 |
| R29 | **A node admin writes node values of marked keys, at its own node and below.** On `/api/admin/setting-values` a node admin creates, updates and deletes a value of scope `org-node` when: the key's definition is `nodeAdminEditable`; its bound profile holds the definition's write permission; `orgNodeId` is in reach, **the binding node included** (the one exception to R3: a brand grants no access, 08 Q2); and, for a key with `nodeAdminChoices`, the value is one of R30's choices at that node (else `400 notAChoice` at `/data/attributes/value`). Any other scope or key is `403 FORBIDDEN` (`meta.reason: "nodeAdmin"`); a node out of reach, the root and the binding node's ancestors included, `400 orgNodeNotInReach` at `/data/relationships/orgNodeId`. It lists and reads the values of marked keys at nodes in reach, and nothing else. | 08 R6 |
| R30 | **Choices are placed by the provider, per node.** The themes, message sets and routes a node admin may pick are not every row of the tenant: one customer must not read, or wear, a sibling customer's theme. Core seeds three unmarked list settings, scope `org-node` (also tenant), default empty: `ui.theme.choices`, `ui.messages.choices`, `ui.home.choices`, each an array of names of the referenced type (`x-kn-ref`, `restrict`); `ui.theme.active` names `ui.theme.choices` in `nodeAdminChoices`, and so on. The provider (a root binding) sets them at a customer's node; the effective value at a node (08's inheritance) is what a node admin may pick there. `GET /api/setting-choices?filter[key]=<key>&filter[orgNode]=<id>` answers each choice at that node as `{name, displayName}`, for a `nodeAdminEditable` key and a caller who may write it there; a node out of reach is `400 orgNodeNotInReach`. Themes, message rows and routes themselves stay `root-only` (§5 Q4). | rule 1; README (a sibling sees nothing) |

### Tags and enforcement

| # | Rule | Reference |
|---|---|---|
| R31 | **Literal contract operations.** kn-protocol gains `openapi/core/org-admin.yaml` with the literal operations core already serves through `/api/{collection}`: `GET`, `POST /api/org-nodes`, `GET`, `PATCH`, `DELETE /api/org-nodes/{id}`; the same five for `/api/org-assignments`; `GET /api/users`, `GET`, `PATCH /api/users/{id}`; `GET /api/org-node-types` and `/{id}`. Each is tagged `subtree-admin`; 04 C2's concrete match prefers it to the generic route. `POST /api/users` and every `org-node-types` write get literal operations tagged `root-only` (no `until`), so the generic `reach` tag never admits them. It also holds the new `POST /api/org-node-invitations` (`subtree-admin`), `GET /api/assignable-profiles` (`self`) and `GET /api/setting-choices` (`subtree-admin`). A delegated (kn-mcp) request bound below the root is refused on every one of them (`403 FORBIDDEN`, `meta.reason: "delegated"`), reads included, until slice 06 decides delegated administration (A4): `MANAGE_USERS` is `delegationReadable`, so without this a delegated token would read the directory. | 04 C2, R14, R16; rule 9 |
| R32 | **Tag changes.** `core/tokens.yaml` `/api/admin/users/{userId}/tokens…`: `GET` and `DELETE` `subtree-admin`, `POST` `root-only` without `until`. `core/settings.yaml`: `/api/admin/setting-values` and `/{id}`, every method, `subtree-admin`; every other `admin/*` stays `root-only`. `identity/admin.yaml`: `mintClaimLink` `root-only` without `until`, every other operation `subtree-admin`. `identity/mfa-factors.yaml`, `federated-identities.yaml`, and in `device-sessions.yaml` every operation but `approveDevice`: `self` becomes `subtree-admin` (the caller's own branch is unchanged, R25). `tree-state.json`: `kn-identity` joins `enforcingOwners` (it enforces by asking core, R24), and `p9/07` leaves `pendingSlices`, so the lint fails any `until: p9/07` left behind. | 04 R3 (e), R5 |
| R33 | **Core admits a node admin only through these operations.** `users`, `org-nodes` and `org-node-types` keep `treeScope: root`: 03 R36's refusal stands on the generic record routes, sub-resources included (`_history`, `_aggregate`, …). The record gate admits a non-root binding on these collections and on `org-assignments` only when the tree gate matched a `subtree-admin` (or, for `org-node-types`, read-only) literal operation, and then runs this slice's checks in one module, `core_authz::node_admin`, before the pipeline: R3, R4, R6, R10–R19. Elsewhere it answers `403 ORG_NODE_NOT_ENFORCED` (R14). **Includes** on these operations: `org-assignments` admits `include=orgNode` (R10's nodes only), `include=user` (R16's directory, R17's members); `include=profile` is refused (`400`, as 03's root-collection include), and every assignment's `profile` relationship carries `meta.label`, the profile's `name`, so a page names a profile outside the ceiling. `users` admits no include. `org-nodes` admits `include=parent` and `include=nodeType` within reach (R10, R13). | 03 R13, R36; 04 R14, R15 |

### The shell

| # | Rule | Reference |
|---|---|---|
| R34 | **A node-admin area, as data.** core's package seeds a setup category `core.org` ("Your organization") and `setup` routes with catalog views over R31's operations: `core.org.people` (the directory; invite), `core.org.people.detail` (a person: their attributes, their assignments in reach, account actions on an owned user), `core.org.nodes` (the subtree as a tree, `ui-hierarchies` on `parent`), `core.org.nodes.detail`, and `core.org.branding` (R29's values at a node). Their `permissions` are `MANAGE_USERS`, `MANAGE_ORG_TREE` and the branding keys' write permission. Views are built from the catalog's existing blocks; a block they need that does not exist is added to kn-shell's catalog in this PR and named in it. *Extended by p9/13 R2–R4:* the console's views render at the node, its tree definitions are `root-write`, and its collection definitions are served there. *The People pages (fix/p9-org-people-pages):* the directory's view puts a `kn.action-button` "Invite someone" over its list, to the route `core.org.people.invite` (`/org/people/invite`, `MANAGE_USERS`, `nodeAdmin`, view of the same name). That view places the one block this PR adds to kn-shell's catalog, **`core.org-node-invite`** (setup bundle, `authorPermission` `MANAGE_USERS`, prop `personRoute`): email, given names and `userType` (used only for a new account, R21), the node searched by name among the nodes the caller lists (R10) and a profile of `GET /api/assignable-profiles` (R6); one `POST /api/org-node-invitations` (R20); a `202` opens `personRoute` with the answer's `user`; each refusal shows at its pointer; a lost answer is never sent again; without `MANAGE_USERS` it reads nothing. The person's page (`kn.record-detail` 1.5.0, its account actions kept) adds a tab "Assignments": a `kn.record-list` of `org-assignments` with `fixedFilters` `user eq $route.id` through R31's literal `GET /api/org-assignments`, so it lists only the assignments in reach (R14, R17's last sentence); columns `orgNode`, `profile`, `status`, `lastUsedAt` with no include (R33: the profile's name is its `meta.label`); row edit and delete through `core.org.assignments.edit`; New through the route `core.org.people.assignments.new` (`/org/people/:user/assignments/new`, `MANAGE_USERS`, `nodeAdmin`), whose target is p9/13 R15's form `core.org.assignments.new`, now with `fieldControls.user.value` `$route.user` beside `orgNode`'s (each binds only when its route has the parameter). Design calls: the invite's node chooser offers every node in reach, the binding node included, and the server judges it (`ORG_NODE_NOT_BELOW` at `/data/relationships/orgNode`) rather than the block guessing the binding, as p9/13 R16's block does; the directory's columns are unchanged, since no rule names what it shows. | DC 9; spec p2/41, p2/42 |
| R35 | **`ui-routes.nodeAdmin`.** A new boolean of `ui-routes` (default `false`). For a non-root binding, the manifest lists a `setup` route only when `nodeAdmin` is `true` (and its permissions are held). The `core.org.*` rows set it. A root binding sees every setup route as today, `core.org.*` included (at the root they cover the whole tenant). A `setup` row's other checks (spec p2/41 R6) are unchanged. | rule 1; A3 |

### Audit

| # | Rule | Reference |
|---|---|---|
| R36 | **Every write is audited as today, and invitations are new.** Node, assignment and user writes keep their record events and audit events (01, 02 R9), with the actor's binding. `org-node-invitation.sent` (spec p2/11, kn-protocol's catalog first) records the inviter, the binding, the node, the profile, the assignment, the user and `existingUser` (a root admin reads it; the inviter does not, R21). kn-identity's account actions keep their own audits. | spec p2/11 |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **No scope rows, no new permission.** The reference's `delegated-admin-scopes` (scopes listing users and profiles, flags `canCreateUsers`, `canDeactivateUsers`, `canResetPasswords`) is replaced by the binding's subtree and `assignableProfiles`. | yes | The tree already says who is under whom; a second list would drift from it. The flags become permissions the provider puts, or not, on the node admin's profile (§5 Q2). |
| C2 | **The ceiling is a list plus a subset rule**, not the list alone (R6 (b), (c)). | yes (a listed profile can still be refused) | A list written once goes stale when a profile gains a permission; the subset rule re-checks at every grant, as the reference re-filtered at every request, without a list of "privileged" permissions in code. |
| C3 | **`org-assignments` gets the database's reach policy; `users` and `org-nodes` get the check in code** (R14, R16, R10). | no | The assignment is what grants access, so it gets 03's policy: a missed check fails closed. The directory's `EXISTS` carries the reach condition itself and RLS repeats it. `users` has no node, and `org_node` is what the policy reads, so both stay `root` tables with `core_authz::node_admin`'s check. Ownership is a count kept on the user row (R18), so no path needs a root read inside a node-bound transaction. |
| C4 | **Strictly below, with self refused first** (R3, R4). | yes | A node admin who could edit its own node, its own assignment or a peer at its node could lock itself or a peer out, or raise itself. The reference refused self-edit; DC 9 refuses the binding node. |
| C5 | **Account actions only on owned users** (R18, R24). | yes | A password reset, an MFA reset or a sign-out acts on the person, at every node they work at. Only an admin over all of them may do that; for anyone else a node admin manages only the assignments it can see. |
| C6 | **Users are added only by invitation**, which creates the user and the assignment together (R19, R20). | yes | A user created with no assignment would be invisible to the creator at once (R16), and could be created to probe emails. |
| C7 | **One mail, three forms** (R22). | yes (new notice) | The invitee needs a first password, a portal link, or nothing but the news; the inviter never sees which (R21). |
| C8 | **kn-identity enforces by asking core** (R24, R25). | no | Ownership needs the tree and every assignment; only core has both. kn-identity's local `MANAGE_USERS` checks were a second decision that disagreed with core's (C9). |
| C9 | **Fix now: refuse a non-root binding on kn-identity's other-user branches.** Until this slice is built, the other-user branch of `I/mfa-factors`, `I/device-sessions`, `I/user-sign-outs` and `I/federated-identities` answers `403 ORG_NODE_NOT_ENFORCED` for a credential whose `org_node` is not the root. This is a small security PR, separate from and before this slice; R25 then replaces it. **Built** in [#1044](https://github.com/kelta-io/kn-dev/pull/1044) (`authority::other_user_at_root`); an unknown id gets the same `403` as another user's, so the answer reveals no tenant id. | yes | Found while extracting (status line): 02 R28 admits a non-root binding on these routes. The factor list and the federated-identity routes check `MANAGE_USERS` on the bound profile, so a customer-node admin reaches every user of the tenant; the routes that ask core are judged on the root projection, so a root admin bound at a node as a member keeps its root powers there. 04's `self` tag would keep both. |
| C10 | **`identity_security::admit` reads the bound assignment** (R24). | no | Today it judges `platform_user.profile_id`, the root projection (`core-authz/src/identity_security.rs`, `admit_once`). It is a live gap on `I/device-sessions`, `I/user-sign-outs` and the MFA reset, which 02 R28 admits at a node (C9), and the admin routes the edge still refuses (04: `root-only until: p9/07`) must not open without it. |

### The shape

```
POST /api/org-node-invitations          (node admin at A, profile "Customer admin")
  orgNode = A1 (below A)  ──R3──▶ ok
  profile = "Customer user"  ──R6──▶ listed in "Customer admin".assignableProfiles,
                                      its permissions ⊆ "Customer admin"'s, its list ⊆ ✓
  email   = new@example.com ──R20──▶ user created, PENDING_ACTIVATION, no profileId
                            ──R20──▶ assignment (user, A1, "Customer user")
                            ──R22──▶ kn-identity: first-password mail, branded at A1
  202 {user, orgAssignment}  (same shape for an existing email, R21)

GET /api/users   (node admin at A)
  read_scope: EXISTS (SELECT 1 FROM org_assignment a WHERE a.user_id = u.id
                       AND <a.org_node_id in A's subtree>)    (R16; RLS repeats it, R14)
  fields: R17's list; never profileId, lastLoginAt, …

POST I/admin-password-resets {userId}   (node admin at A)
  kn-identity ──▶ core /internal/identity-security/admissions
                  {actor: {userId, orgAssignmentId}, action: ADMIN_RESET, target}
  core: own target? ──▶ admit. Bound profile holds MANAGE_USERS? else 403.
        target owned (assignment_count = assignments below A, under the user's row lock)? ──▶ admit | 404
```

## 4. Not in this slice

| Item | Where |
|---|---|
| A node admin managing its own custom domains | slice 10 §4: later, if a provider asks (a domain changes the tenant's redirect URIs) |
| Identity providers, email domains and password/MFA policy per node, JIT into a node | slice 09 (its JIT profile is ceiling-checked with R6's function) |
| Per-node quotas (users, nodes) and a node's share of the tenant's limits; today a node admin spends the tenant's `quota.max-users` and `quota.max-org-nodes` | slice 11 |
| Node templates, subtree offboarding | slice 12 |
| The provider console (tree browser, usage, assignment management across customers) | slice 13 |
| Themes, message sets and routes created by a node admin | §5 Q4 (decided: not in this slice; node-placed config rows are a later slice's vocabulary) |
| The inert permission `MANAGE_DELEGATED_ADMINS` (seeded, gating nothing since spec p2/04) | unchanged; retiring it is a catalog change for `core.authz.delegated-admin`'s row, which stays `later` |
| Delegated (kn-mcp) node administration | slice 06 (A4) |
| App routes and record pages at a node | slice 05 (A3) |

## 5. Open questions

- **Q1. How strict is the ceiling?** ✅ Decided as recommended (Craig, 2026-12-13). R6 lets P grant Q when Q is listed and Q's system
  permissions and list are within P's. Object and field grants (what Q may do to each
  collection) are not compared. *Recommendation:* this rule. System permissions are what let a
  holder raise others (`MANAGE_USERS`, setup) and are a small set to compare; object grants only
  act on records inside the new assignment's reach, which is inside P's, and the root admin who
  wrote P's list chose them. Comparing every object and field grant would refuse ordinary roles
  (a "Field engineer" who edits work orders the "Customer admin" never edits) and push providers
  to over-grant admin profiles.
- **Q2. May a node admin act on a person's account only when it owns them?** ✅ Decided as recommended (Craig, 2026-12-13). R18 and R24 allow
  password reset, unlock, MFA reset, sessions, sign-out, re-invitation and deactivation only for
  users whose every assignment is below the admin. For a person who also works elsewhere, the admin
  manages only the assignments it sees. *Recommendation:* yes. An account action reaches every node
  the person works at; only an admin over all of them should take it. Whether a given node admin
  may reset passwords at all is then the provider's choice of permissions on its profile
  (`MANAGE_USERS` or not), with no per-action flags (C1).
- **Q3. May a node admin mint a token for someone else?** ✅ Decided as recommended (Craig, 2026-12-13). R27 lets it list and revoke the PATs
  bound below it, never mint one for another user. *Recommendation:* no minting. Minting a
  credential for another person is acting as them; a root admin keeps that power, and a node admin
  who needs automation mints its own PAT, which is bound to its own node.
- **Q4. May a node admin create its own theme (logo, colours) or message set?** ✅ Decided as recommended (Craig, 2026-12-13). R29 lets it pick,
  for its nodes, among the themes, message sets and routes the provider created. *Recommendation:*
  not in this slice. Themes and message sets are tenant-wide config rows; one a node admin created
  would be visible to every node and count against the tenant. Node-owned config needs config rows
  placed at a node, which is new vocabulary for slice 13 (the provider console) or a later slice.
  08 Q2's "customers expect to upload their own logo" is met in this slice when the provider makes
  a theme per customer and places it at that customer's node (R30's `ui.theme.choices`).
- **Q5. May a node admin set its node's mail From name (`notify.from.name`)?** ✅ Decided as recommended (Craig, 2026-12-13). *Recommendation:*
  no. Unlike the shell's brand, the From name reaches inboxes outside the product, where a name
  such as "Security team" is a phishing tool; the provider sets it per node (08). The From address
  is already excluded (10 R34).
- **Q6. May a node admin learn that a person in its directory also works elsewhere?** ✅ Decided as recommended (Craig, 2026-12-13). README Q3
  says the inviter "learns nothing about the user's other assignments". But Q2's owned-user rule
  answers differently for a person it owns and one it does not (`USER_NOT_OWNED`, R24's `404`), so
  the node admin learns one bit: "this person has an assignment outside my subtree, or is a
  platform admin". It never learns where, or what. *Recommendation:* accept the bit and amend README
  Q3's wording (done in this PR) to "learns nothing about where or what the user's other assignments are". Hiding it
  would mean answering an owned person's account actions as refused too, which removes the
  feature, or answering a not-owned one as done without doing it, which lies to the admin.
- **Q7. Does a `PENDING_ACTIVATION` invitee get a mail?** ✅ Decided (Craig, 2026-12-13): redeeming
  the invitation link activates the user. The invitation delivery mails a `PENDING_ACTIVATION`
  invitee its link (first password for `INTERNAL`, the portal invite for an offered `PORTAL`
  user), and redeeming moves the user to `ACTIVE` in the transaction of the credential (or
  session) the link gives. R22 holds the rules.
- **Q8. Which node brands an invitation's mail?** ✅ Decided (Craig, 2026-12-13): the invited node,
  the invitation's `orgNodeId`, frozen with the intent and carried by its link as `kn_org_node`;
  08 R17's rule (the recipient's default node) names this exception.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/node-admin.spec.ts` and
`node-invitations.spec.ts`, on the fixture `support/node-admin.ts` (the tree of `support/reach.ts`:
root ─ A ─ {A1, A2}, root ─ B; a node admin bound at A). Every case is tagged `forSlice('p9/07')`.

| Rule | Test | Kind |
|---|---|---|
| R1 | `node-admin.spec.ts › a member at a node does not administer` (a member, and `MODIFY_ALL_DATA` at A); kn-core `core_authz::node_admin::tests::modify_all_data_does_not_administer_below_the_root` | black-box; unit |
| R2 | `node-invitations.spec.ts › a root admin bound at a node with a member profile is a member there`; kn-core `core_authz::identity_security::tests::judges_the_bound_assignment` | black-box; unit |
| R3 | `node-admin.spec.ts › never at or above its own node`, `… › child nodes are managed strictly below` | black-box |
| R4 | `node-admin.spec.ts › its own user and assignments are read-only to it`; `node-invitations.spec.ts › an invitation is held to the ceiling and below the node` (its own email) | black-box |
| R5 | `node-admin.spec.ts › assignableProfiles names profiles by key` (an unknown name; a listed profile no assignment holds is `IN_USE`); kn-core DB `authz_it::node_admin::assignable_profiles_refuses_service_and_delegation`, `…::a_listed_profile_is_in_use` | black-box; DB |
| R6 | `node-admin.spec.ts › assigns a listed profile below its node`, `… › refuses a profile outside the ceiling`; kn-core `core_authz::node_admin::tests::ceiling_table` (each of (a)–(c) and the three reasons) | black-box; unit |
| R7 | `node-admin.spec.ts › the ceiling is judged at each grant` (an existing assignment stays; the grant passes again once the tenant converges) | black-box |
| R8 | `node-admin.spec.ts › assignable profiles are the caller's ceiling` | black-box |
| R9 | as R6 | — |
| R10 | `node-admin.spec.ts › a sibling subtree and the ancestors are invisible`, `… › child nodes are managed strictly below` (a node out of reach is `404` to a write); kn-core DB `authz_it::node_admin::node_reads_follow_reach` (list, get, count, include; an update and a delete out of reach), `…::the_directory_is_the_subtree` (a write to a user outside the directory) | black-box; DB |
| R11 | `node-admin.spec.ts › child nodes are managed strictly below` (the root and B as parents); kn-core DB `authz_it::node_admin::move_needs_both_ends_in_reach`, `…::a_suspension_is_undone_from_above_only`, `…::no_move_out_of_a_suspended_node` | black-box; DB |
| R12 | `node-admin.spec.ts › child nodes are managed strictly below` (the `externalKey` refusal) | black-box |
| R13 | `node-admin.spec.ts › node types are readable, not writable` | black-box |
| R14 | kn-core DB `authz_it::node_admin::assignments_are_reach_policied` (under `predicate_only_tx` too), `…::own_assignments_are_visible_at_every_node`, `…::assignments_are_refused_off_the_literal_operations` (realtime, search, export, bulk, record tools); `kn_db::testing` catalog check (convention 8 for `org_assignment`); `schema::tests::org_assignment_policies_are_rendered` | DB; unit |
| R15 | `node-admin.spec.ts › assigns a listed profile below its node`, `… › a user outside the directory is not a reference`; kn-core DB `authz_it::node_admin::a_suspension_is_undone_from_above_only` (an assignment) | black-box; DB |
| R16 | `node-admin.spec.ts › the directory lists only users with an assignment in reach`; kn-core DB `authz_it::node_admin::directory_predicate_alone_isolates` (under `predicate_only_tx`) | black-box; DB |
| R17 | `node-admin.spec.ts › the directory hides what reveals other assignments`; kn-core `core_authz::node_admin::tests::user_members_are_an_allow_list` (a member added to `users` is hidden until listed) | black-box; unit |
| R18 | `node-admin.spec.ts › only owned users' accounts are changed`; kn-core DB `authz_it::node_admin::ownership_waits_for_a_concurrent_assignment`, `…::platform_admins_are_never_owned`, `…::assignment_count_follows_every_writer` (the pipeline and `write_root`) | black-box; DB |
| R19 | `node-admin.spec.ts › only owned users' accounts are changed`, `… › users are added only by invitation`; kn-core DB `authz_it::node_admin::a_deactivation_is_undone_from_above_only` | black-box; DB |
| R20 | `node-invitations.spec.ts › an invitation creates the user and the assignment`, `… › an invitation is held to the ceiling and below the node` (ceiling, below, self) | black-box |
| R21 | `node-invitations.spec.ts › inviting an existing email answers the same and adds only an assignment` | black-box |
| R22 | kn-identity DB `it::delivery::node_invitation_purposes` (first password, portal, access-granted; none for `INACTIVE`, `LOCKED`, `ANONYMIZED`, a pending user the invitation found, a self-signup user, a PAT inviter; the activating link only for a pending user the invitation created, of each type), `…::node_invitation_ignores_auto_invite`, `…::two_invitations_of_one_user_deliver_twice` (the receipt is the invitation row), `…::invitation_mail_is_branded_at_the_invited_node` (link and notice; none at the root), `…::an_invitation_link_activates_its_internal_invitee` (mailed while pending, activated with the password, audited, no notice, a replay activates nothing), `…::an_invitation_link_activates_nobody_else` (expired, `INACTIVE`, `LOCKED`, `ANONYMIZED`, another invitee), `…::the_sweep_keeps_an_invitees_link`, `it::portal::a_portal_invite_activates_its_invitee`, `…::a_portal_invite_activates_no_suspended_invitee`; `core_client::security::tests::node_invitation_receipt_binds_its_id_and_origin` (`existingUser` required, the root is no node); kn-core DB `internal_it::org_node_invitations` (the internal read, `existingUser`); kn-protocol mail example `access-granted` validates | DB; unit; protocol |
| R23 | kn-core DB `authz_it::node_admin::invitations_are_rate_limited` (counted on `org_node_invitation`) | DB |
| R24 | `node-invitations.spec.ts › account actions reach only owned users` (the caller's own verification included); kn-core `core_authz::identity_security::tests::{own_branch_first, non_root_needs_an_owned_target, non_root_without_manage_users_is_403, claim_is_root_only, unknown_target_is_404, non_root_is_never_platform_admin, delivery_work_is_judged_by_its_user, pat_is_judged_by_its_binding}` | black-box; unit |
| R25 | `node-invitations.spec.ts › account actions reach only owned users` (the lists answer `200` and `[]`, the rest `404`); kn-identity `it::routes::other_user_branches_ask_core` (a stand-in core records each admission; a refused user's seeded TOTP factor and federated link are not listed and not removed; a PAT on the factor list asks core with `credentialKind: PAT`) | black-box; kn-identity |
| R26 | `node-invitations.spec.ts › claim links stay root-only` | black-box |
| R27 | `node-admin.spec.ts › tokens below are listed and revoked, never minted` (a user outside the directory is `404`) | black-box |
| R28 | kn-core `core_settings::definitions::tests::node_admin_editable_needs_org_node_scope`, `…::packaged_marked_keys`, `…::node_admin_choices_names_a_list_setting` | unit |
| R29 | `node-admin.spec.ts › brands its own node and below, marked keys only` (B and the root refused); kn-core DB `authz_it::node_admin::a_node_admin_brands_its_reach` (the binding node and below; a sibling, the root and an unknown node `orgNodeNotInReach`; another scope and an unmarked key `403 nodeAdmin`; the write permission; reads, updates and deletes only its own values, others `404`), `…::a_value_outside_the_choices_is_refused`; `core_settings::node_admin::tests::a_node_admin_sees_marked_values_in_reach` | black-box; DB; unit |
| R30 | `node-admin.spec.ts › brands its own node and below, marked keys only` (no choice until the provider places one; B refused); kn-core DB `authz_it::node_admin::choices_follow_the_node` (a theme placed at A is offered at A1, not at B; the root and a sibling `orgNodeNotInReach`; a choice names an existing theme; a theme a choice list names, at a node or the tenant, is `409 IN_USE`; `400 INVALID_QUERY` for a key without choices, an unmarked key, a missing filter); `core_settings::node_guards::tests::branding_references_restrict` | black-box; DB; unit |
| R31, R32 | kn-protocol `jsonapi-lint › tree › no until names a slice that is not pending` (with `p9/07` removed); `tagging.spec.ts › the open operations are exactly the expected set` (its list gains R31–R32's operations); kn-core `core_authz::tree_gate::tests::routes_and_table_agree`, `core_authz::node_admin::tests::a_delegated_request_is_refused` | protocol; black-box; unit |
| R33 | `node-admin.spec.ts › the generic routes stay closed to a node admin` (`_history` of a user, `_aggregate` of assignments); kn-core `core_authz::node_admin::tests::{only_literal_operations_admit, includes_are_the_listed_ones}` | black-box; unit |
| R34, R35 | `node-admin.spec.ts › the manifest shows the node-admin area at a node`; `console.spec.ts › the people pages render at a node` (the invite view and the person's assignments list render at A; A's people list reads only A's assignments of a person who also holds one at B); kn-core `core_model::ui_routes::tests::{org_routes_are_node_admin, people_routes_invite_and_assign}`, `core_model::package::tests::people_views_invite_and_list_assignments`, `core_api::ui_manifest::tests::non_root_sees_only_node_admin_setup_routes`; kn-shell `OrgNodeInvite.test.tsx` (offered with `MANAGE_USERS`, nothing read without it, the one post, refusals at their fields, a lost answer not resent) | black-box; unit |
| R36 | kn-core DB `audit::it::node_invitation_is_audited`; kn-protocol `schemas/events/examples/audit.org-node-invitation.sent.json` validates | DB; protocol |
| C9 | kn-identity `it::routes::other_user_branch_refuses_a_non_root_binding`, `authority::tests::only_a_root_binding_acts_on_another_user` (✅ #1044) | kn-identity |
| C10 | as R2 | — |

## 7. Contracts touched

| Kind | Change |
|---|---|
| New | `kn-protocol/openapi/core/org-admin.yaml` (R31); `openapi/internal/org-node-invitations.yaml` (R22's internal read); `schemas/identity/delivery-command.v1` purpose `access-granted` and origin `NODE_INVITATION`; the mail template `identity.access-granted` (kn-identity's packaged templates); `schemas/events/` `audit.org-node-invitation.sent` (catalog, example); the settings `org-tree.invitations.max-per-hour`, `ui.theme.choices`, `ui.messages.choices`, `ui.home.choices`; errors `ORG_NODE_NOT_BELOW`, `NODE_ADMIN_SELF`, `PROFILE_NOT_ASSIGNABLE`, `USER_NOT_OWNED`, `SUSPENDED_ABOVE`, `ORG_NODE_SUSPENDED` and the field codes `profileNotAssignable`, `notAChoice` in `errors.yaml` |
| Changed | `schemas/metadata` and the generated config type `profiles.v1` (`assignableProfiles`); `org-assignments` (`treeScope: node`, `treeReads: down`); `ui-routes` (`nodeAdmin`) and the setup category `core.org`; the setting-definition schema (`nodeAdminEditable`, `nodeAdminChoices`) and core's four marked definitions; `schemas/internal/identity-security.v1` (`actor.orgAssignmentId`, `FEDERATED_IDENTITY`, `credentialKind` `PAT`, the delivery work's `userId`); the tags of `core/tokens.yaml`, `core/settings.yaml`, `identity/admin.yaml`, `mfa-factors.yaml`, `federated-identities.yaml`, `device-sessions.yaml` (R32); `schemas/tree/tree-state.json` (`enforcingOwners` + `kn-identity`, `pendingSlices` − `p9/07`); `generated/tree-operations.json`, `generated/system-collection-trees.json`, `reports/tree-parity.md` (regenerated) |
| Migrations | kn-core: `org_assignment`'s reach policy set with the bound user's branch, 03 R8's root insert and update policies and `no_org_assignment` (rendered by `policy::tree_policies`, R14); `platform_user.assignment_count` with its trigger and backfill, `platform_user.deactivated_by_node`; `org_node.suspended_by_node`, `org_assignment.suspended_by_node`; the table `org_node_invitation` (tenant table, RLS, convention 8, retention); `profile.assignable_profiles`; `ui_route.node_admin`; `setting_definition.node_admin_editable`, `setting_definition.node_admin_choices`. No kn-identity table changes (the purpose and origin are enum values in code and schema). |

## 8. Docs to update

- kn-core `docs/authorization.md`: a section "Node administration" (R1–R19, R27, the ceiling);
  `docs/schema.md` (`org_assignment` tree-scoped; the new columns); `docs/config-types.md`
  (`assignableProfiles`); `docs/ui-routes.md` (`nodeAdmin`, `core.org.*`); `docs/errors.md` (the
  new codes); `.claude/docs/settings.md` (`nodeAdminEditable`); kn-core `CLAUDE.md`'s package map
  (`core_authz::node_admin`, the invitation route).
- kn-identity `CLAUDE.md` and `.claude/docs/` (admission by core, the purposes).
- kn-shell's catalog docs if a block is added (R34).
- `acceptance/org-tree/README.md` (p9/07's cases and what they need).
- `inventory/features.yaml`: `core.authz.delegated-node-admin` `complete` with the cases and tests;
  `core.authz.delegated-admin` keeps `later` and gains the note "its job: p9/07".
- `specs/p9/README.md` row 07; 04's tag table and `tagging.spec.ts`'s expected set (R32).

**Security paths** (`.github/security-paths.yaml`). Already listed, so no new entry: core-authz
whole (`node_admin.rs`, `identity_security.rs`, `read_scope.rs`), core-org-tree,
`kn-core/metadata/system/collections/org-assignments.json` (its `treeScope` now decides who sees
assignments), core-settings' `authz.rs` and `api.rs` (R29), core-api's `ui_manifest.rs` (R35),
kn-identity whole, and 04's tree files in kn-protocol. New entries, each with this spec and its
reason:

- `kn-protocol/openapi/core/org-admin.yaml`: the operations that open administration below the
  root (R31);
- `kn-core/crates/core-settings/src/definitions.rs`: the check that decides which definitions a
  node admin may write (`nodeAdminEditable`, R28);
- `kn-core/crates/core-model/src/ui_routes.rs`: `nodeAdmin` decides which setup routes a non-root
  binding sees (R35);
- `kn-core/crates/core-model/src/kernel.rs`: `profiles` is a kernel collection, and its new
  `assignableProfiles` is the bound on what a node admin grants (R5);
- `kn-protocol/schemas/internal/identity-security.v1.schema.json`: the admission contract carries
  the binding that decides kn-identity's authority (R24);
- `kn-protocol/openapi/internal/org-node-invitations.yaml` and kn-core's handler of it: the read
  kn-identity's delivery trusts as an invitation (R22);
- the migration that renders `org_assignment`'s policies and `assignment_count`'s trigger
  (R14, R18): ownership and the directory rest on them.

R30's `/api/setting-choices` is served by core-settings' `api.rs`, already listed. Built: the route and R29's write check live in `kn-core/crates/core-settings/src/node_admin.rs`, a new entry beside `definitions.rs`; kn-identity's migration `0050` (`claim_link.activates_user`) is under `kn-identity/`, listed whole.

## 9. Reviewer bot

The reviewer bot reviewed this spec at `f51f0d271` (6 blockers, 13 should fix, 9 nits; PR comment
"Reviewer bot: spec p9/07"). Each finding and what changed:

| # | Finding | Disposition |
|---|---|---|
| B1 | Inviting one's own email gets around R4 | **Accepted.** R20 (2): a found user that is the caller is `403 NODE_ADMIN_SELF`; R4 names invitations. Case added. |
| B2 | R14 and R18 need root reads in a node-bound transaction | **Accepted**, with a design that needs no elevation: ownership compares `platform_user.assignment_count` (kept by a trigger) with the count below the node, under the user's row lock (R18); `me-assignments` and R4 read the bound user's own rows through one more branch of `org_assignment`'s read policy (R14). No labelled root binding is added, so rule 4 and 03 R38 stand. |
| B3 | The directory relies on RLS alone | **Accepted.** R16's `EXISTS` carries 03 R20's reach condition; DB test under `predicate_only_tx`. |
| B4 | The creation receipt cannot carry an invitation | **Accepted.** The new table `org_node_invitation` is the receipt, the id and the rate count (R20, R22, R23), with an internal read kn-identity verifies; §7 lists the migration and contract. |
| B5 | The R25 case passes with the hole open | **Accepted.** R25 pins the answers (`200` and `[]` for the two lists, `404` elsewhere); `issuerCall` returns `data` and the case asserts `[]`; the non-vacuous check (a refused user's seeded factor and link) is kn-identity's route test, since a black-box TOTP enrolment and federated link per run would need a live IdP. |
| B6 | Choices expose and let one wear a sibling's brand | **Accepted.** R30: choices are placed per node by the provider in three unmarked list settings (`ui.theme.choices`, …), and R29 accepts only a placed choice. Data, no new config vocabulary. |
| S1 | The status line, C9 and C10 misstate today's checks | **Accepted.** All three rewritten: the bound-profile holes (factor list, federated identities) and the root-projection holes (MFA reset, sessions, sign-out). |
| S2 | R25 silently takes PATs off the other-user branches | **Accepted.** `credentialKind` gains `PAT`, judged by the PAT's binding (R24). |
| S3 | R24 drops a node admin's own email verification | **Accepted.** R24 (1): the `own` branch first, every binding. Case added. |
| S4 | Delivery work, `platformAdmin` and the factor list's action | **Accepted.** kn-identity sends the work's `userId`; a non-root answer is `platformAdmin: false`; the factor list uses `MFA_RESET` (R24). |
| S5 | R18's lock does not reach kn-identity | **Accepted as a stated window** (R18): up to the admission's 30 s, needing a concurrent write above; the same window holds today for a profile change. An epoch fence in kn-identity would add a second store of ownership for a narrow race. |
| S6 | Orphan takeover and undoing decisions made above | **Accepted.** `suspended_by_node` on nodes and assignments and `deactivated_by_node` on users: undone only from that node or above (`403 SUSPENDED_ABOVE`); no move out of a suspended node (`409 ORG_NODE_SUSPENDED`); an invitation never changes a found user's status (R11, R15, R19, R21). |
| S7 | R17 is not an allow-list; the directory tells what R21 hides | **Accepted.** R17 is an allow-list; R21 now promises only the same answer and says what the directory can tell; the one-bit ownership disclosure is §5 Q6. |
| S8 | `ReplaceTreePolicies` cannot act on `org_assignment` | **Accepted.** A kn-core migration renders the policies (R14, §7). |
| S9 | `org-assignments` as a `node` collection opens to 05/06 surfaces | **Accepted.** R14 and R33: refused on every non-literal surface with `ORG_NODE_NOT_ENFORCED`; 05's and 06's work lists gain the line; DB test. |
| S10 | Includes unspecified | **Accepted.** R33 lists them; a profile is named by `meta.label`. |
| S11 | Missing negatives | **Accepted.** Cases added: the root as parent (create and move), branding at the root, tokens of a user outside the directory, `MODIFY_ALL_DATA` at A, R5's delete on `over`. The service-profile refusal stays a DB test (a service profile is a module's). |
| S12 | Delegated callers on R31's reads | **Accepted.** R31: refused until slice 06; unit test. |
| S13 | Missing security paths | **Accepted.** §8 adds the admission schema, the internal invitation read and the policy migration; R30's route is core-settings' `api.rs`, already listed. |
| N1 | `scopes` is `allowedScopes` | **Accepted** (R28). |
| N2 | `SIGN_OUT` may be redundant | **Accepted.** Dropped; sign-out keeps `DEVICE_SESSIONS`. |
| N3 | A non-root caller without `MANAGE_USERS` | **Accepted.** R24 (3): `403`. |
| N4 | R20's `id` undefined | **Accepted.** The `org_node_invitation` row (B4). |
| N5 | The quota tells an existing email | **Accepted.** Noted in R21. |
| N6 | R23's counter has no storage | **Accepted.** The invitation rows (B4). |
| N7 | Flake in the R7 case | **Accepted.** The case waits for convergence. |
| N8 | R4 at any node needs an out-of-reach read | **Accepted.** The self branch of R14 makes one's own rows visible. |
| N9 | Few positive account actions | **Accepted.** The owned user's reset and sign-out are added. |
