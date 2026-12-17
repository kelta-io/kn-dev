# P9.09 — Customer-brought identity

> **Status:** ✅ Built (2026-12-13; kn-core migration 0142, kn-identity migrations from 0023,
> kn-identity 1.20.0, kn-mcp 1.21.0; Craig reviews the PR, CLAUDE.md rule 10). Craig decided §5
> Q1–Q5 as recommended under his standing approval of 2026-12-13 ("approve all recommendations and
> PR's"). The reviewer bot reviewed this spec on kn-dev#1047, and §9 answers each finding. The
> implementer's design calls are in §10.
> **Security slice:** it changes who may sign in to a tenant, through which identity provider,
> at which node, and with which profile. It touches kn-identity (all of it is a security path),
> core's federation paths, its sign-in data and user lookup, and core's settings definitions for
> sign-in policy (CLAUDE.md rule 10; §8 lists the existing paths it touches and the new ones).
> **Repos:** kn-core (with one seeded setup route), kn-identity, kn-protocol; tests in kn-dev
> `acceptance/org-tree/` · **Extractor session:** the session that adds this file ·
> **Implementer session:** a different session (CLAUDE.md → Spec workflow). It starts when slices
> 07, 08 and 10 are built (A1–A4).
> **Reference:** `kelta-io/kelta` at `00540fe92cdcefaa7fc14b8271222197dbc1e1c8`, read for the jobs
> only. Today's Kelta has one flat user population per tenant. Its OIDC providers are tenant-wide
> (`oidc_provider`, `A/federation/DynamicClientRegistrationRepository.java`). It has no verified
> email domains and no home-realm discovery: the UI only forwards an OIDC `login_hint`
> (`kelta-ui/app/src/context/AuthContext.tsx:718-722`). Its password policy and its MFA rule are
> tenant-wide. Phase 9 has no reference for nodes ([`README.md`](README.md)). Kelta Next's own
> federation, JIT, sign-in methods, password policy and MFA are specs p5/02, p5/04–p5/07, and this
> spec extends them.

Terms are the README's (→ Terms). "0N R<n>" is rule R<n> of slice 0N's spec in this folder, and
"p5/0N" is a Phase 5 spec. This spec adds these terms:

| Term | Meaning |
|---|---|
| **email domain** | A row of `org-node-email-domains`: a mail domain a tenant has proven it controls, bound to one node (R1). |
| **node-bound provider** | An `oidc-providers` row whose `orgNodeId` names a node (R12). Its node is the **provider node**. A provider without one is **tenant-wide**, as every provider is today. |
| **method node** | For an `oidc` method of a node-bound provider, the provider node. For every other method (`password`, `magic-link`, a tenant-wide `oidc` method), the root. |
| **discovery node** | The node whose node-bound methods a sign-in page offers (R20): the request's host node (10 R30), or the node of the assignment R28's link names; otherwise the root. Never the unsigned `kn_org_node` hint, which only brands (08 R15, R16). |
| **recorded method** | The method a session or grant was authenticated by, recorded by id and method node at authentication (R34). |
| **sign-in policy** | The effective values, at one node, of the node-scoped identity settings of R24. |
| **allows** | Spec p9/02 R33's check that a sign-in method allows binding a grant to an assignment, as R26 extends it. |

## 1. Scope

Inventory row: `identity.node-sso` (turns green when this slice is built).

A provider's customer runs its own identity provider, and its people sign in through it. This
slice builds:

- **verified email domains** (core): `org-node-email-domains`, bound to a node and proven by the
  DNS proof that slice 10 built for hosts;
- **providers bound to a node** (core, kn-identity): an `oidc-providers` row, and the `oidc`
  method that offers it, may name a node. Such a provider speaks only for the verified email
  domains of its node's subtree, and its sessions bind only assignments in that subtree;
- **home-realm discovery** (kn-identity): the sign-in page offers the methods of its discovery
  node, and an email at a discovered domain goes straight to that domain's provider, from a form
  on the page or from `login_hint`;
- **JIT into a node** (core): a node-bound provider creates a new user with one assignment at the
  email domain's node, with a profile no higher than the provider's ceiling (07 R6);
- **sign-in policy per node** (core, kn-identity): which methods may bind at a node, whether MFA
  is required there, and the password policy, each inherited down the tree. A switch to a stricter
  node steps the user up (02 R20).

Black-box cases go in `acceptance/org-tree/`, every case tagged `forSlice('p9/09')`. They move no
gate list; Phase 9's gate is slice 14.

### What this slice assumes

| # | Assumption | From |
|---|---|---|
| A1 | Slice 07 is built: `profiles.assignableProfiles` and the ceiling function (07 R6) in `core_authz::node_admin`, callable for a profile that is not a caller's. | 07 |
| A2 | Slice 08 is built: the `org-node` scope, node values at `/api/admin/setting-values`, `nodeField` (08 C14), the effective-value resolver at a node without a profile or user (08 R14, R21), and `pages::branding_node` (08 R15). | 08 |
| A3 | Slice 10 is built: `core-tenancy::domains::proof` (the token, the record name, the check, the `PENDING → ACTIVE → LAPSED` machine and its job), the `domains.*` settings, and `host_node` in kn-identity (10 R29–R30). | 10 |
| A4 | Slices 03 and 04 are built: `treeScope: root` refuses a non-root binding on a system collection (03 R36), and every new operation carries `x-kn-tree` (04). | 03, 04 |

### What this slice changes in other slices

- **02 R33** (the method check and the MFA rule judged on the picked assignment) gains the method
  node, the node's allowed methods and the node's MFA requirement (R26, R27). 02 R20's switch
  check and 02 R11's picks use it unchanged, so they step up on the new rules too (R28).
- **08 §4** left "per-node sign-in methods, password and MFA policy, step-up on a switch" to this
  slice (R24–R30). **08 R14** said the sign-in data offers the tenant's methods at any node; from
  this slice it filters node-bound methods by the discovery node (R20). **08 R16 stands**: the
  `kn_org_node` hint brands a page and never chooses its methods. **08 R21's resolver** gains a
  definition member `combine` for R24's path combination.
- **10 §1 → The seam:** `org-node-email-domains` uses 10's proof unchanged, with per-tenant
  uniqueness (R9–R11). The host node, which 10 C12 trusts to choose an identity provider, chooses
  which node-bound methods the page offers (R20); the unsigned hint does not.
- **p5/06**: `oidc-providers` and `auth-methods` gain `orgNodeId` (R12); the callback gains the
  domain rule (R15) and the method check (R18); the lockout guard ignores node-bound methods (R13);
  a link carries its provider's node, and a new provider adopts a link only at the same node (R35).
- **p9/02 and p1/09b**: a session and a grant record their method by id and node (R34), and
  deleting a node-bound method ends what it authenticated.
- **p5/11**: a node that requires MFA refuses a link-code as `mfa-required` (R27).
- **p5/07**: `provisioning` gains `ceiling` and, on a node-bound provider, loses `emailDomains`
  (R14); create and reapply place and judge a node-bound provider's users at a node (R16, R17).
- **p5/04**: the password policy a person's new password must meet, and the age that expires it,
  combine the tenant's policy with the policies of the nodes the person works at, and the history
  prune keeps the deepest history any of them asks (R29).

## 2. Behavior

Phase 9 has no reference for nodes, so "Reference" names where today's Kelta does the job, or the
Kelta Next spec whose job a rule extends. "—" means no reference.

### Email domains

`org-node-email-domains` is a system collection of kn-core: `kind: data`, `treeScope: root`
(03 R13), served at `/api/org-node-email-domains`. It is not config: no config tree, export, plan,
bundle, sandbox copy or git push carries it, as 10 says of `org-node-domains`.

| # | Rule | Reference |
|---|---|---|
| R1 | **The row.** Attributes: `domain` (R2); `signInMethod` (optional, an `auth-methods` `name`: `x-kn-ref {type: auth-methods, by: key, onDelete: restrict}`, as `auth-methods.provider` names its provider; R23); and the server-written `status` (`PENDING`, `ACTIVE`, `LAPSED`), `verification` (`recordName`, `recordType` `TXT`, `recordValue`), `lastCheckedAt`, `lastCheckResult`, `proofMissingSince` and `lapsedReason`, plus the four audit fields. Relationships: `orgNode` (to-one, required, a node of the tenant, the root allowed). The client writes only `domain`, `signInMethod` and `orgNode`. | 10 R3 |
| R2 | **The domain.** `domain` follows 10 R1's host rules (ASCII, A-labels, lower case folded, `400 invalidHost` at `/data/attributes/domain`) and 10 R2's reserved list (`400 reservedHost`): a public suffix (`co.uk`), a special-use name and the platform's own hosts are refused. Any other domain, `gmail.com` included, becomes `ACTIVE` only through its proof in that domain's own DNS (R9), which only the domain's owner can publish. A missing or empty `domain` is `400 required`. A domain matches an email when it equals the part after the email's last `@`, ASCII lower-cased; there is no subdomain match (p5/07's `emailDomains` rule). | 10 R1, R2; p5/07 |
| R3 | **Add.** `POST /api/org-node-email-domains` with `domain`, optionally `signInMethod`, and the relationship `orgNode` creates a `PENDING` row with its proof (R9) and answers `201` with it. A tenant holds one row per domain: a second answers `409 CONFLICT` with `meta.id` naming its row. **Another tenant's row for the same domain never conflicts**, in any status, and may be `ACTIVE` at the same time (C1). `orgNode` missing is `400 required`, another tenant's node `400 reference`, both at `/data/relationships/orgNode`. | 10 R3 |
| R4 | **Who.** Every write needs `MANAGE_USERS` (sign-in is user administration, as `oidc-providers` and `auth-methods` are, p5/02, p5/06). A read needs `MANAGE_USERS` or `VIEW_SETUP`. Without it: `403 FORBIDDEN` on a write, and spec p1/08's read refusal on a read. Only a root binding reaches the collection: `treeScope: root` (03 R36), `x-kn-tree: root-only` (§5 Q1). Agent tier `{read: allow, write: plan}`. | p5/06 C2 |
| R5 | **Change.** A `PATCH` may change only `orgNode` (to another node of the tenant) and `signInMethod` (R23). `domain` is immutable (`400 immutable`); every other attribute is server-written (`400 readOnly`). A new node needs no new proof: the domain stays in the tenant. A `PATCH` whose new `orgNode` breaks R23 for the row's `signInMethod` is refused: `400 signInMethodNotAbove` at `/data/relationships/orgNode`. It takes effect at the next sign-in (R15). | 10 R5 |
| R6 | **Remove.** `DELETE /api/org-node-email-domains/{id}` removes a row in any status and answers `204`; its checks go with it. A node-bound provider stops speaking for the domain at the next sign-in (R15). Existing grants are not ended (C10, §5 Q3). | 10 R6 |
| R7 | **A node with an email domain is kept.** Deleting a node an email domain names answers `409 IN_USE` (spec p2/08 G2), `meta.dependants` `{type: "org-node-email-domains", key: <id>, path: "/orgNode"}`, from an `org-nodes` delete guard beside 10 R7's, backed by the foreign key `(tenant_id, org_node_id) → org_node` (`RESTRICT`). A node move takes its email domains with it: the row holds the node's id. A decommission deletes, before the tenant's nodes, its email domains, its node setting values, its node-bound methods and then its node-bound providers (R33). | 10 R7, R37 |
| R8 | **Quotas** (§5 Q5). Two protected tenant settings in the quota category, with tier values as spec p2/06 seeds them: `quota.max-email-domains` (`0` on FREE, `25` above, the `count` counter and `meta.usage`) and `quota.email-domain-adds-per-day` (`0` on FREE, `20` above; a delete refunds nothing). An add over either answers `409 QUOTA_EXCEEDED` with `meta.quota`, `meta.limit` and `meta.used`, and writes nothing. `null` is unlimited. | 10 R8 |

### The proof

| # | Rule | Reference |
|---|---|---|
| R9 | **10's proof, unchanged.** The record name (`<label>.<domain>`, fixed at add), the value (`kn-domain-verification=<token>`, a fresh 43-character token per row), the check (every resolver, absolute names, the timeouts and deadline, CNAMEs, TCP retry, the exact match), the results `VERIFIED`, `RECORD_MISSING` and `DNS_ERROR`, the scheduled job (pending checks, pending expiry, re-checks, the lapse grace, lapsed re-checks and retention) and every `domains.*` setting are `core-tenancy::domains::proof`'s, as 10 R9–R11, R13 and R14 state them. `POST /api/org-node-email-domain-checks` (relationship `domain`) asks for a check now and answers `201` with an `org-node-email-domain-checks` resource; it is throttled per domain by `domains.check.min-interval-seconds` (`429`), and `GET /api/org-node-email-domain-checks?filter[domain][eq]=<id>` lists the last `domains.check.history-size`. A domain of another tenant is `400 reference` at `/data/relationships/domain`. The job `domain-checks` (10 R13) checks both collections in the same per-tenant run. | 10 R9–R11, R13, R14 |
| R10 | **No holder across tenants.** An email domain is unique per tenant only: a `VERIFIED` check makes the row `ACTIVE` in its own `TenantTx`. There is no platform table, no `PlatformTx`, no cross-tenant holder conflict, no `TAKEOVER_PENDING` and no `taken-over` lapse: two tenants may both prove `customer.example` (C1). Lapse reasons are `proof-missing` and `reserved`. | 10 §1 → The seam |
| R11 | **Neither proof stands in for the other.** An `ACTIVE` host of `org-node-domains` never makes an email domain `ACTIVE`, and an email domain never makes a host `ACTIVE`, even with the same name. Each row has its own token; both TXT values may sit at the one name. | 10 C11 |

### Providers bound to a node

| # | Rule | Reference |
|---|---|---|
| R12 | **`orgNodeId` on `oidc-providers` and `auth-methods`.** Each config type gains the optional to-one relationship `orgNodeId` (`org-nodes`), an access attribute (`x-kn-access`), declared as each collection's `nodeField` (08 C14). <ul><li>It names a node of the tenant (`400 reference`), never the root (`400 orgNodeIsRoot`, 08 R2: a tenant-wide row leaves it null), at `/data/relationships/orgNodeId`.</li><li>It is immutable (`400 immutable`): moving a provider between customers is a delete and a create, so a link made under one node never speaks at another.</li><li>An `oidc` method of a node-bound provider must name the same node, and a method of another kind, or of a tenant-wide provider, must name none: `400 methodNodeMismatch` at `/data/relationships/orgNodeId`.</li><li>A node-bound row is data, as a node value is (08 R7): exports, plans, bundles, sandbox copies, the config graph and git pushes leave it out. It keeps its history, `ConfigChanged` and the sign-in data's per-request read (p5/02 R3).</li><li>A node a provider or method names cannot be deleted: `409 IN_USE`, `meta.dependants` naming the row, path `/orgNodeId`. A move takes them with it.</li><li>A node-bound row's `name` is unique in the tenant across node-bound and tenant-wide rows: a create, or a config apply, that reuses one answers `409 CONFLICT` with `meta.id`, so a skipped shared read (08 R7) never hides a collision.</li><li>`issuer` stays unique per tenant (p5/06 `OIDC_PROVIDER_DUPLICATE_ISSUER`): one issuer serves one node or the whole tenant (§4).</li><li>Writes stay root-only (`oidc-providers` and `auth-methods` are `root` config, 03 R13; §5 Q1), with today's permissions (`MANAGE_USERS`).</li></ul> | p5/06; 08 C14 |
| R13 | **The lockout guard ignores node-bound methods.** p5/02 C3's guard (amended by p5/06) counts only tenant-wide methods as usable: a node-bound method can never sign in a root assignment (R18), so it never keeps the tenant's administrators in. | p5/02 C3 |
| R14 | **The ceiling.** `oidc-provider-provisioning` gains `ceiling`: a profile `name` (`x-kn-ref {type: profiles, by: key, onDelete: restrict}`). It is **required** on a node-bound provider whose `provisioning` is not null (`400 OIDC_PROVIDER_CEILING_REQUIRED` at `/data/attributes/provisioning/ceiling`) and refused on a tenant-wide one (`400 notApplicable`). On write, every profile `profile.rules[*].profile` and `profile.default` name must pass 07 R6 with the ceiling as the granting profile: listed in its `assignableProfiles`, no system permission it lacks, no `assignableProfiles` name outside its list. Otherwise `400 OIDC_PROVIDER_PROFILE_ABOVE_CEILING` at the rule's pointer, with `meta.reason` (`not-listed`, `exceeds-permissions` with `meta.permissions`, `exceeds-ceiling`). When several reasons apply, `meta.reason` is the first of `not-listed`, `exceeds-permissions`, `exceeds-ceiling`. On a node-bound provider `provisioning.emailDomains` is refused (`400 notApplicable` at `/data/attributes/provisioning/emailDomains`, and p5/07's `OIDC_PROVIDER_PROVISIONING_DOMAINS` does not apply): its `ACTIVE` email domains at or below its node are the one list (R15, R16). `reapply` stays required. Every create and reapply judges again (R16, R17), so a profile that later gains a permission is refused then. | 07 R6, C2; p5/07 |
| R15 | **The domain rule: a node-bound provider speaks only for its subtree's domains.** A sign-in through a node-bound provider succeeds only when the user's email matches an `ACTIVE` email domain whose node is the provider node or a node below it (01's closure). For an unlinked identity the email is the ID token's verified email (p5/06 C11); for a linked one, the user's current email. It is checked on every callback outcome, before anything is written: a link by `verified-email`, a `confirm-password` link and its post, a linked sign-in, a JIT create and a reapply. A domain that lapsed, was removed, or moved out of the provider's subtree (R5) fails the next sign-in. Otherwise the sign-in fails with reason `email-domain-not-verified`, on the generic failure page after the failure floor (p5/06), and writes `sign-in.failed` with it. The sign-in data carries the domains (R25); core checks again on a JIT create (R16). | — (README design call 13) |
| R16 | **JIT into a node.** A create (p5/07 → The internal route, step 4) by a node-bound provider: <ul><li>also needs the email's domain `ACTIVE` at the provider node or below (R15), else `409 PROVISIONING_DOMAIN_NOT_VERIFIED`;</li><li>creates the user with no root assignment (`profileId` null, 02 R3) and one `ACTIVE` assignment, at the **email domain's node**, with the profile the rules give;</li><li>judges that profile against the ceiling by 07 R6, in the create's transaction, else `409 PROVISIONING_CEILING` with `meta.reason`, and nothing is written;</li><li>with no profile mapped, creates the user `PENDING_ACTIVATION` with no assignment, as p5/07 does without a profile.</li></ul> `PlatformWriter::FEDERATION` gains the `org-assignments` create for this. `federated-user.provisioned` gains `orgNode` and `assignment`. A tenant-wide provider creates as p5/07 does (the root assignment). | p5/07 step 4; 02 R2 |
| R17 | **Reapply at a node.** A reapply by a node-bound provider writes the profile of the user's assignment at the email domain's node, judged against the ceiling (`409 PROVISIONING_CEILING`), and the mapped attributes as p5/07 does. It never writes the root assignment or an assignment at any other node, and never creates, removes, suspends or resumes one. When the user has no assignment at that node, the profile is left alone (`changed` lacks `profile`). The mapped `users` attributes (`firstName`, `lastName`, `locale`, `timezone`) are written only when every live assignment of the user lies in the provider's subtree: a customer's IdP never renames a person who also works elsewhere, a root administrator included. `federated-user.remapped` gains `assignment`. | p5/07 step 5 |
| R18 | **A method binds only within its node.** A method allows an assignment only when the method node is the assignment's node or one of its ancestors (R26 (b)). So a customer's provider signs a person in, and the person binds only assignments in that customer's subtree: the picker shows every other assignment disabled with "Sign in another way to use this" (02 R33), the automatic picks never choose one (02 R11), a switch to one answers `400 insufficient_user_authentication` (02 R20), and posting a disabled row's id is refused as 02 R33 refuses it. When the method allows none of the person's live assignments, the federated sign-in fails as R26 fails a password: on the generic failure page after the floor, reason `method-not-allowed` on `sign-in.failed`, **before any link, provisioning or reapply write**. Only a person with no live assignment at all gets `access_denied` "No active assignment" (02 R13; a suspended node, R33). A tenant-wide method's node is the root, so nothing changes for it. | 02 R33; §5 Q2 |
| R19 | **Grant holders.** A user with a platform-admin grant never signs in through any federated method (p5/06 C13), node-bound included. | p5/06 C13 |

### Home-realm discovery

| # | Rule | Reference |
|---|---|---|
| R20 | **The page offers its node's methods.** The sign-in page offers every enabled tenant-wide method, as today, and a node-bound method only when its node is the page's discovery node or an ancestor of it. A sibling's or a descendant's method never appears. The discovery node comes only from trusted inputs: the request's host node (10 R30's `host_node`, which 10 C12 lets choose the identity provider), else the node of the assignment R28's link names, else the root. The `kn_org_node` hint never chooses it: it brands the page and nothing else (08 R15, R16; 08 §5 Q3). On the platform's own host a customer's person reaches the button through discovery (R21, R22). Showing a button grants nothing: R15 and R18 hold whatever the page shows (C6). `idp_hint` naming any enabled method still starts it (p5/06 R6). | 08 R16; 10 R30, C12 |
| R21 | **The discovery form.** When the tenant has at least one `ACTIVE` email domain with a `signInMethod`, the sign-in page renders `form#home-realm` above the password form: one field, `email` (`#home-realm-email`), the hidden `auth_request`, and the button `#home-realm-submit`, posting to `I/federation/discover`. The post, bound to the browser as `I/federation/start` is: <ol><li>reads the domain of `email` (R2's match); an `email` longer than 320 characters, or without an `@`, is a miss;</li><li>finds an `ACTIVE` email domain of the tenant with that domain and a `signInMethod` that is enabled and ready, at or below the discovery node (R20: on a customer's host only that customer's domains are discovered);</li><li>when found, starts that method exactly as `POST I/federation/start` does (p5/06 → Start), with nothing of the email sent to the provider;</li><li>otherwise renders the sign-in page again, `200`, with `#username` filled with `email` and the notice `#home-realm-none`, whose text is the `ui-messages` key `module.kn-identity.sign-in.home-realm-none` (kn-identity's package copy keys are module-prefixed) (default "Sign in with your password or another option"; rule 1). The answer is the same for an unknown domain, a domain without a method, a pending or lapsed domain, a domain outside the discovery node and a disabled method.</li></ol> A tenant without such a domain renders no form, and the route answers its sign-in page with `#home-realm-none`. | — |
| R22 | **`login_hint` discovers.** An authorization request whose `login_hint` is an email at a domain R21 finds, with no `idp_hint`, starts that method instead of showing the sign-in page, as `idp_hint` does (p5/06 R6). It applies only where the page would be shown: a request a browser session already satisfies signs in from the session as today. `idp_hint` wins over `login_hint`. `prompt=none` never redirects to a provider: without a session it answers `login_required`, as today. A hint that discovers nothing (an unknown, pending or lapsed domain, or one R21 skips) shows the page with `#username` filled, as today. | p5/06 R6; OIDC Core 3.1.2.1 |
| R23 | **`signInMethod` names a method allowed to speak for the domain.** It must name an `oidc` method (`400 signInMethodKind`) whose method node is the domain's node or an ancestor of it: a tenant-wide method, or a node-bound one at or above the domain (`400 signInMethodNotAbove`), both at `/data/attributes/signInMethod`. The reference restricts: a method an email domain names cannot be deleted (`409 IN_USE`). A `PATCH` of the email domain that breaks the rule is refused (R5). A node move (01 R11) that breaks it is not refused; R21 then skips that domain (it discovers nothing) until an admin fixes it, and R15 decides every sign-in. | rule 1 |

### Sign-in policy per node

| # | Rule | Reference |
|---|---|---|
| R24 | **The node-scoped keys** (kn-identity's packaged definitions, category `sign-in-policy`, `writePermission` `MANAGE_USERS`, `guard: true`, none `nodeAdminEditable`, §5 Q1): <ul><li>`identity.sign-in.allowed-methods`: scope **`org-node` only**, `null` or 1–20 unique `auth-methods` names (`x-kn-ref`, `restrict`), default `null` (every method). The methods that may bind an assignment at the node (R26 (c));</li><li>`identity.mfa.required`: scope **`org-node` only**, boolean, default `false`. Whether binding an assignment at the node needs a second factor (R27);</li><li>`identity.password.min-length`, `required-character-classes`, `history-depth`, `max-age-days`, `dictionary-check` and `personal-data-check` gain the `org-node` scope beside their platform, tier and tenant scopes (R29).</li></ul> The first two have no tenant scope: the tenant already sets both on its `auth-methods` rows (`enabled`, `mfa.required`), and with no tenant or root value a node value can never lock out a root assignment. `max-length`, `lockout-threshold`, `lockout-duration-seconds` and `history-refusal-limit` stay tenant-wide: they bound the credential and its abuse, not a node's people. **A child node only tightens**: these keys do not take 08's nearest value but combine every value on the path from the root to the node, by a definition member `combine` that 08 R21's resolver and its preview honour: `allowed-methods` `intersect` (the intersection of every non-null value; null when none is set), `mfa.required` `any` (true when any node says true), and each password key `strictest` with the tenant's value (R29's combination; §10 item 2 names each key's operator). A method a node value of `allowed-methods` names cannot be deleted: the `auth-methods` delete guard probes node setting values as 08 R3's guards do for `ui-themes` and `ui-routes` (`409 IN_USE`, `meta.dependants` naming the value). | DC 10; 08 R9 |
| R25 | **Core answers the policy with the assignments.** Core's sign-in lookup (`user-lookup.v1`) gains, on each live assignment: `orgNodePath` (the assignment's node and its ancestors, nearest first, the root last) and `signInPolicy` (`allowedMethods`, `mfaRequired`, and `password`: `minLength`, `requiredCharacterClasses`, `historyDepth`, `maxAgeDays`, `dictionaryCheck`, `personalDataCheck`), combined along the tenant and that node's path (R24), never from a profile or user value (08 R21's resolution), in the lookup's `TenantTx`. A root assignment's path is `[root]` and its policy the tenant's. The sign-in data (`sign-in-data.v1.3`) gains, on every method, `orgNodeId` (null for a tenant-wide method), and on a node-bound `oidc` method's `oidc`, `emailDomains`: the `ACTIVE` email domains at its node or below. kn-identity reads both per step, as it reads them today, and caches nothing (rule 3). | 02 R33; 08 R21 |
| R26 | **The method check** (amends 02 R33). A method M allows assignment X of user U when all hold: <ol type="a"><li>today's checks: `userTypes` holds U's type, and `profiles` is null or holds X's profile;</li><li>M's method node is in X's `orgNodePath` (R18);</li><li>X's `allowedMethods` is null or holds M's `name`.</li></ol> Authentication still passes the method check when M allows at least one of U's live assignments (02 R33), else fails as a wrong password does (p5/02 C12), so a node that requires its own provider refuses its people's password at the form with the generic failure. The check is judged on core's lookup **before** the password is verified; a refusal still does a wrong password's work (one argon2id and one bcrypt verification, then the failure floor), is never counted toward lockout, and answers the same page, so it tells nothing about the password. | 02 R33; p5/02 C12 |
| R27 | **MFA at a node** (amends 02 R33). Binding X needs a second factor when M's MFA rule asks one for X's profile (p5/05), **or** X's `mfaRequired` is true. It is satisfied as p5/05 states: a session whose `amr` holds `mfa`, or a federated sign-in whose ID token's `amr` holds a value of M's `mfa.acceptAmr`. When it is due and unmet, the pick runs the MFA step (challenge, or enrolment) before the code (02 R33). A grant path that cannot run the MFA step treats a due node MFA as a user whose MFA rule asks one: the headless link-code refuses with `mfa-required` (p5/11 C12), direct login (test only) refuses as it does for such a user, and a non-interactive default pick (02 R15) never binds such an assignment without a second factor. | 02 R33, R15; p5/05; p5/11 C12 |
| R28 | **Step-up on a switch.** 02 R20's target check is R26 and R27: a target the grant's method does not allow, or one that needs a second factor the grant's `amr` lacks, answers `400 insufficient_user_authentication` and spends nothing. The shell re-authorizes with `prompt=select_account` (02 C16). On the picker, a row that needs a second factor runs the MFA step when picked. A row the session's method does not allow is disabled, and its "Sign in another way to use this" is a link (`#assignment-other-<id>`) to `I/assignment-picker/other`, which renders the sign-in page for the same pending request, with that assignment's node as the discovery node (so its node's methods show, R20) and the browser's session set aside, as `prompt=login` does. The route is bound to the browser like the picker (the pending request and its cookie); its `assignment` must be a live assignment of the pending request's user, else the discovery node is the root. It only marks the pending request to ignore the session: it purges nothing, and a `GET` changes no grant. A new sign-in there replaces the browser's session (p1/09a). | 02 R20, C16 |
| R29 | **A person's password policy.** A password belongs to the person, who may work at many nodes, so the policy a new password must meet, at every set (the change, the forced change, the expired change, a reset, a claim, a first password), is the strictest combination of the tenant's policy and the `password` policy of each of the user's live assignments: the largest `minLength` and `historyDepth`, the union of `requiredCharacterClasses`, `dictionaryCheck` and `personalDataCheck` when any is true, and the smallest non-zero `maxAgeDays` (0 when all are 0). p5/04 C7's expiry at sign-in uses that `maxAgeDays`. A user with no live assignment takes the tenant's. A tightened policy applies at the next set, and a shorter maximum age at the next sign-in, as p5/04 says of the tenant's. The `history prune` task keeps, per tenant, the largest `history-depth` of the tenant's value and every node value, and a node value's change enqueues the tenant's prune as a tenant value's change does. The rules' messages are today's. | p5/04 C3, C7 |
| R30 | **Policy applies when a grant is bound.** R26–R29 are judged at a sign-in's pick, a non-interactive grant's default pick (02 R15) and a switch. A refresh does not judge them again (02 R23 re-checks liveness only): a grant bound before a node's policy tightened keeps working until it ends, or until an admin signs the user out (`I/user-sign-outs`) (§5 Q3). | p5/04 C7 |

### Isolation, events and lifecycle

| # | Rule | Reference |
|---|---|---|
| R31 | **Tenant isolation.** Another tenant's email domain or check is `404` by id; another tenant's node or method is `400 reference`; an add never conflicts across tenants (R3), and nothing answers whether another tenant holds a domain. The sign-in data and lookup read only the issuer's tenant. | CLAUDE.md rule 4 |
| R32 | **Audit.** Every pipeline write of an email domain emits its record event and one security audit event (spec p2/11): `org-node-email-domain.added`, `.verified`, `.lapsed` (reason `proof-missing` or `reserved`), `.expired`, `.moved` (old and new node), `.removed`. `sign-in.failed` gains the reasons `email-domain-not-verified` (R15), `method-not-allowed` (R18) and `link-node-mismatch` (R35); `grant.revoked` gains `method-removed` (R34). `federated-user.provisioned` and `.remapped` gain the node and assignment (R16, R17). None holds an email, a claim value or a name. | 10 R36; p5/07 |
| R33 | **Lifecycle.** A decommission deletes, before the tenant's nodes, its email domains, its node setting values, its node-bound methods and then its node-bound providers (R7). A sandbox copy carries no email domain and no node-bound provider or method (R12). A suspended node's assignments are not live (01 R14), so its people sign in through its provider and get `access_denied` (02 R13). `kn-migrate-from-kelta` imports no email domain: today has none. | 10 R37; 01 R14 |
| R34 | **The method is recorded by id and node.** At authentication a session and a grant record the method's id and its method node (`sign_in_method_id`, `sign_in_method_node`) beside its name. R26 (b), R27 and R28 judge the recorded node, never a row found again by name: a method re-created under the same name, tenant-wide or at another node, gives an old session or grant nothing. A recorded id that no longer names a method allows no assignment: a switch answers `400 insufficient_user_authentication` and a silent sign-in shows the sign-in page. Deleting a node-bound method or provider revokes every grant that recorded it, and purges its sessions, through the revoke procedure under each user's lock (reason `method-removed`), from kn-identity's `ConfigChanged` handler (rule 3). The migration fills the id and node of every live grant and session by its name (all are tenant-wide before this slice). | p1/09b → The revoke procedure; 02 R33 |
| R35 | **A link carries its provider's node.** `identity.federated_identity` gains `org_node_id`: the provider node when the link was made, null for a tenant-wide provider. A provider uses a link only at its own node; a link made at another node (or tenant-wide, for a node-bound provider) fails the sign-in with reason `link-node-mismatch`, writes nothing, and stays until an admin unlinks it (`DELETE I/federated-identities`, p5/06). p5/06's adoption of a deleted provider's links by a new provider of the same issuer holds only at the same node, so re-creating a customer's issuer elsewhere, or tenant-wide, adopts none of its links. | p5/06 C10–C13 |

## 3. Deliberate changes

No reference for nodes: these are the extractor's design calls on top of the README's.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Email domains are unique per tenant, not per platform** (R3, R10). | yes | Discovery and the domain rule run inside the tenant's own issuer, so no cross-tenant routing needs one holder (10 §1 → The seam). Two provider tenants may both serve one customer. A platform-wide holder would tell one tenant that another uses a domain, and needs the platform table and takeover machine 10 built for hosts. |
| C2 | **The proof is 10's; the collection is new** (R9, R11). | no | One DNS check and one lapse machine. A host proves one name's DNS; an email domain proves the mail zone. Neither stands in for the other. |
| C3 | **A node-bound provider speaks only for verified domains of its subtree** (R15). | yes | A customer controls its IdP and every claim in it. Without a proof, its IdP could assert another customer's address, or the provider's own staff's, and link or create that account. The DNS proof shows the customer controls that mail zone, which already lets it reset passwords of its addresses by mail. |
| C4 | **A method binds only within its node** (R18, R26 (b)). | yes | The provider node is what the customer is trusted with. A person the customer's IdP authenticates may also work elsewhere (§5 Q2); this keeps the customer's IdP from ever binding a session at a sibling, an ancestor or the root. |
| C5 | **The JIT ceiling is a profile, judged by 07 R6** (R14, R16, R17). | yes | The same ceiling node admins have (07 C2), with no second mechanism: a list written once goes stale when a profile gains a permission, so it is judged at every create and reapply, not only when the rules are saved. |
| C6 | **Only trusted inputs choose a page's node-bound methods** (R20). | yes | 08 decided the `kn_org_node` hint changes only how a page looks (08 R16, §5 Q3), and 10 C12 gives the choice of identity provider to the trusted host node. Keeping both decisions costs nothing: on the platform host, discovery (R21, R22) reaches a customer's provider, and R28's link reaches it from the picker. Which buttons show still grants nothing: R15 and R18 decide who signs in where. |
| C7 | **Discovery is a form plus `login_hint`, not an identifier-first page** (R21, R22). | yes | Every tenant's sign-in page keeps today's form (p1/09a R8, the conformance plans). A tenant with no discovered domain sees no change. `login_hint` is the standard way an app that knows the email skips the form. |
| C8 | **Allowed methods and MFA are node-only keys; the tenant keeps its `auth-methods` rows** (R24). | yes | One tenant-wide mechanism already exists for both. A node-only key means no value can apply at the root, so no node setting locks out the tenant's administrators, and R13's guard stays the one lockout rule. |
| C9 | **A person's password policy is the strictest of the nodes they work at** (R29). | yes | There is one password per person (README → one authN boundary). Judging it at each bind would need the password at every switch; combining at every set keeps p5/04's model: rules at a set, age at a sign-in. |
| C10 | **Policy is judged at a bind, not at a refresh** (R30). | yes (old grants keep working) | As p5/04 C7 for expiry, and as a change of the tenant's methods today. A refresh that read every assignment's policy would turn a setting change into a mass sign-out with no audit of who decided it; an admin who wants that signs the users out. |
| C11 | **Core resolves node policy; kn-identity decides** (R25). | no | Core owns the tree and the settings; kn-identity owns the sign-in. One lookup per sign-in, already made today, carries everything, so kn-identity reads no tree and keeps no node cache. |
| C12 | **A node-bound provider or method is data, not config** (R12). | yes | A node id means nothing in another tenant or a sandbox (08 R7). The rows still use the config types' validation, history and setup pages, as node setting values do. |
| C13 | **A session and a grant record their method by id and node** (R34). | no | Today both keep the method's name and look it up again. With node-bound methods a re-used name would carry an old session to a new node; the recorded node makes the bind check independent of later config, and a removed customer method ends what it authenticated. |
| C14 | **A federated link carries its provider's node** (R35). | yes | Links are found by `(issuer, subject)`, and a new provider of the same issuer adopts them. Scoping adoption to the node keeps a customer's links from ever becoming tenant-wide or another node's. |
| C15 | **Node sign-in policy only tightens down the tree** (R24). | yes | Nearest-first inheritance would let a child node switch off its parent's MFA or widen its methods. A security policy that combines along the path (intersection, any, strictest) means a node's rule holds for its whole subtree, and stays sound if node admins later edit it. |

### The shape

```sql
-- kn-core migration. treeScope: root (03 R13): a catalog exception with that reason.
CREATE TABLE org_node_email_domain (
    tenant_id        uuid NOT NULL,
    id               uuid NOT NULL,                      -- UUIDv7
    domain           text NOT NULL CHECK (domain = lower(domain) AND length(domain) <= 253),
    org_node_id      uuid NOT NULL,
    sign_in_method   text,                               -- auth-methods name (R23)
    status           text NOT NULL CHECK (status IN ('PENDING', 'ACTIVE', 'LAPSED')),
    token            text NOT NULL CHECK (length(token) = 43),
    record_name      text NOT NULL,
    proof_missing_since timestamptz, last_checked_at timestamptz, last_check_result text,
    lapsed_reason    text CHECK (lapsed_reason IN ('proof-missing', 'reserved')),
    status_changed_at timestamptz NOT NULL,
    -- the four audit columns of every system collection
    PRIMARY KEY (tenant_id, id),
    UNIQUE (tenant_id, domain),                          -- R3, C1: per tenant only
    CHECK ((status = 'LAPSED') = (lapsed_reason IS NOT NULL)),
    FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT
);
CREATE INDEX ix_org_node_email_domain_node ON org_node_email_domain (tenant_id, org_node_id);
CREATE INDEX ix_org_node_email_domain_due ON org_node_email_domain (tenant_id, status, last_checked_at);
-- org_node_email_domain_check and org_node_email_domain_adds, as 10's two tables.

ALTER TABLE oidc_provider ADD COLUMN org_node_id uuid,
    ADD FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;
ALTER TABLE auth_method ADD COLUMN org_node_id uuid,
    ADD FOREIGN KEY (tenant_id, org_node_id) REFERENCES org_node (tenant_id, id) ON DELETE RESTRICT;
```

A user-lookup assignment as core answers it (R25):

```json
{ "id": "0193…", "orgNodeId": "0193…a1", "orgNodeName": "Customer A1", "profileName": "Customer user",
  "orgNodePath": ["0193…a1", "0193…a", "<tenant id>"],
  "signInPolicy": { "allowedMethods": ["customer-a-sso"], "mfaRequired": true,
    "password": { "minLength": 15, "requiredCharacterClasses": [], "historyDepth": 3, "maxAgeDays": 0,
                  "dictionaryCheck": true, "personalDataCheck": true } } }
```

How Ada of `customer-a.example` signs in through the provider's page:

1. The page (discovery node: the root) shows the password form, tenant-wide buttons and
   `form#home-realm`. Ada types her email there.
2. `customer-a.example` is an `ACTIVE` email domain at node A whose `signInMethod` is
   `customer-a-sso`, bound to A. kn-identity starts that method (R21).
3. Her IdP authenticates her and reports `amr: ["mfa"]`. The domain rule holds: her email's
   domain is `ACTIVE` at A (R15).
4. She holds assignments at A1 (below A) and at B. The method allows A1 only (R18): A's
   `allowedMethods` lists it and A1 inherits that. B's row is disabled on the picker, or skipped by
   the automatic pick. A1 requires MFA (R27), which `acceptAmr` satisfies.

## 4. Not in this slice

| What | Why | Where instead |
|---|---|---|
| Node admins configuring their own IdP, domains or sign-in policy | §5 Q1: a provider row needs a vault credential and changes who may sign in | a later slice, when a provider asks |
| SAML providers | No `saml` method kind exists yet (p5/02) | the kind's own slice |
| SCIM per node | It waits for SCIM itself (README → Not in Phase 9) | — |
| Subdomain matching (`eu.customer.example` from `customer.example`) | A subdomain is often delegated; each is proven on its own (R2) | — |
| Sign-in pages on the customer's own domain | 10 §5 Q1 | a later slice |
| A node's From address needing a verified email domain | 10 R34: the tenant's relay verifies senders | a later slice, if a relay without sender checks needs it |
| IdP-initiated sign-in | Not served by p5/06 either | — |
| Per-node session lifetimes, lockout thresholds | Credential- and session-level, not per node (R24) | — |
| Ending grants when a node's policy tightens or a domain is removed (deleting a node-bound method does end them, R34) | §5 Q3, C10 | an admin's `I/user-sign-outs` |
| One issuer serving several nodes (a multi-tenant IdP whose issuer many customers share) | p5/06 keeps `issuer` unique per tenant; several providers on one issuer need the node in the link's key and a rule for which provider a callback belongs to | a later slice, when a provider asks |

## 5. Open questions

For Craig: product calls only, each with a recommendation. All five are decided as recommended
under Craig's standing approval of 2026-12-13 ("approve all recommendations and PR's"); the rules
above already hold the decisions.

- **Q1. Who configures a customer's identity provider, email domains and sign-in policy?**
  ✅ Decided as recommended (Craig's standing approval, 2026-12-13).
  - **Recommendation: the provider (a root binding), in this slice.** `oidc-providers`,
    `auth-methods` and the email domains stay root-only, and the policy keys are not
    `nodeAdminEditable` (R4, R12, R24).
  - A provider row holds a vault credential and decides who may sign in; the domain proof is a DNS
    record the customer publishes either way. The provider's staff set it up once per customer.
  - The alternative lets a node admin configure its own node's IdP and policy. It needs
    node-scoped vault credentials and ceiling rules for policy values; it can follow when a provider
    asks.
- **Q2. A person a customer's IdP signs in also works elsewhere in the tenant. What happens?**
  ✅ Decided as recommended (Craig's standing approval, 2026-12-13).
  - **Recommendation: the sign-in succeeds, and the session binds only assignments in the
    customer's subtree** (R18). The other assignments show disabled on the picker; to work there,
    the person signs in another way (R28).
  - A consultant from customer A who also helps customer B keeps one account and uses A's SSO for
    A's work. The domain proof already makes A the authority for its addresses (C3).
  - The alternative refuses the IdP's sign-in for anyone with an assignment outside the subtree.
    It is stricter, but locks such a person out of A when A enforces SSO (R24), and changes with
    every grant made elsewhere.
- **Q3. Does tightening a node's sign-in policy end the sessions already bound there?**
  ✅ Decided as recommended (Craig's standing approval, 2026-12-13).
  - **Recommendation: no** (R30, C10). The new policy applies at the next sign-in or switch, as a
    change of the tenant's methods or password age does today. An admin who wants everyone out signs
    them out.
  - The alternative re-judges policy at every refresh, which turns a setting change into a silent
    mass sign-out.
- **Q4. Discovery tells anyone who guesses a domain that it is one of the provider's customers,
  and which identity provider (issuer, client id) it signs in through. Accept?**
  ✅ Decided as recommended (Craig's standing approval, 2026-12-13; reframed after the reviewer
  bot, §9 finding 18).
  - **Recommendation: yes** (R21, R22). Every home-realm discovery does this: the redirect is the
    feature, and the issuer and client id are public in any OIDC redirect. An unknown domain, a
    pending one and one without a method get the same page, and it tells nothing about users or
    accounts. On a customer's own host only that customer's domains are discovered.
  - The alternative hides discovery behind the password post, which would need a password first,
    or offers discovery only on customers' hosts, which leaves the platform host without it.
- **Q5. Who may verify email domains, and how many?** ✅ Decided as recommended (Craig's standing
  approval, 2026-12-13).
  - **Recommendation:** the same tier values as 10 §5 Q4. `quota.max-email-domains` is `0` on FREE
    and `25` above; `quota.email-domain-adds-per-day` is `0` on FREE and `20` above. Both can be
    changed per tenant by a platform admin (R8).
  - Each costs a DNS check a day. FREE has only the root node (01 §5 Q1), so it has no customer to
    bind a domain to.

## 6. Test map

Black-box cases are in `acceptance/org-tree/tests/email-domains.spec.ts` and
`node-identity.spec.ts` (every case `forSlice('p9/09')`), with helpers in
`support/node-identity.ts`. The proof cases read `DNS_STAND_IN_URL` as slice 10's do; the
federation cases read `KEYCLOAK_URL`, `KEYCLOAK_ISSUER_ORIGIN`, `KEYCLOAK_ADMIN` and
`KEYCLOAK_ADMIN_PASSWORD` as `acceptance/auth/` does, and skip without them. Internal rules are
tests the implementer writes; the names below are the ones this spec expects, and the PR may rename
them by updating this table.

| Rule | Test | Where |
|---|---|---|
| R1, R3, C1 | `email-domains.spec.ts › an add is pending and names its proof`, `› one row per domain per tenant`, `› two tenants may verify the same domain` (needs tenant B and `DNS_STAND_IN_URL`) | black-box |
| R2 | `email-domains.spec.ts › a domain that is not an ASCII host or is a public suffix is refused`; `core_tenancy::email_domains::tests::shape_is_the_host_rule`, `…::matches_only_the_exact_domain` | black-box; kn-core unit tests |
| R4 | `email-domains.spec.ts › a member neither adds nor reads email domains` (needs `MEMBER_TOKEN`); `kn_core::authz_it::email_domains_are_root_only` (a binding below the root is refused) | black-box; kn-core DB test |
| R5 | `email-domains.spec.ts › a domain moves to another node and keeps its status`, `› the domain is immutable` | black-box |
| R6 | `email-domains.spec.ts › a removed domain is gone with its checks` | black-box |
| R7 | `email-domains.spec.ts › a node with an email domain is not deleted` | black-box |
| R8 | `kn_core::email_domains_it::max_email_domains_refuses_at_the_limit`, `…::adds_per_day_count_deletes_too` | kn-core DB tests |
| R9 | `email-domains.spec.ts › a check with the record activates the domain`, `› a check without the record finds it missing`, `› checks are throttled per domain` (all need `DNS_STAND_IN_URL`); `kn_core::email_domains_it::the_job_checks_both_collections`, `…::missing_proof_lapses_after_the_grace` | black-box; kn-core DB tests (clock-provider) |
| R10 | `kn_core::email_domains_it::no_platform_table_is_written` (scan: no `PlatformTx` in `email_domains`), `…::two_tenants_are_both_active` | kn-core DB tests |
| R11 | `email-domains.spec.ts › a custom host's proof does not verify an email domain` (needs `DNS_STAND_IN_URL`) | black-box |
| R12, C12 | `node-identity.spec.ts › a provider and its method are bound to one node` (root, mismatch, provider and method immutable, `IN_USE`; needs Keycloak); `kn_core::config_it::node_bound_rows_leave_the_config_tree`, `…::a_node_with_a_provider_is_not_deleted`, `…::a_node_bound_name_is_unique_across_config` | black-box; kn-core DB tests |
| R13 | `kn_core::auth_methods_it::the_lockout_guard_ignores_node_bound_methods` | kn-core DB test |
| R14, C5 | `node-identity.spec.ts › provisioning on a node-bound provider needs a ceiling` (missing, a rule above it, `emailDomains` refused, a ceiling on a tenant-wide provider); `core_metadata::oidc_providers::tests::ceiling_checks_every_rule`, `…::reason_order` | black-box; kn-core unit tests |
| R15, C3 | `node-identity.spec.ts › a node-bound provider signs in a verified domain's person`, `› a node-bound provider refuses an unverified domain` (a pending domain, a domain active only at a sibling; both need Keycloak and `DNS_STAND_IN_URL`); `kn_identity::it::federation::node::the_domain_rule_on_every_outcome` (link, confirm, linked, create, reapply), `…::a_removed_domain_refuses_the_next_sign_in`, `…::a_lapsed_or_moved_domain_refuses`, `…::a_refusal_writes_nothing` | black-box; kn-identity DB tests |
| R16 | `node-identity.spec.ts › JIT creates the user at the domain's node` (needs Keycloak and `DNS_STAND_IN_URL`); `kn_core::federation_it::node_create_places_at_the_domain_node`, `…::node_create_refuses_an_unverified_domain`, `…::node_create_refuses_a_profile_above_the_ceiling`, `…::no_profile_creates_pending_without_assignment` | black-box; kn-core DB tests |
| R17 | `kn_core::federation_it::node_reapply_writes_only_the_domain_node_assignment`, `…::node_reapply_judges_the_ceiling`, `…::node_reapply_creates_no_assignment`, `…::node_reapply_skips_attributes_of_people_outside` | kn-core DB tests |
| R18, C4 | `node-identity.spec.ts › a node-bound method binds only within its node` (root, reseller and sibling rows disabled, a disabled id posted, the customer row binds; also R28's `#assignment-other-<id>` link), `› a node-bound grant does not switch out of its subtree` (needs `OIDC_SWITCH_*`); both need Keycloak and `DNS_STAND_IN_URL`; `kn_identity::assignments::tests::method_node_must_be_on_the_path`, `kn_identity::it::federation::node::no_allowed_assignment_writes_no_link` | black-box; kn-identity unit and DB tests |
| R19 | `kn_identity::it::federation::node::a_grant_holder_never_signs_in` | kn-identity DB test |
| R20, C6 | `node-identity.spec.ts › the page offers a node-bound method only at a trusted node` (the root, the `kn_org_node` hint at the node, R28's link at the node); `kn_identity::pages::tests::node_methods_follow_the_discovery_node` (host node, child, sibling, ancestor), `…::the_hint_never_chooses_methods` | black-box; kn-identity unit tests |
| R21, C7 | `node-identity.spec.ts › the discovery form starts the domain's provider`, `› an unknown domain shows the password form` (an unknown domain, a pending one, an email over 320 characters); `kn_identity::it::federation::discover::the_same_page_for_every_miss`, `…::no_form_without_a_discovered_domain`, `…::the_post_is_bound_to_the_browser`, `…::discovers_only_below_a_customer_host` | black-box; kn-identity DB tests |
| R22 | `node-identity.spec.ts › login_hint at a discovered domain skips the page` (and a pending or unknown domain shows the page); `kn_identity::it::federation::discover::idp_hint_wins`, `…::a_session_signs_in_without_discovery`, `…::prompt_none_never_redirects` | black-box; kn-identity DB tests |
| R23 | `email-domains.spec.ts › signInMethod must be an oidc method at or above the domain` (`signInMethodKind`, `reference`); `node-identity.spec.ts › signInMethod may not name a method below the domain` (`signInMethodNotAbove` on add and on a move, `IN_USE` on the method's delete; needs Keycloak); `kn_identity::it::federation::discover::a_broken_method_discovers_nothing` | black-box; kn-identity DB test |
| R24, C8, C15 | `node-identity.spec.ts › allowed methods and MFA take only the org-node scope`, `› a node that requires MFA steps up the pick` (a child's `false` does not loosen it); `settings::tests::node_policy_definitions`, `kn_settings::resolve::tests::combine_along_the_path`, `kn_core::auth_methods_it::a_method_a_node_value_names_is_in_use` | black-box; kn-identity, kn-sdk-rust unit tests; kn-core DB test |
| R25, C11 | `kn_core::identity_it::lookup_answers_path_and_policy_per_assignment`, `…::policy_ignores_profile_and_user_values`, `…::sign_in_data_lists_active_domains_of_the_subtree` | kn-core DB tests |
| R26 | `node-identity.spec.ts › a node that allows only its provider refuses the password there` (the picker disables the row; a person with only that assignment fails like a wrong password); `kn_identity::assignments::tests::allowed_methods_filter`, `kn_identity::it::assignments::a_method_refusal_is_a_wrong_password` (equal work, not counted) | black-box; kn-identity unit and DB tests |
| R27 | `node-identity.spec.ts › a node that requires MFA steps up the pick`; `kn_identity::it::assignments::node_mfa_runs_the_step`, `…::accept_amr_satisfies_node_mfa`, `kn_identity::it::headless::node_mfa_refuses_a_link_code`, `kn_identity::it::direct_login_refuses_node_mfa` | black-box; kn-identity DB tests |
| R28 | `node-identity.spec.ts › a switch to a node that requires MFA is insufficient_user_authentication` (needs `OIDC_SWITCH_*`), `› the page offers a node-bound method only at a trusted node` (the other-method link); `kn_identity::it::picker::other_method_link_sets_the_session_aside`, `…::other_route_needs_a_live_assignment` | black-box; kn-identity DB tests |
| R29, C9 | `node-identity.spec.ts › a password change meets the strictest node's policy`; `kn_identity::password::policy::tests::strictest_combination`, `kn_identity::it::password::expiry_takes_the_shortest_node_age`, `kn_identity::password::history::tests::prune_keeps_the_deepest_depth` | black-box; kn-identity unit and DB tests |
| R30, C10 | `kn_identity::it::refresh::a_tightened_policy_ends_nothing` | kn-identity DB test |
| R31 | `email-domains.spec.ts › another tenant's email domain is not found` (needs tenant B) | black-box |
| R32 | `kn_core::email_domains_it::every_transition_audits_once`; `kn_identity::it::federation::node::refusal_is_audited_without_the_email` | kn-core and kn-identity DB tests |
| R33 | `kn_core::email_domains_it::decommission_deletes_before_nodes` (domains, node values, methods, providers), `kn_core::sandboxes_it::a_copy_carries_no_node_bound_row`, `kn_identity::it::federation::node::a_suspended_node_is_access_denied` | kn-core and kn-identity DB tests |
| R34, C13 | `kn_identity::it::refresh::a_reused_method_name_grants_nothing` (a switch to the root after a node-bound method is re-created tenant-wide), `…::a_silent_sign_in_ignores_a_reused_name`, `…::removing_a_node_method_revokes_its_grants`, `kn_identity::it::store::migration_records_existing_methods` | kn-identity DB tests |
| R35, C14 | `kn_identity::it::federation::node::a_link_at_another_node_refuses`, `…::adoption_only_at_the_same_node` | kn-identity DB tests |

## 7. Contracts touched

kn-protocol, in the implementation PR:

- `openapi/core/org-node-email-domains.yaml` (new): `/api/org-node-email-domains[/{id}]` and
  `/api/org-node-email-domain-checks[/{id}]`, `x-kn-tree: root-only`, `x-kn-agent` (reads
  `allow`, writes `plan`). Schemas `schemas/core/org-node-email-domain.v1.schema.json` and
  `org-node-email-domain-check.v1.schema.json`.
- `packages/core/collections/oidc-providers.json` and `auth-methods.json`: `orgNodeId`
  (`nodeField`, access attribute); `schemas/identity/oidc-provider-provisioning` v1.1: `ceiling`,
  and `emailDomains` refused on a node-bound provider.
- `schemas/internal/user-lookup.v1`: `orgNodePath` and `signInPolicy` on each assignment (R25).
- `schemas/internal/sign-in-data` v1.6 (v1.3 to v1.5 were taken by slices 08 and 10): `id` and
  `orgNodeId` on each method, `emailDomains` on a node-bound `oidc`, and discovery's
  `discoveryPath`, `homeRealmForm` and `homeRealm` (R20, R21, R25); `openapi/internal/identity-sign-in.yaml`
  gains the query parameters `discoveryNode` and `homeRealmDomain`.
- `schemas/internal/federated-user.v1`: the codes `PROVISIONING_DOMAIN_NOT_VERIFIED` and
  `PROVISIONING_CEILING`; the answer's assignment.
- `errors.yaml`: `OIDC_PROVIDER_CEILING_REQUIRED`, `OIDC_PROVIDER_PROFILE_ABOVE_CEILING`, and the
  field codes `methodNodeMismatch`, `signInMethodKind`, `signInMethodNotAbove`.
- `modules/kn-identity/package/platform/setting-definitions.json`: R24's two new keys, the
  `org-node` scope on the six password keys, and their `combine` member; the setting-definition
  schema gains `combine` (`intersect`, `union`, `any`, `max`, `min-nonzero`; 08 R21's resolver;
  §10 item 2).
- The `ui-messages` key `module.kn-identity.sign-in.home-realm-none` in kn-identity's package copy.
- The audit catalog: `org-node-email-domain.*`, the reasons `email-domain-not-verified`,
  `method-not-allowed`, `link-node-mismatch` and `method-removed`, and the new members of
  `federated-user.*` (R32).
- kn-identity migrations (no contract): `grant` and the session record gain `sign_in_method_id`
  and `sign_in_method_node` (R34); `federated_identity` gains `org_node_id` (R35).
- `openapi/identity/oidc.yaml` (kn-identity's page routes): `POST I/federation/discover` and
  `GET I/assignment-picker/other`, `x-kn-tree: public` as `I/federation/start` is.

kn-core's own package: `metadata/system/collections/org-node-email-domains.json` and
`org-node-email-domain-checks.json`, the quota settings of R8, and the setup views (a seeded
`ui-routes` `core.email-domains`, setup category `administration`, permission `MANAGE_USERS`,
built from the generated editor's blocks like `core.oidc-providers`; no new block).

## 8. Docs to update

In the implementation PR:

- `.github/security-paths.yaml` (spec p9/09), then `scripts/codeowners.py`. New entries:
  - `/kn-core/crates/core-tenancy/src/email_domains/`: the domain rule's data and the proof's
    second user.
  - `/kn-core/metadata/system/collections/org-node-email-domains.json` and
    `org-node-email-domain-checks.json`: who adds a domain that lets an IdP speak for its people.
  - `/kn-protocol/openapi/core/org-node-email-domains.yaml` and its schemas.
  - `/kn-protocol/schemas/internal/user-lookup.v1.schema.json` and the sign-in data schema: the
    policy and the domains kn-identity decides on.
  - `/kn-protocol/schemas/identity/oidc-provider-provisioning*.json`: the ceiling.
  - `/kn-protocol/modules/kn-identity/package/platform/setting-definitions.json`: the policy keys'
    scopes, write permission and `combine` carry R24 (a `user` scope would let a user switch off
    their node's MFA).
  - `/kn-protocol/packages/core/collections/oidc-providers.json` and `auth-methods.json`: the
    `orgNodeId` access attribute.
  - `/kn-protocol/schemas/internal/federated-user.v1.schema.json` and
    `/kn-protocol/openapi/internal/federated-users.yaml`: the node create and its refusals.
  - `/kn-protocol/openapi/identity/oidc.yaml`: the discovery and other-method routes.
  - `/kn-core/crates/core-tenancy/src/domains/`: the proof, if slice 10's PR has not listed it.
  - The settings resolver (`/kn-sdk-rust/crates/kn-settings/src/resolve.rs`, `model.rs`) and
    `/kn-core/crates/core-settings/src/internal.rs`, if slice 08's PR has not listed them: they
    combine the policy (R24).
  - Already listed: all of kn-identity; core's federation paths (`crates/kn-core/src/federation/`,
    `crates/core-metadata/src/oidc_providers.rs` and `oidc_providers/`,
    `crates/core-authz/src/internal/sign_in.rs`), `core-authz` (the ceiling function), the vault.
- kn-identity `.claude/docs/federation.md` (node-bound providers, the domain rule, discovery),
  `mfa.md` (node MFA), `passwords.md` (the combined policy), `oidc.md` (the method check, the
  other-method link), `pages.md` (`form#home-realm`); its `CLAUDE.md` package map.
- kn-core `CLAUDE.md` and `docs/schema.md`: `org_node_email_domain`; `docs/runbooks/custom-domains.md`
  gains the email-domain proof.
- [`../p5/06-oidc-federation.md`](../p5/06-oidc-federation.md), [`../p5/07-jit-provisioning.md`](../p5/07-jit-provisioning.md),
  [`../p5/04-password-policy.md`](../p5/04-password-policy.md), [`02-assignments-and-tokens.md`](02-assignments-and-tokens.md) R33,
  [`08-node-settings-and-branding.md`](08-node-settings-and-branding.md) R14 and §4,
  [`10-custom-domains.md`](10-custom-domains.md) §1 → The seam: a pointer to this spec.
- `acceptance/org-tree/README.md` and `.claude/docs/acceptance.md`.
- `inventory/features.yaml`: `identity.node-sso` turns green, with the tests above.
- [`README.md`](README.md): slice 09's row.
- This status line.

## 9. Reviewer bot

Security slice. The reviewer bot read this spec and its cases at `604bc095c` without the
extractor's reasoning (kn-dev#1047). It found 27 issues: 1 blocker, 8 major, 13 minor, 5 nits.
Every one is answered below; "fixed" names the rule or case that now holds the answer.

| # | Sev. | Finding | Disposition |
|---|---|---|---|
| 1 | blocker | Sessions and grants find their method again by name (`grant.sign_in_method`, `session.auth_method`), so a re-created method of the same name hands old sessions its node. | **Fixed: R34, C13.** The method's id and node are recorded at authentication, and R26 (b), R27 and R28 judge the recorded node. A missing id allows nothing. Deleting a node-bound method or provider revokes what it authenticated (`method-removed`). The migration fills existing rows. DB tests `a_reused_method_name_grants_nothing`, `a_silent_sign_in_ignores_a_reused_name`, `removing_a_node_method_revokes_its_grants`. |
| 2 | major | Links are keyed by `(issuer, subject)` and adopted by any new provider of the issuer; issuer uniqueness is unstated. | **Fixed: R35, C14; R12 states the issuer rule.** A link carries its provider's node and is used only at that node (`link-node-mismatch` otherwise). `issuer` stays unique per tenant, as p5/06 has it. One issuer for several nodes moves to §4. |
| 3 | major | p5/07's required `emailDomains` and `reapply` against the verified domains; the tests omit both. | **Fixed: R14.** `emailDomains` is refused on a node-bound provider (`notApplicable`), so the verified domains are the one list. `reapply` stays required. The cases send `reapply`, and n2 asserts the `emailDomains` refusal. |
| 4 | major | R18's `access_denied` contradicts R26 / 02 R33; the federated reason is unnamed; a link is written first. | **Fixed: R18, R32.** The sign-in fails on the generic page with `method-not-allowed`, before any link, provisioning or reapply write. `access_denied` is only for a person with no live assignment (R33). DB test `no_allowed_assignment_writes_no_link`. |
| 5 | major | R20 let the unsigned `kn_org_node` choose methods, against 08 R16, 08 Q3 and 10 C12. | **Fixed: R20, C6, the discovery-node term, §1.** Only the host node and R28's link (a live assignment of the request's user) choose the methods. The hint only brands, and 08 R16 stands. The case is now `the page offers a node-bound method only at a trusted node`, and the federation cases start with `idp_hint`. |
| 6 | major | Node MFA on non-interactive picks (link-code, direct login) is undefined. | **Fixed: R27.** These paths treat a due node MFA as p5/05's rule asking a second factor: the link-code is refused `mfa-required`, direct login refuses, and the default pick never binds without one. DB tests `node_mfa_refuses_a_link_code`, `direct_login_refuses_node_mfa`. |
| 7 | major | The R18 case checks only one disabled row. | **Fixed.** `a node-bound method binds only within its node` now checks the root, reseller and sibling rows, posts a disabled id (no code), and binds the customer. The new `a node-bound grant does not switch out of its subtree` switches to the root and a sibling (`insufficient_user_authentication`, nothing spent). |
| 8 | major | One run exceeds `quota.email-domain-adds-per-day` (20), with no headroom check. | **Fixed.** `checkEmailDomainHeadroom` (40) in both files' `beforeAll`; the README says to raise both tenant values for test stacks. |
| 9 | major | Security paths missing from §8, and `core-tenancy/src/domains/` wrongly called listed. | **Fixed: §8.** Added: the identity setting definitions, the two collection JSONs, `federated-user` schema and OpenAPI, `openapi/identity/oidc.yaml`, `core-tenancy/src/domains/`, and the settings resolver (each "if 08's or 10's PR has not"). §7 now names `oidc.yaml` rather than a nonexistent `pages` file. |
| 10 | minor | Nearest-first inheritance lets a child loosen its parent. | **Fixed: R24, R25, C15.** A definition member `combine` (`intersect`, `any`, `strictest`) combines along the path, honoured by 08 R21's resolver and preview. The n14 case checks that a department's `false` does not loosen its customer's MFA. |
| 11 | minor | The method check after password verification would be a lockout oracle. | **Fixed: R26.** The check runs on the lookup before verification, does equal work, is never counted, and answers the same page. DB test `a_method_refusal_is_a_wrong_password`. |
| 12 | minor | Wrong C9 citation; an offboarded customer's grants live on. | **Fixed: R6 cites C10 / Q3; R34 revokes on a node-bound method's or provider's delete.** §4 notes the exception. |
| 13 | minor | A `PATCH` of `orgNode` that breaks R23 is unstated. | **Fixed: R5, R23.** Refused, `signInMethodNotAbove` at `/data/relationships/orgNode`. A node move is still not refused. Tested in n11. |
| 14 | minor | The decommission order omits node-bound rows. | **Fixed: R7, R33.** Email domains, node values, node-bound methods, then providers, all before nodes. |
| 15 | minor | `history prune` keeps the tenant depth. | **Fixed: R29.** The prune keeps the largest depth of the tenant and every node, and a node value change enqueues it. |
| 16 | minor | A name collision with a config apply; the `auth-methods` guard ignores node values. | **Fixed: R12, R24.** A node-bound name is unique across node-bound and tenant-wide rows (`409 CONFLICT`). The `auth-methods` delete guard probes node values (`409 IN_USE`). DB tests in the map. |
| 17 | minor | `I/assignment-picker/other` is under-specified. | **Fixed: R28.** It needs a live assignment of the request's user (else the root), is browser-bound, and only sets the session aside. DB test `other_route_needs_a_live_assignment`. |
| 18 | minor | Discovery lists customers and IdPs; Q4 understates it. | **Fixed: R21, Q4 reframed.** On a customer's host only that customer's domains are discovered. Q4 now states the disclosure plainly (customer and issuer) and keeps the recommendation. **For Craig:** this reframing is the one §5 change after his standing approval. |
| 19 | minor | A node reapply writes the attributes of people who also work outside. | **Fixed: R17.** Attributes are written only when every live assignment lies in the subtree. DB test `node_reapply_skips_attributes_of_people_outside`. |
| 20 | minor | A link is written for a user with no assignment in the subtree. | **Fixed with 4: R18.** Nothing is written. |
| 21 | minor | Test helpers: `homeRealmForm`, `rowDisabled`, JIT clean-up, realm leak. | **Fixed.** `homeRealmForm` reads `form#home-realm` itself; `rowDisabled` asserts the row is there; the JIT case finds its user in `finally`; `Keycloak.realm` drops the realm when the client fails. |
| 22 | minor | Test map gaps. | **Fixed:** a lapsed or moved domain (DB), a pending `login_hint` (n10), `IN_USE` and the move (n11), the method's `orgNodeId` immutable (n1), a suspended node (DB), and R35 / R34 (DB). **Kept:** R24's unknown-method case asserts only `400`, because the settings write's reference code belongs to p2's settings service and is not named in a spec this slice can cite. |
| 23 | nit | gmail.com is not a public suffix. | **Fixed: R2.** The proof is what protects any other domain. |
| 24 | nit | Status line and Repos line. | **Fixed: header.** |
| 25 | nit | `orgNode` vs `orgNodeId`; R10's "no `IN_USE`". | **R10 fixed** ("no cross-tenant holder conflict"). **Naming kept:** `orgNode` matches 10's `org-node-domains`, a system collection; `orgNodeId` matches 08's setting values and the config types' id relationships. Each follows its neighbours. |
| 26 | nit | Notice copy, a long email, `prompt=none`. | **Fixed: R21, R22.** The `ui-messages` key `identity.sign-in.home-realm-none`; over 320 characters is a miss (tested in n9); `prompt=none` never redirects. |
| 27 | nit | `meta.reason` precedence. | **Fixed: R14.** The first of `not-listed`, `exceeds-permissions`, `exceeds-ceiling`. |

Unresolved: none. One note for Craig: Q4's reframing (finding 18).

## 10. Build notes

Design calls the implementation made where the rules above leave a choice. Each keeps the rule's
intent; none widens what a person or provider may do.

1. **Sign-in data v1.6.** §7 named v1.3, which slices 08 and 10 had used. The method's `id` is
   added beside `orgNodeId` so kn-identity can record it (R34).
2. **`combine` names its operator per type.** R24's `strictest` is not one operation: a length
   takes the larger, a maximum age the smaller non-zero, character classes the union, a check
   any `true`. The definition says which: `allowed-methods` `intersect`, `mfa.required` `any`,
   `min-length` and `history-depth` `max`, `max-age-days` `min-nonzero`,
   `required-character-classes` `union`, `dictionary-check` and `personal-data-check` `any`. A
   definition check refuses `combine` without the `org-node` scope, with a `profile` or `user`
   scope, or on a schema of another type (`core_settings::definitions::tests::combine_needs_the_node_scope_and_its_type`).
   kn-sdk-rust's `Definition` gains the field, so its next release is a minor bump. The
   effective-settings read and the preview fold the path (`internal_it::settings::combine_folds_the_path`).
3. **Discovery sends only the domain.** kn-identity cuts the typed email at its last `@` and asks
   core with `homeRealmDomain`; the address never leaves kn-identity (R21).
4. **R12's name rule runs as the defaults hook `node-bound-name`**, so a collision answers `409
   CONFLICT` before the field's `400` unique.
5. **A node reapply takes the users write's metadata guard before any row lock** (R17), as a
   create does, so the two never wait on each other in opposite order.
6. **R15: which email is judged.** An unlinked identity is judged on the ID token's verified
   email, right after the `email_verified` check and before the user lookup, so a JIT create, a
   `verified-email` link and the confirm page are refused before any write and the refusal names
   no user. A linked identity is judged on the user's current email. The confirm post and the MFA
   completion of a federated ticket judge again.
7. **R18 runs in two halves.** p5/07 C8 reapplies before the offer check, since the reapply may
   map the profile the method is offered to. The node half (the method's node on some live
   assignment's path) runs before the reapply, so a person no node allows is refused before any
   write; the whole check runs after it on the re-read assignments.
8. **R26: a refused password sign-in is a wrong password**: same page, equal work, not counted
   toward the lockout.
9. **R29: the history depth a node asks.** A set records the deepest node depth in
   `password_credential.node_history_depth` (kn-identity migration 0023), and the tenant's prune
   keeps that many, so kn-identity reads no node setting value outside a person's lookup.
10. **R34: a tenant-wide method records the tenant's id as its node.** A session from before the
    slice has no method id; it matches by name a tenant-wide method only. Migration 0023 fills
    every live grant's id by name; a grant whose name matches nothing keeps none and allows
    nothing.
11. **R35: a link's node is compared exactly** (`None` for a tenant-wide provider equals only
    `None`).
12. **A pending invitee's portal invite judges node-bound methods on the path** (with p9/07's
    follow-up, which landed beside this slice). Core's user lookup answers only an `ACTIVE` user,
    so kn-identity reads the invitee's assignments in its own transaction; it now reads each
    node's path there too (`core_identity_data::assignments::path_of`). The node's
    `allowedMethods` is not read on that path; it is judged when the activated user's code is
    issued (the pick, R26). Test `kn_identity::it::portal::a_portal_invite_judges_a_node_method_on_the_path`.
13. **Versions.** kn-identity 1.20.0 (its package's definitions and copy changed). kn-mcp 1.21.0:
    its agent grant reads the two email-domain collections (`agent.read`).
14. **R27 at the picker follows 02 R33.** Picking a row whose node needs a second factor the
    session lacks signs in again for that assignment, and the MFA step follows the password.
    No code is issued before the factor. The black-box case drives that sign-in
    (`acceptance/org-tree/README.md` → p9/09's first run).

> **Later:** p10/14 reuses p9/09's ceiling (R14) for a tenant-wide provider's placement by claim or email domain.
