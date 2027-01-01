# 2. Authorization and data protection

Read: origin/main of 2026-12-31. Nothing was built or run. Line counts are non-test / test, from a script that splits
`#[cfg(test)]` code. Paths are relative to the repo root. "Est." means an estimate, with its basis given.

**Answer to "could the security be simpler but still capable?"** Yes, in how it decides, not in what it protects. The
protections (tenant and node RLS, field security, two-sided delegation, fail closed) are mostly well placed. What is
heavy is around them: a policy engine that only looks up answers Rust already computed, a second copy of the same rule
that has drifted, a three-way cache protocol although every request already reads the authoritative version, and
one-off row rules per collection.

---

## A. The decision path of one request

`PATCH /{slug}/api/accounts/{id}` by a member, and `GET /{slug}/api/accounts`.

| # | Layer that can say no | Reads | Cached / invalidated |
|---|---|---|---|
| **Edge** | | | |
| 1 | framing, path hygiene, tenant or custom host, route match, CORS, body limit | route registry, tenant doc | registries over NATS |
| 2 | credential: JWT or PAT, audience, resource, revocation markers; 503 if the revocation view is stale | JWKS, revocation stream | in memory |
| 3 | credential kind limits (delegated, app, service, impersonation on ws/sse/module routes) | the token | none |
| 4 | principal live and assignment bound; node cutoff or suspension | core internal route | principal cache, `kn.inval.principal`, `kn.inval.org-node` |
| 5 | tree guard: may this binding call this operation (`x-kn-tree`) | `tree-operations.json` | compiled in |
| 6 | route check: platform Cedar set (5 rules) **and** tenant Cedar set (1 rule); both sides when delegated | two policy documents from core | two followers |
| 7 | rate limits, then forward with a signed `Kn-Assertion` | | |
| **Core** | | | |
| 8 | tree gate again; operation-plan consumption (agents) | the same table; plan rows | compiled in |
| 9 | assertion: signature, audience, method and URL, tenant | | |
| 10 | bundle at least as new as the durable head, else `503` | `authz_revision`, every request | per-tenant bundle, `authz-generations` |
| 11 | delegated, read-only and agent-tier refusals | code lists, generated tables | compiled in |
| 12 | transaction binding: **RLS** tenant, role, node | `SET LOCAL` | none |
| 13 | live principal and assignment; `treeScope` admission | rows, in the transaction | none |
| 14 | object decision: profile grants, catalog, owner rule (Cedar bundle; twice when delegated) | bundle | as 10 |
| 15 | row conditions: owner, personal, sharing, pending approver, participants, record-following, node admin | bundle and rows | none |
| 16 | reach predicate (same text as the RLS policy) | closure table, extra nodes | none |
| 17 | field security: filter, sort, aggregate, projection; on a write, each field sent | field table in the bundle | as 10 |
| **Write only, in the transaction** | | | |
| 18 | `CedarPermission` hook: same stamp, principal re-read, decision again, row in the owner's scope | locked rows | none |
| 19 | validation, lifecycle, seal rules, approval lock, quotas, hooks | metadata, rows | registries |
| 20 | frozen-node trigger, RLS `WITH CHECK`, database constraints | | |
| 21 | the answer goes through field security again | | |

(Order within 19 was not traced.) A list runs 1–17.

**Concepts an admin must understand: about 19.** Profile; system permissions (52 seeded); object grants (4 flags);
field visibility (3 levels); all-data permissions; user type; Guest profile; owner scope (field, scope, reads);
personal rows; report shares (3 grantee kinds, 2 levels); org node; assignment with its own profile; tree scope and
ancestor reads; extra nodes; assignable profiles; module consent; delegation grants; connected apps and PATs; agent
plans and approvals. Field protection, lifecycle and seal rules come on top.

**Concepts a developer touches.**
- *New route:* the OpenAPI operation, `x-kn-caller`, `x-kn-tree`, `x-kn-agent` (sometimes `x-kn-app-surface`,
  `x-kn-jsonapi`), `routes.json` (auth, permission, tags), router and snapshot, the authenticator call, a permission
  check in the handler, sometimes `PLAN_ROUTES` or `COMPUTE_ONLY`, and five or six regenerated files.
- *New system collection:* up to about 20 access keys (`kn-core/crates/core-model/src/spec.rs:1021-1180`), among them
  `readOnly`, `moduleWrite`, `writableBy`, `treeScope`, `treeReads`, `readPermission`, `writePermission`,
  `personalField`, `personalRead`, `nodeField`, `sharing`, `grants`, `readThrough`, `flowAccess`, `agent`. Some
  collections also need a name match in `core-authz`.

**Is Cedar + compiled SQL + RLS three encodings of one policy? No.** RLS encodes tenant and node. The bundle encodes
profile grants. The SQL conditions encode owner, sharing and reach. Only reach is encoded twice, deliberately (K1).
The real duplication is *within* the profile-grant layer (findings 1 and 2).

---

## B. Findings, by value

### 1. DELETE the second, drifted copy of the object rule (`access::allowed`)

**What.** "May this profile do this action on this collection" exists twice in production:
- `compiler::grants_action` (`core-authz/src/compiler.rs:415`), behind the bundle that decides requests;
- `access::load` + `access::allowed` (`core-authz/src/access.rs:203`, file 537 / 203), which re-reads the profile by
  SQL and re-evaluates.

The compiler's header says `access::allowed` "is solely the unit-test oracle". That is no longer true. Live callers:
the UI manifest (`api.rs:1339,1442`), safe mode (`safe_mode.rs:157,175`), config read, plan and export
(`config_api.rs:172`, `config_plan.rs:743`, `config_export.rs:398,492`), package apply (`package_apply.rs:572`), and
as a fallback `collections.rs:776,794` and `agent_views.rs:332`.

**They differ (VERIFIED by reading, not by a running test).**
- The bundle refuses writes to `writableBy` collections without an object grant (`compiler.rs`, `collection.writers`
  check). `access::allowed` has no such rule.
- The bundle removes absent-list access for portal users (`absent_only`) and has guest rules. `access::allowed` has
  neither.
- For a delegated caller the copy intersects *object rows* only, so a read that comes from `VIEW_ALL_DATA` is lost.
  Comments at `agent_views.rs:328-331` and `collections.rs:783-786` record this; those two places were patched to ask
  the bundle first. The manifest and safe mode were not.

I found no data leak: the record pipeline still decides real reads and writes through the bundle. The effect is a
manifest, plan or export that can disagree with what requests do.

**Target.** `authorization.allows(principal, collection, action)` and the bundle's field table, which already exist.
Keep `Crud`, `Action`, `Visibility`. Also delete the `authorization: None` wiring (`records::CollectionPermission`,
chosen at `kn-core/src/wiring.rs:~216`), a third path used only by test or framework wiring.

**Risk to capability.** None intended. Config plan evaluates inside a transaction that may have changed grants; check
whether it relies on reading uncommitted rows before switching it.
**Est.** −500 to −650 / −200, +50 (size of `access.rs` less its types, plus the fallback branches). **Effort** S–M.
**Risk** low–med. **Security path** yes. **Confidence** VERIFIED for the duplication and the textual differences.

### 2. DELETE Cedar from record and field decisions; keep the Rust that already decides

**What.** `Compiled::compile` runs plain Rust (`grants_action`, `absent_only`, `guest_grants`, `owner_exempt`,
`may_write`) for every profile × collection × action, writes the answers into Cedar entity attributes as string sets,
and generates constant policies that test `set.contains(resource)`. Cedar then looks up an answer Rust has computed.
- **Owner scope.** The partial-evaluation residual is only matched by policy id; the SQL condition is built from the
  typed rule (`read_scope::owner_condition`). The promised "policy to SQL" lowering is not used.
- **Fields.** `Compiled::field_allowed` (`compiler.rs:1169`) is called only from `field_access/tests.rs:348,353`.
  Production reads the Rust `FieldTable`, yet every bundle builds Cedar field entities.
- **Cost.** `specs/ops/request-latency.md` row F: Cedar entity validation was about 70 % of `/api/me/permissions`,
  which needed the `allowed_all` batch path.

**Who writes policies? Nobody.** They are all generated from profile tables, plus a 34-line platform file for the edge.
`core.authz.custom-rules` is unscheduled, and spec p2/14 excludes a policy API.

**Recorded reasons for Cedar** (ROADMAP.md:296, 341, 623, 674-677, 695), judged:

| Reason | Today |
|---|---|
| Replace Cerbos | done; any in-process decision does this |
| Partial evaluation to SQL | not used for SQL |
| Policy analysis (symcc, cvc5) | in no `Cargo.toml`; a finite table can be diffed exactly |
| WASM permission simulator | unbuilt; a pure Rust function also compiles to WASM |
| Custom ABAC rules | unbuilt; the formula language is the natural host, but its lowering to SQL is unverified |

**Target.** `decide(subject, collection, action) -> Decision` over the compiled profile table. `Decision`,
`OwnerCondition` and `Crud` exist. Unknown profile, collection or user type denies, as now.

**How to keep it safe.** Before deleting, run old and new side by side over the existing cross-product test
(`compiler.rs:1500`) extended with portal, guest, delegated, owner-scoped and `writableBy`, plus `acceptance/authz`.
**If tenant-authored policies are a firm near-term goal, keep Cedar for those only.**
**Est.** −900 to −1,200 / −400, +250 (schema, entity, policy and request code in `compiler.rs`, 1,427 / 812).
**Effort** M. **Risk** med. **Security path** yes. **Confidence** VERIFIED.

### 3. MERGE the three snapshot followers into one cache keyed by version

**What.** Core keeps one mutable bundle per tenant, guarded by epochs, watermarks, build and recovery tickets, partial
and complete publications, resync sweeps and retries (`snapshot.rs` 508 / 376; about 540 lines of `runtime.rs`,
~253-790). The edge has a second such machine (`kn-edge-core/src/tenant_policies.rs` 1,258 / 1,149) and a smaller third
(`authz.rs` 427 / 459). `authz_it/lifecycle_builds.rs` adds 1,391 test lines. Spec p2/14 carries about nine dated
amendments, all about convergence.

**Yet every authenticated request already reads the authoritative version.** `RecordGate::converged` →
`loader::head` (`records.rs:294-318`) and `caller.rs:229-248` read `authz_revision`, then wait for the in-memory copy
to catch up (up to 5 s), else `503`. A lost NATS connection closes every tenant (`snapshot.rs:133-135`), although the
database can still say whether the bundle is current.

**Target.** An immutable cache keyed `(tenant, revision)`. A request reads the head, takes exactly that bundle, and
builds it once (single flight) if absent. NATS only prewarms and tells open sockets to recheck. An entry cannot be
stale, so epochs, tickets, closing and resync have nothing to protect.

**Needs a decision.** CLAUDE.md rule 3 says caches change only in a `ConfigChanged` handler. Its aim is that no pod
serves stale configuration, which a versioned key meets more strongly. Amend the rule explicitly; do not work around it.

**Open points, to settle in the spec.**
- Everything in the bundle must move the revision. `compiler_input` (`core-events/src/authz.rs`) does not list
  `decision-tables`, yet decision-table data is attached at build (`runtime.rs:~703`). How that refreshes today was not
  traced.
- Realtime sockets hold a lease and still need the push.
- Request-side builds need a pool limit, and anonymous traffic must not trigger them.
- Unknown or unbuilt stays `503`, never allow and never `403`.

**Est.** core −700 to −900, +250; tests −1,200 or more. The edge part is counted in finding 4. **Effort** L.
**Risk** med–high. **Security path** yes. **Confidence** VERIFIED on the machinery and the per-request read; LIKELY on
the target.

### 4. DELETE the per-tenant Cedar document at the edge

**What.** Core generates one policy per tenant (`core-authz/src/tenant_edge.rs`, 180 / 275): holds `API_ACCESS`, and
holds the route's permission if it has one. The edge follows, validates and evaluates it. `tenant_policies.rs`
`decide` (~1044) already tests `API_ACCESS` in Rust first, and the edge's principal cache already holds the caller's
system permissions (`principal.rs:103`), with its own invalidation. The platform set is five fixed rules
(`kn-protocol/modules/kn-edge/package/route-policies.cedar`).

**Target.** One Rust function over the cached principal and the route: permission held, plus the admin, guest,
`session-only` and `credential-issuance` rules, each with a test. The document's other two facts, `guest.enabled` and
the module routes, stay as plain versioned data.

**Must be kept.**
- The edge check itself. Routes declare permissions in `routes.json`, and core comments rely on "the edge's
  `API_ACCESS`" (`records.rs:17`). I did not establish that core, notify and files each recheck it.
- "Confirm behind": a revoked permission must take effect as fast as today. The principal cache must meet that bound.
- Any package may ship a `route-policies.cedar` (`core-modules/src/package.rs:30`, `seed.rs:40`); only kn-edge does.
  That slot goes.

**Est.** edge −900 to −1,200 / −1,000, core −150 / −250, +200 (most of `tenant_policies.rs` and `authz.rs`, less the
data that stays). With finding 2, `cedar-policy` leaves the workspace: its other user is `kn-routes/src/policies.rs`,
the validator of this file. **Effort** M. **Risk** med. **Security path** yes. **Confidence** VERIFIED on the overlap;
LIKELY on the size.

### 5. EXTEND `sharing` into the one "whose row is it" model, before record shares are built

**What.** `ReadScope` is a good single choke point. The rules that feed it grew one at a time:

| Rule | Used by |
|---|---|
| `personalField` / `personalRead` | list views, menus, notification and setting rows; report runs and shares |
| `ownerField` / `ownerScope` / `ownerScopeReads` | user collections |
| `sharing` (366 / 55; generic, names no collection) | reports only |
| `readThrough` | list views, bulk jobs |
| record-following, in code by name | flow runs, `record-transitions`, `record-entries`, approvals |
| node admin, by name | users, org nodes, assignments |

**Target.**
- `sharing` becomes the one owner-and-grantee rule. A personal row is an owned row with no shares. List views gain real
  sharing at no extra engine. Groups become one more grantee kind.
- One declared "read as its record is read" rule replaces the name matches for the record-following collections. Extra
  narrowing, such as hiding runs whose trigger names a hidden field (`run_scope.rs`), stays as code.
- **CHANGE UNBUILT SPEC:** `core.authz.record-shares` and `core.authz.groups` have no phase. Direct them here now.

**Recorded reason against.** Spec p11/02 §0 and R8 kept sharing apart from `personalField`: personal rows have only two
states and are deleted with the user. Both are real, but they are an option on the rule (`onOwnerErased`) rather than a
second mechanism. `/api/me/*` routes stay as they are.

**Est.** −400 to −700, +300; the larger gain is the second sharing engine that is never written. **Effort** M–L.
**Risk** med (row visibility). **Security path** yes. **Confidence** VERIFIED on the inventory of rules; LIKELY on the
merge.

### 6. MERGE the operation tags into one tag with defaults

**What.** An operation carries up to four security tags (`x-kn-caller`, `x-kn-tree`, `x-kn-agent`,
`x-kn-app-surface`) plus `routes.json`. They correlate. `caller: platform` always means `tree: root-only`; public and
anonymous always mean `tree: public`; the lint enforces this by hand. Words overlap (`user`/`member`,
`anonymous`/`public`). Six scripts (1,706 lines) write separate generated tables. Two lists are still kept in code:
`agent_tier::PLAN_ROUTES` and `delegated::COMPUTE_ONLY` (13 routes).

**Target.** One `x-kn-access` object where the caller class sets defaults and only exceptions are written; one
generated `operations.json`; both code lists read from it. (`x-kn-access` already exists on 112 operations with a
meaning I did not check, so choose the name then.) Keep the tree and agent axes distinct inside the object: only about
68 of 438 operations are fully derivable from the caller class.

**Est.** scripts −500 to −700, +250; generated lines fall further but are not a real saving. **Effort** M.
**Risk** low–med. **Security path** yes: a default must never be wider than an explicit tag. **Confidence** VERIFIED
on counts; LIKELY on savings.

### 7. MERGE the delegation grant channels into one ceiling

**What.** A delegation profile grants through four channels: `permissions`, `delegatedUserCollections`,
`delegatedDirectActions`, `delegatedReadOnlySystem`, with separate readers (`held`, `holds`, `holds_for_read`,
`may_call_direct`; `delegated.rs` 288). The permission catalog adds its own flags (`serviceGrantable`,
`delegationGrantable`, `delegationReadable`, `setupGrade`, `platformOnly`). Separately, `Amr` has six values, while the
rules mostly ask one question: interactive session or not.

**Target.** A credential is *session or not*, an optional *ceiling* (one grant shape with a read/write qualifier and
"all user collections" as a selector), and labels for audit. Effective access stays caller ∩ ceiling. PATs, apps and
agents could share the shape.
**Est.** −150 to −300; the gain is concepts, not lines. **Effort** M. **Risk** med. **Security path** yes.
**Confidence** LIKELY; connected-app scopes (p5/08) were not read.

### 8. Split `core-authz` so security review covers security code

`core-authz` is about 41,100 / 5,900, and the whole crate is a security path. By file:

| Job | Non-test lines |
|---|---|
| Decisions: model, compiler, fields, caller, delegation | 4,974 |
| Bundle lifecycle | 3,000 |
| Row rules | 3,744 |
| Record gate | 2,543 |
| Write hooks on security rows; public media | 3,089 |
| Config plan, apply, export, audit, sandboxes, packages | 8,504 |
| UI metadata rules and view admission | 6,410 |
| Routes and admin APIs | 8,838 |

Move the last three groups to their own crates, which call the decision crate through its public API. The reviewed core
is then about 17,000 lines, and less after findings 1–3. This moves code; it deletes nothing. Some moved files
(sandboxes, PATs, sign-in, view admission) must stay listed as security paths by name.
**Effort** M. **Risk** low. **Confidence** VERIFIED on sizes; the dependency cuts were not checked.

### Small
Nothing in the trees I searched names `MANAGE_GROUPS` or `MANAGE_SHARING` outside the seed (a text search of
service, module and web code, tests excluded). An admin can grant permissions that do nothing. Remove them until
finding 5 uses them. LIKELY.

---

## C. KEEP APART

- **K1. RLS reach and the application reach predicate.** Spec p9/03 enforces reach twice on purpose. Both texts come
  from `kn-db/src/policy.rs`, so they cannot drift. This is the last line if a query forgets its scope.
- **K2. `tenant_isolation` and the node policies.** One permissive, one restrictive; different failures.
- **K3. Field security's closure** (`field_access.rs`): formulas, rollups, picklists, unique keys and hooks can reveal
  a hidden value. The complexity is essential, and it is already plain Rust tables.
- **K4. The access stage and the in-transaction write hook.** The second check closes the gap between decision and lock.
- **K5. Field security and field protection.** Who may see a value, against encryption at rest. The vault uses
  `core-protection`; it does not copy it.
- **K6. The tree gate at both edge and core.** Both read one generated table.
- **K7. Two-sided delegation.** An agent never exceeds its user or its own grant.
- **K8. Sharing and org reach.** Who, against where. p10/10's extra nodes already join the existing reach condition.
- **K9. `503` for "not ready" and `403` for "no".**

## D. Must not be weakened

1. Tenant and node RLS, `TenantTx` and `NodeBinding`; no transaction without a node.
2. Field security on every read path, including filter, sort, aggregate, search, export, realtime and the write's own
   answer. `ReadScope` keeps its single constructor.
3. Fail closed: unknown profile, collection, user type or version denies or answers `503`.
4. The in-transaction recheck and the live principal read.
5. Session-only rules for credentials; platform admin only from a root binding, never from a profile row.
6. Revocation at least as fast as now.

## E. Options

**Conservative: findings 1, 2, 4, 6, and the small one.** Same concepts for admins, same cache protocol in core, same
enforcement points. Order: 1 first (it fixes a real inconsistency and leaves one rule to replace), then 2 behind a
side-by-side test, then 4, then 6. Est. −2,900 to −3,900 non-test before about 750 added, and roughly −1,850 test lines.

**Bolder: add 3, 5, 7, 8.** One versioned cache, one ownership and sharing model, one credential ceiling, a smaller
reviewed crate. Est. a further −1,250 to −1,900 non-test before about 550 added for 3 and 5 (7's additions were not
estimated), and −1,200 or more test lines.

**Recommendation: the conservative set now, then 3 as its own slice, then 5 and 7 before record shares, groups, data
masking or the permission simulator are built.** Finding 3 has the most operational value, because it removes the
"NATS is down, so every tenant is 503" failure in core, but also the most risk. It is easier once the bundle is a plain
Rust table and the edge no longer follows a second document. Do 8 whenever no large authz PR is open.

**Decisions for the owner:** are tenant-written policies a near-term goal (if so, finding 2 changes); amend rule 3 for
versioned caches (finding 3); may list views become shareable (finding 5).

## F. Where the complexity is justified

Most of section A is different questions, not repeats: who you are, which credential, which node, which collection,
which rows, which fields, and whether the record allows it now. About 19 admin concepts is high, but owner scope,
sharing and the org tree answer needs the product keeps. The cheap reduction is vocabulary (findings 5 and 7), not
fewer checks.

## G. Not looked at

- kn-identity; kn-notify's and kn-files' own permission checks; permission use in the UI.
- Connected-app scope enforcement (p5/08).
- Read only in part or by status line: p2/29-security, p2/47, p6/15 and the public media code, p10/08, p10/15, p10/18,
  p9/05 to p9/14, and p10/10 beyond its rules on reach.
- core-query's SQL lowering of conditions; the order of lifecycle, seal and approval checks.
- `RecordGate::begin_write` (`records.rs:610-836`) and kn-db's `security.rs` (985) were skimmed. They may simplify
  after finding 3; I make no claim.
- No test, build or measurement was run. The differences in finding 1 come from reading both functions.
