# P2.25 — Owner scope, caller context, guest access

> **Status:** ✅ Built (2026-11-07; the rows that were open closed with spec p2/18). Owner scope, caller context, and
> the guest code in kn-core and kn-edge are merged with their native tests. The `core.api` route is `guest`
> (`kn-core/metadata/system/routes.json`, kn-core#136), kn-edge's `GuestLedger` enforces C23's two guest budgets
> (`kn-edge-core` `guest.rs`, kn-core `admission/it.rs`), and the black-box guest cases pass: the Phase 2 gate passed on both
> topologies (2026-11-11, `reports/p2-parity.md`: `core.authz.guest-access` 25, `core.authz.owner-scope` 17,
> `core.authz.caller-context` 5, all green).
> **Security slice:** kn-core `crates/core-authz/**`, kn-edge admission, kn-protocol authorization
> contracts, kn-sdk-rust `kn-routes`. The Phase 2 merge exception does not waive spec review.
> **Repos:** kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev · **Extractor:** spec session
> 2026-11-06 · **Implementer:** must be a different session.
> **Reference:** `kelta-io/kelta` at `2fe937b2c8a1649e5d80c64e7c352473b20c64f9` (the checkout read;
> slices 14 and 24 cite `2b75fbd`; `CallerContext`, `TenantScopePolicy`, `OwnerScopeGuardHook`,
> `CollectionOwnershipValidationHook`, `GuestProfileController` and `RouteAuthorizationFilter` do
> not differ on the points used here). Kelta Next read at kn-core `479a88f`, kn-edge `3613015`,
> kn-sdk-rust `946226d`, kn-protocol `16ebb01`.

Paths: `W/` = `kelta-worker/src/main/java/io/kelta/worker/`, `G/` =
`kelta-gateway/src/main/java/io/kelta/gateway/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `ACC/` = retired
`kn-acceptance/authz/tests/`.

## 1. Scope

Inventory rows: `core.authz.owner-scope`, `core.authz.caller-context`, `core.authz.guest-access`.

Three jobs. **Owner scope:** on a collection marked owner-scoped, a member sees and changes only
the rows they own. **Caller context:** every decision knows whether the caller is an internal
member, a portal member or a service principal, and a PAT acts as its owner. **Guest access:**
an anonymous visitor can read public data and submit public forms where the tenant has granted
that, and nowhere else.

The slice extends `read_scope`, the compiled tenant bundle, the write pipeline's locked-record
check and the edge's admission. It adds the built-in profiles `Portal User` and `Guest`
(spec p2/04 R2). It adds `acceptance/authz/` owner-scope, caller and guest cases.

Out of scope: portal sign-in, invites and self-signup (Phase 5; design call 8's portal caller is an
admin-minted PAT); field security (24); shares and groups (`later`; 14's seams stay); public shell
pages and anonymous UI metadata (33); public media (`kn-files`); rate limits (18).

### Production usage (read 2026-11-06, aggregates only)

These numbers set the design and contain no tenant data.

| Fact | Count |
|---|---|
| Collections with an owner scope | 8, all `ALL`; 0 `PORTAL`; 0 with a LOOKUP owner (all `createdBy`) |
| Of those, `ownerScopeReads` false | 3 |
| Portal users | 85 |
| Tenants with a `Guest` profile | 3, each holding `API_ACCESS` and nothing else |
| Guest object grants | 5, all on data collections: 2 create-only (scope `NONE`), 2 read + create and 1 read (scope `ALL`, `ownerScopeReads` false) |
| Guest grants with edit or delete | 0 |

So guest **create** is a real job (public forms), and guest edit and delete are not. Every guest
read sits on a collection whose reads are open, so no live use depends on the reference's shared
nil-id guest rows.

### Assumptions about slice 24

Craig decided 24's Q1–Q3 on 2026-11-06: atomic refusal, restrictions bind a platform admin's
ordinary record session, every supplied system-maintained value is refused. 24 is closed
(`24-field-security-contract.md`). This spec depends on it only at these points. If one changes, this spec changes.

- **A1.** 24 owns the field half of `ReadScope`; 25 adds only rows. They compose by intersection.
- **A2.** A `HIDDEN` owner field still scopes rows and is still not served, filterable or sortable. The
  owner predicate is a named exception to 24 R14 and N18: `CedarPermission`'s `reads()` does not list
  the owner field, because the hook's only output is "mine or missing", no value, and the field is
  platform-chosen, not caller-supplied. Listing it would close every write for a scoped caller with
  the field hidden, their own rows included. 24's reads table gains this row (§ 8), with an N18 fixture.
- **A3.** 24's write-only response rule holds: a caller who may create but not read gets `201`
  with type and id only. A guest create depends on it (R24).
- **A4.** The order on a write is 24 §7's, with row scope added: the name pass, before any record is
  read (`403`, the same for a foreign, a missing and an existing record, 24 A10); then the locked row
  scope (`404`); `If-Match`; `screen`; stage 5b's `OWNER_*`. 24's step 4 refuses a required field the
  caller may not write; an owner stage 5b stamps under `Owned` is exempt from it.
- **A5.** Field grants on `Guest` and `Portal User` compile like any profile's.

## 2. Behavior to keep

### Owner scope

| # | Rule | Reference |
|---|---|---|
| R1 | A collection is owner-scoped when `ownerScope` is `PORTAL` or `ALL` and `ownerField` is set. `NONE` or no field means not scoped. `ownerScopeReads` defaults to true. | `RC/model/CollectionDefinition.java:217-219`; V206 |
| R2 | Scope `PORTAL` scopes `PORTAL` callers only. Scope `ALL` scopes `PORTAL` callers always, and any other caller for an action unless their profile holds a catalog permission with that action in `dataActions` (seeded: `VIEW_ALL_DATA` read; `MODIFY_ALL_DATA` create, edit, delete). | `RC/context/CallerContext.java:72-81`; `ACC/owner-scope.spec.ts:122-145` |
| R3 | A scoped reader lists, gets, includes and aggregates only rows they own. Totals and aggregates count only those rows, computed in SQL before paging. | `RC/storage/TenantScopePolicy.java:159-180`; `ACC/owner-scope.spec.ts:93` |
| R4 | `ownerScopeReads` false keeps reads open to everyone the object grant admits; writes stay scoped. | `ACC/owner-scope.spec.ts:166` |
| R5 | A row outside the caller's scope answers exactly as a missing row: `404 NOT_FOUND`, same detail, for get, update and delete. This holds with a stale or matching `If-Match`: the scope check runs first, so `412`/`409 STALE_WRITE` is no oracle. | `ACC/owner-scope.spec.ts:101-104`; `W/listener/OwnerScopeGuardHook.java:119-122,143-147`; C4 |
| R6 | `VIEW_ALL_DATA` alone reads every row and still gets `404` writing another's row. | `ACC/owner-scope.spec.ts:122` |
| R7 | A row with a null owner is outside every scoped caller's scope, for read and write. | `OwnerScopeGuardHookTest.unownedUpdateIsNotFound` |
| R8 | A scoped creator owns what they create. With a `LOOKUP` owner the platform stamps the caller when it is omitted; a different supplied value answers `400 OWNER_MISMATCH` and writes nothing. The stamp lands before validation, so a required owner field is satisfied. | `W/listener/OwnerScopeGuardHook.java:102-107`; C5 |
| R9 | A scoped caller cannot change or clear a `LOOKUP` owner: a different value, null included, answers `400 OWNER_IMMUTABLE`. Sending the same value is allowed. A `createdBy` owner never changes: `screen` drops a supplied audit value (24 §7). | `OwnerScopeGuardHook.java:123-129`; C6 |
| R10 | An unscoped caller may reassign a `LOOKUP` owner through the ordinary field write, subject to field security. A `createdBy` owner never changes. | `DefaultQueryEngine.java:360-363` |
| R11 | Validation: a scope other than `NONE` needs `ownerField` to be `createdBy` or an active, non-audit `LOOKUP` to `users` of that collection (so not `updatedBy`, which every write would change), else `400 INVALID_OWNER_FIELD`. An unknown scope is `400 INVALID_OWNER_SCOPE`. At collection create only `createdBy` passes, since no other field exists yet. An owner on a `config`-kind collection is refused, by the hook and at package load, as is a `LOOKUP` owner that is server-only, `secret`, encrypted or many-valued, which could never match. | `W/listener/CollectionOwnershipValidationHook.java:88-131`; `ACC/owner-scope.spec.ts:205` |
| R12 | Turning a scope on applies to existing rows; turning it off opens them. A change reaches every replica under 14's revision rules, within its settle budget, with no restart or re-login. | `CollectionLifecycleManager.java:657-660`; p2/14 R5 |

### Caller context

| # | Rule | Reference |
|---|---|---|
| R13 | The caller type is the principal's `userType`, one of `INTERNAL`, `PORTAL`, `SERVICE`. It comes from the user row named by the assertion's `sub`, whatever credential the edge verified. | `RC/context/CallerContext.java`; p1/06 C22, C24 |
| R14 | A PAT acts as its owner: same user, profile and type. A `PORTAL` owner's PAT is scoped and refused `/api/admin/**` like the owner's own session. | `PortalPatCallerTypeScenarioTest`; p2/01 R13 |
| R15 | A `PORTAL` caller gets `403` on `/api/admin/**` before any permission check, even with the permission. | `G/authz/RouteAuthorizationFilter.java:286-292`; p1/10 R9; `ACC/portal-users.spec.ts:62` |
| R16 | A `PORTAL` caller's global data permissions never exempt them from an owner scope. | `RC/context/CallerContext.java:72-81`, `W/filter/CallerContextFilter.java:114-116` |
| R17 | The built-in `Portal User` profile holds `API_ACCESS` and no collection, system collections included, until one is granted (C20). | V167:10-46; `ACC/portal-users.spec.ts:81` |
| R18 | A `SERVICE` principal is decided like an `INTERNAL` one with its own profile. It cannot be made through the API and holds no PAT (existing guards). | `core-identity-data/src/users.rs:33`; p1/06 R21 |

### Guest access

| # | Rule | Reference |
|---|---|---|
| R19 | A request with no `Authorization` header to a guest-enabled tenant is admitted with exactly the `Guest` profile's grants. A tenant without guest grants answers `401 UNAUTHORIZED`, `Missing Authorization header`. | `G/auth/JwtAuthenticationFilter.java:207-243`; `ACC/guest-access.spec.ts:73` |
| R20 | A bad, expired, revoked or non-Bearer credential answers `401` and never falls back to guest. | `JwtAuthenticationFilter.java:117-125`; p1/10 Modes |
| R21 | The tenant comes from the URL only. `X-Tenant-*` headers select nothing. | `ACC/guest-access.spec.ts:80`; p1/10 |
| R22 | A guest reads a granted collection through list, get, `include`, sparse fieldsets and aggregate, under field grants. | `ACC/guest-access.spec.ts:96` |
| R23 | A guest reaches no system collection, no `/api/admin/**`, no `/api/me`, no settings. | `ACC/guest-access.spec.ts:96-112`; C10, C11 |
| R24 | A guest with `canCreate` creates a record (a public form). `createdBy` is null. Without `canRead` the answer is `201` with type and id only (A3), computed fields included. | production usage above; `anonymous-access.md:58-74` |
| R25 | Changing the Guest grants reaches anonymous callers on every replica within the settle budget, with no restart. | `G/cache/GatewayCacheManager.java:113-116` (today up to 20 minutes; C14) |

### Every path

| # | Rule | Reference |
|---|---|---|
| R26 | Owner and guest rules cover every read path built so far: list, get, the re-read after a write, each `include` level, to-many `include`, relationship linkage, aggregate, realtime subscribe, resync and delivery. | spec p2 README → Every read path; p2/03 → item 6 |
| R27 | An `include` of a row outside scope leaves the row out; the primary's own linkage value stays, as for a denied target (p2/14). | `CerbosRecordAuthorizationAdvice.java:442`; retired `included-resources.spec.ts` |
| R28 | A realtime subscriber gets a change only when `core_query::eval` on the event's images says the row is in scope; undecidable means re-read, and a delete is never delivered on doubt. | `core-realtime/src/check.rs`; p2/02; C13 |
| R29 | One tenant's owner rules and guest grants never affect another's, for the same name or id. | p2/14 R6 |

## 3. Deliberate changes

| # | Change | Visible? | Why |
|---|---|---|---|
| C1 | **Owner scope is a compiled policy, lowered by policy id.** See Design → Owner template. | no | Row rules join the one Cedar decision. Replaces a hook plus a storage policy that can disagree. |
| C2 | **No user-type claim in the assertion.** README row 25 said "through the assertion". Core already reads `user_type` from the row `sub` names, in the request's own transaction, and it is immutable. A claim would add a second, stale-able source and change a closed schema. | no | One source of truth; a PAT and a JWT cannot disagree. Also closes the reference's "portal PAT reads `INTERNAL` on a public path". |
| C3 | **No unbound caller.** The reference never scopes a request with no bound caller. Here a request is a `User`, a `Guest` or refused; only the typed `Actor::Platform` skips scoping, and no request can produce one. | yes | Closes the raw-JDBC, bulk-job and connected-app findings by construction: `ReadScope` has one maker. |
| C4 | Scope is checked on the **locked** record, before `If-Match`. Today's `UPDATE`/`DELETE` SQL has no owner predicate and the hook is the only guard. | yes (`404` not `412`) | No stale-write oracle; no read-then-write race. |
| C5 | The owner stamp precedes validation. | yes | Reference gap: a member omitting a required `LOOKUP` owner gets `400`. |
| C6 | Clearing the owner is refused like changing it. | yes | Reference gap: null skips the check, so a member can orphan a row. |
| C7 | The exemption is read from the catalog's `dataActions`, not two hard-coded names. | no with the seed | p2/14 C3; rule 1. |
| C8 | An unknown `userType` denies. The reference parses it as `INTERNAL`. | no | Fail closed. |
| C9 | **A guest is never scoped-in.** On a collection with `ownerScopeReads` true a guest reads nothing, under `PORTAL` as under `ALL`; on `ownerScopeReads` false reads follow the grant. The reference gives all guests one nil id under `ALL`, so they read each other's submissions, and leaves them unscoped under `PORTAL`. | yes | A guest owns nothing. No production grant relies on either behavior (§ 1). |
| C10 | **Guest grants reach data collections only.** Step 3 of p2/14's decision (an absent permission list allows) does not apply to a guest. The grant validator refuses a `Guest` object grant on a system collection, and the compiler ignores one. | yes | Without this, anonymous callers would read every system collection with no list. |
| C11 | **A guest gets `401` for everything outside its grants**, including an unknown collection, a read-only one and every signed-in route, with the edge's exact `Missing Authorization header` body. Design → Guest answers has the full order. The reference answers `403` naming the collection. | yes | `401` means "sign in"; `403` versus `404` would let anyone enumerate collection names on a guest-enabled tenant. |
| C12 | **`Guest` is a built-in profile, on in no tenant by default.** It has fixed `API_ACCESS` and no object grants. A tenant opens to guests only with both an object grant, which a tenant admin may make, and the two daily budgets, which take a platform admin (Budget). It cannot hold another system permission (p2/04's built-in guard: API writes of a built-in's system grants are `403`). The reference looks up a tenant-made profile by name and grants it anything. | yes | No enable flag; no anonymous `CUSTOMIZE_APPLICATION`; `API_ACCESS` off is replaced by "no grants". |
| C13 | A realtime change on a scoped row sends nothing to a subscriber out of scope. The reference drops `data` but leaks collection and id. | yes | R28. |
| C14 | Guest grants travel with the tenant bundle: no separate 10-minute caches, no `/internal/.../guest-profile` call. | yes (faster) | Rule 3. |
| C15 | Guest cannot hold `canEdit` or `canDelete`. Refused by the grant validator, ignored by the compiler. | yes | Q1. A guest has no identity to own a row with, and production has 0 such grants. |
| C16 | An owner-scoped delete cannot cascade through rows outside the caller's scope: it is refused whole. See Design → Cascades. | yes | p2/14: a granted parent does not authorize an independently gated child write. |
| C17 | A collection with an invalid owner configuration denies everyone but `Actor::Platform`, and package install or apply refuses it. The reference logs and leaves the collection unscoped. | yes | Fail closed (reference gap g). |
| C18 | `ownerScope` is the exact enum, not upper-cased on write. | yes | One spelling in the config tree. |
| C19 | Any change that would make the owner field invalid under R11 (delete, deactivate, retype, retarget, protect) is refused while it is one, by a hook on `fields`. | yes | Reference gap c. |
| C20 | **A `PORTAL` caller gets no absent-list access and no config write.** (`/api/ui/manifest` stays slice 33's, and serves no record.) p2/14's step 3 (an absent list allows) does not apply to one, and one forbid refuses it `create`, `edit` and `delete` on every `kind: config` collection, whatever it holds. Without this, a portal PAT reads `collections`, `fields`, `profiles`, `components`, `permissions` and the UI collections, since only `users` sets a read list (`core-model/src/kernel.rs:136,215`). A positive object grant still applies. | yes | R17. A portal client's metadata needs are slice 33's and Phase 5's. |
| C21 | A write's response never shows a row the caller may not read. A caller who may write a row outside their **read** scope gets what 24 R11 gives a write-only caller (type, id, `links.self`, `Location`), and no `ETag`, which encodes `updatedAt`. | yes | R26. `MODIFY_ALL_DATA` without `VIEW_ALL_DATA` could otherwise read any row with `PATCH {}`. |
| C22 | A guest may not supply an owner, or a `LOOKUP` or `MASTER_DETAIL` value in a collection it cannot read. | yes | A create-only form must not plant rows in a member's scope, or probe ids in ungranted collections. See Design → Create. |
| C23 | **Guest traffic has its own budget** and never spends the tenant's. See Design → Guest answers. | yes | An anonymous flood must not lock members out. |
| C24 | A `MASTER_DETAIL` parent or `required` `LOOKUP` target on an **owner-scoped** collection must be in the writer's edit scope, on create and on an update that changes it, or the write answers as for a missing target. See Design → Create. | yes | Otherwise any member could hang a row on another's and, through C16, make that row undeletable. |
| C25 | A guest sees no user id and no unreadable collection: the compiler marks `createdBy`, `updatedBy` and every reference into a collection Guest cannot read, `users` included, as `HIDDEN` for `Guest`, so they are not served, filterable, sortable or groupable, and a resource omits to-many relationships into such collections. | yes | Anonymous reads must not expose member ids, or child collection names through `links.related` (`core-metadata/src/resource.rs:36-64`). R27's kept linkage applies to signed-in callers. |
| C26 | A cascade clears only references still pointing into the deleted set, for every caller, and a narrowed caller's clear of a `required` `LOOKUP` is refused with the root-only `403`. An all-`All` caller keeps the validator's field error on a `required` `LOOKUP`. | yes | Today the clear writes `null` blindly, and p1/08 Q12 says the clear skips the validator while the built clear runs it. Built code wins; § 8 corrects p1/08. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Share widening of owner scope | Shares are `later`; 14 reserves the seam. The owner forbid is where a share would add `unless`. | README → Not in Phase 2 |
| `/api/me` for an anonymous caller | No client needs it; slice 33 can add a public manifest. `/api/me` stays `401`. | `ACC/guest-access.spec.ts:114` is the only consumer |
| `GET /internal/tenants/{id}/guest-profile` | The bundle carries it (C14). | `core.authz.guest-access` owns only this endpoint |
| Portal invite, passwordless login, self-signup, seat-limit `429` | Phase 5. `quota.max-portal-users` stays. | p1/06 → Phase 5 |
| `X-User-*`, `X-Cerbos-Scope` headers, `CALLER_UNRESOLVED` | Assertion and principal replace them. | p1/06 C22 |
| Unauthenticated `/api/ui-*`, `/api/oidc-providers`, `/api/pages/{slug}/render` | Public UI metadata is slice 33's. Today's anonymous `ui-pages` also looks draft-readable, which is not a job. | `application.yml:213-230`; `PageRenderService.java:68-85` |
| Connected-app and `run_as_user_id` binding | Phase 4. `SERVICE` is reserved until then. | `core-identity-data/src/users.rs:33`; reference `V220` |
| Owner-scoped system collections through the API | No Next system collection sets `owner`. A package `OwnerSpec` on a `kind: data` system collection compiles the same way; on `config` it is refused (R11), so `Op::Revert` never meets a scope. | `model/spec.rs:401` |

## Design

### Caller and principal

`RecordCaller` becomes `User(Principal)`, `Guest` or `Anonymous`. `identify` maps a `tid`-only
assertion to `Guest` on a record route when the tenant's bundle has a usable, enabled Guest entry;
otherwise to `Anonymous`. Both take the preflight (Guest answers), so no subject-less request reaches
`begin_write`; `Anonymous` is refused there, every time. A new `Actor::Guest` joins `Actor`, and it is
not `Platform`. `stamp` gives `None`, `is_api_caller` is true, and `change_source` gives `API`.

`CedarPermission` and `CollectionPermission` start with `let Actor::User {..} = context.actor else {
return Ok(()) }` (`core-authz/src/records.rs:564,606`), so a guest write would pass unjudged. Both
gain an `Actor::Guest` arm that decides through the guest request below; a nested or hook write
under a guest gets the same answer as the top-level one. `CollectionPermission` denies a guest on
every system collection. The gate gives a guest typed evidence with the tenant and the bundle
version, from the same private constructor. `UserAuthorization::user()` returns a `Uuid` today and
the trait lives in core-metadata, which cannot name `Principal`, so it returns a new core-metadata enum
`AuthSubject { User(Uuid), Guest }`. `is_api_caller` and `authorization_converging`
(`core-authz/src/records.rs:418-420`) match `Guest` too.

`UserType` is a closed enum parsed from the row; a value outside it refuses the principal (C8).

The Cedar record schema gains:

- on `User`, `callerType: String`, set per request from the principal;
- a principal type `Guest { tenant, profile }`, one per tenant, named by the bundle;
- on `Profile`, `ownerExemptCreate`, `ownerExemptRead`, `ownerExemptEdit`, `ownerExemptDelete`: `Bool`,
  computed by the compiler from the catalog's `dataActions` (C7), and `absentRead`, `absentCreate`, `absentEdit`,
  `absentDelete`: the collection-id sets that step 3 of p2/14 alone grants;
- on each `c_<hex>`, an optional `owner: User`, and `config: Bool`.

The four `record-<action>` permits (`principal: All` today) read `principal.platformAdmin`, which
`Guest` has not, so adding `Guest` to `appliesTo` as they stand fails strict validation and closes
every tenant's bundle. They become `principal is User`, and their grant becomes
`contains(granted) || (principal.callerType != "PORTAL" && contains(absent)) || (platformAdmin &&
contains(admin))` (C20). Two new permits, `guest-read` and `guest-create`, are `principal is Guest`
with the tenant binding and `contains(granted)`; the compiler fills the Guest profile's `granted`
sets by the Guest decision below, so no other attribute applies. One forbid per write action,
`portal-no-config-<action>`, is `principal is User` with `principal.callerType == "PORTAL" &&
resource.config` (C20).

`Compiled::request` takes a `Subject`, `User(&Principal)` or `Guest`. A `User` whose `profile_id` is
the tenant's Guest profile id is refused like an unknown profile: users are not compiled, so this is
what stops a `Guest` assignment that arrived by a package or a converter. A `Guest` subject needs
the bundle's Guest entry and nothing else.

No user is added to the compiled input. `user_type` is a request fact and immutable (p1/06 R16),
so it needs no invalidation.

**Compiler input.** `Input` adds per collection `ownerField`, `ownerScope`, `ownerScopeReads` and
`kind` (`CollectionAccess` has no kind today), and the tenant's Guest profile id. `loader.rs`, the fingerprint and the served-registry pin all carry
them. `UserCollection::spec` stops writing `owner: None` (`core-storage/src/definition.rs:206`), so
stored values reach the spec. The implementer proves a collection write that changes only these
three columns bumps `authz_revision` in its transaction (`crates/core-metadata/src/pipeline.rs:938-948`), with
Pipeline, SQL and outbox tests, as 24 requires for its input.

### Owner template

For each owner-scoped collection `C` and each action the scope covers (`read` only when
`ownerScopeReads`; `edit`, `delete` always), the compiler emits one `forbid`. It is built with
`Policy::from_json(Some(PolicyId::new("owner:<collection uuid>:<action>")), …)`, like the record
permits: an `@id` annotation does not set a `PolicyId`.

```cedar
forbid (principal is User, action == Action::"read", resource is c_<hex>)
when { <scoped> }
unless { resource has owner && resource.owner == principal };
```

`<scoped>` is `principal.callerType == "PORTAL"` under `PORTAL`, and
`principal.callerType == "PORTAL" || !principal.profile.ownerExemptRead` under `ALL` (R2, R16). C9
is a second forbid, `guest:<uuid>:read`, `principal is Guest`, with no condition: a guest has no
owner branch.

**Pending approvers (spec p3/11 C14).** The `read` forbid also admits a record for which the
principal is a pending approver. It is a typed `core_query::Condition::PendingApprover`, which the
read scope ORs with the owner condition on a user's read (`core_authz::approvals::pending_approver`,
never read from the residual): `sql::build` lowers it to one `EXISTS` correlated on the tenant,
this collection's name, the row's id, a `PENDING` request and a `PENDING` assignment of the caller;
in memory it is decided only from a loaded pending set, which no path loads yet, so `eval` answers
it undecidable and realtime re-reads (spec p3/11 B8). `edit` and `delete` are unchanged, and the
guest forbid has no such branch.

**One decision for all four actions.** `decision` returns `Deny`, `All` or `Conditions` for `read`,
`edit` and `delete`, and `Deny` or `All` for `create`, which no owner forbid covers. `All` on `create`
carries a `CreateScope`: `Owned` when the collection is owner-scoped and the caller is scoped for
`create` per R2 (always for `PORTAL`, else without `ownerExemptCreate`), otherwise `Free`. `cedar_access`,
`CedarPermission` and `permissions()` all use it. Concrete `allowed` no longer decides a user
request: on a collection entity with no `owner` it answers deny for an owner-scoped member
(run on `cedar-policy` 4.14.0).

It evaluates partially, with `owner` set by `RestrictedExpression::new_unknown`. Omitting the
attribute gives a concrete deny, not a residual. The result maps as follows, in order:

1. `response.decision()` is `Deny`, or any policy errored: `Deny`.
2. `decision()` is `Allow`, with no nontrivial residual: `All`.
3. `decision()` is `None`, `definitely_satisfied()` holds this action's `record-<action>` or
   `guest-<action>` permit, and the nontrivial residuals' `PolicyId`s are exactly this collection and
   action's `owner:` id: `Conditions`, built as `Condition::Compare { field: ownerField, op: Eq,
   value: <principal id> }` from the snapshot's typed `OwnerRule`, never by reading the residual.
4. Anything else: `Refused`, so denied and diagnosed.

Order matters: with no grant, the run gives `decision()` `Some(Deny)` with the owner forbid still a
nontrivial residual. Today's `read_allowed` tests residuals first, so a rule reading only residuals
would admit that caller. The decision is checked first here.

This is the "smallest sound seam" p2/14 asked for: no Cedar-to-SQL parser, and a new policy shape
cannot silently become a predicate. A null owner matches neither form (R7). No sentinel user id
stands for "nobody" (agent guide pitfall). An owner column is a `uuid`; a scoped caller always has
one, since `Guest` never reaches this path.

The differential test decides: for each principal kind, **grant state**, action, scope and row, the
lowered `Condition` evaluated with `eval::matches` equals the concrete Cedar decision with the owner
set.

`/api/me/permissions` reports `true` for an action whose decision is `All` or `Conditions`: the
caller may do it on some rows, which is what the shell's buttons need, and p2/14 R4 stays true for
the collection. A row's own answer comes from the request.

**Writes.** `access()` today returns a scope "the write ignores". For `Update` and `Delete` it now
returns the conditions for that action. One function, `in_scope(stored, conditions)`, has two
callers:

- **The early check.** `engine.update` and `engine.delete` take the conditions as a new argument. On
  update it is the first check in the closure `update_if` runs on the locked record, ahead of
  `match_etag`; that closure runs before `Pipeline::screen` (`pipeline.rs:705-709`). `engine.delete`
  has its own `store::find` and runs it right there, before `match_etag` and `cascade::run`
  (`core-query/src/engine.rs:771`), then again as `delete_if`'s first check. Otherwise a foreign row
  answers `412` on a stale `If-Match`, or `409 CASCADE_TOO_LARGE` with `meta.counts`
  (`core-api/src/error.rs:422`).
- **The hook.** `CedarPermission::check` takes its `stored` argument (`_stored` today) and enforces
  the same conditions. It is the guard: writes that reach `Pipeline` directly, as `cascade::run`
  does, pass through it.

False or undecidable is `EngineError` not-found with the body a missing id gets. `Op::Revert` is
config-only and R11 refuses an owner on a config collection.

**Create.** 24's per-collection `WriteAdmission` gains an `owner` member, defined in core-metadata and set
by the access stage: `CreateScope`, and whether `edit` is narrowed. `define.rs` and settings writes use
`closed_route` or their own entries and never meet it. An `Actor::User` write on an owner-scoped
collection with no entry is denied. A new stage, 5b, sits after stage 5 and before coerce. When
create is `Owned`, with a `LOOKUP` owner, an omitted value is set to the caller, and a different value is `400
OWNER_MISMATCH` on the field's pointer. With a `createdBy` owner there is nothing to do: stage 9
stamps it. Update has the same stage: `OWNER_IMMUTABLE`, for a caller with narrowed `edit`. Trusted
actors skip the stage.

C24 runs in `CedarPermission`, in core-authz, not in stage 5b: core-metadata cannot name anything of
core-query or core-authz, and the hook has the body and the transaction. For each `MASTER_DETAIL` or
`required` `LOOKUP` value the write sets or changes (an unchanged value skips this), it takes the
decision for `edit` on the target collection. `All` passes. `Conditions` tests the target row. `Deny`
refuses on an owner-scoped target and passes on any other, so a read-only reader can still comment
under a shared parent. A guest counts as outside every owner-scoped target. A refusal has the body a
missing target gets, including the `reference` detail and `meta.field`, `meta.targetCollection`, and
`meta.value` from the same validator (p1/03 R16). The detail and `meta.value` echo the caller's wire
id using the resolved collection's prefix table (p10/09 R14). It returns alone, which tells a foreign
parent from a missing one only to a caller who also sends another invalid field: `LOOKUP` existence
is already an accepted disclosure.

A guest create stamps nothing. An owner `LOOKUP` targets `users`, so it is `HIDDEN` for Guest (C25) and
the name pass decides first: a supplied owner answers as an unknown name, so an anonymous caller cannot
tell which field is the owner (C22). `OWNER_MISMATCH` stays a backstop that a guest never reaches. An
unsent required field without a default that Guest may not write, an owner included, answers `400 VALIDATION_FAILED` with no
pointer, in place of 24 §7 step 4's `403`, so such a collection takes no guest create. A supplied
`createdBy` is dropped, as for anyone (24 §7). A guest's
`LOOKUP` or `MASTER_DETAIL` value in a collection it may not read, once C25 makes it hidden, answers
as an unknown name; a backstop refuses it with one body, naming no
collection, before any query of that target, so `400` versus `201` probes nothing. An FK failure from
`write_error` answers a guest with that same body.

**Hidden owner.** Per A2 the condition may use a field the caller cannot see. The predicate is not
caller-supplied, so 24's R5 refusal does not apply to it. It adds nothing to the response.

### Cascades

A record delete collects its `MASTER_DETAIL` set first (`core-query/src/cascade.rs`). core-authz
depends on core-query, so the decision comes in as a trait: core-query defines `CascadeAuthority`,
core-authz implements it, and `main()` wires it. An `Engine` without one denies `Actor::User`. After `cascade::run` locks the set and before it
writes, it asks the authority about every collection in the plan: a row to delete must be in the
caller's delete scope, on a collection they hold `delete` on. If any is not, the whole delete answers
`403 FORBIDDEN`, detail `Insufficient permissions for delete on <root collection>`, with no id or count
of the children. This covers a child collection with no grant at all, which today answers `403`
naming the child. An unnarrowed caller holding every delete grant is unchanged.

`CASCADE_TOO_LARGE` carries `meta.counts` only when the authority says the caller's `delete` decision
is `All` on every collection counted. Anyone else gets a bare `409`, so a member cannot count rows
they cannot see under their own record.

A foreign child can still exist: one written by an unscoped caller, or an owner-scoped child under an
unscoped parent. Such a refusal needs an unscoped caller to resolve it, and it tells the owner a child
exists: accepted. A child inserted after `collect` by another transaction goes through the database's
`ON DELETE` backstop, outside the authority: accepted, since the writer held that parent lawfully.

`LOOKUP`s cleared on surviving rows stay ordinary `pipeline.update` writes under 24's `with_cascade`,
as `Actor::User`, so stamps, events and versions are unchanged. 24 exempts exactly the references the
plan clears from the field screen; this slice exempts the same references from the row condition and
stage 5b, and only when the stored value still points into the deleted set. So that a value re-pointed
before the lock survives, for every caller, `cascade::run` re-reads each cleared reference under the lock
and drops the entries that no longer point into the set (`sql::lock` returns ids only; today
`cascade.rs:170-177` writes `null` blindly). The hook gets the deleted set from `with_cascade`. The object `edit` grant stays (24 N9, p2/14: a granted parent does not
authorize a child write).

The authority is asked about the cleared set too, before any write, and after the re-read above, so
it judges only the entries still pointing into the set: a value re-pointed before the lock asks for
nothing. Without `edit` on a survivor's collection, the delete is refused whole, with the same
root-only `403`, naming no child. A narrowed caller clearing a `required` `LOOKUP` gets that same
refusal. A caller whose decision is `All` on every collection in the plan keeps today's answer for
that case, the validator's field error (C26), unless that field is restricted for the caller: then
24's backstop turns the error into its uniform `403` with no pointer, and this spec does not override it. C24 stops the required case being planted on an owner-scoped row. An optional
`LOOKUP` planted in a collection the owner cannot edit still blocks the delete until an unscoped caller
clears it: accepted, as today.

### Metadata

`collections.ownerField` is **not** an `x-kn-ref`, unlike p2/08's slice-25 note: G1 looks the key up at
the validator stage, and audit field rows are written after the collection, so `createdBy` would be
refused in the one request where it is the only valid value. A validator hook on `collections` covers
R11, accepting `createdBy` by name and checking any other value against the field rows. A hook on
`fields` covers C19: delete, `active` false and a type change. Package install, plan and apply run
the same hook, which needs no row for `createdBy` (`UserCollection::spec` filters audit fields out),
so a bad value fails the apply (C17). A stored row can still be invalid. `resolve` fails on a bad
owner today (`core-model/src/registry.rs:1131-1139`), and the loader then refuses the whole tenant, so
`UserCollection::spec` flags it instead of failing, and the loader records a closure for that
collection: an unconditional `forbid` for every action, with a bounded `authz.error`. The rest of the
tenant keeps working.

### Built-in profiles

`metadata/system/records/profiles.json` adds `Portal User` and `Guest`, with `API_ACCESS` in the
system grants. `load-core-metadata-package` gives each tenant both rows and bumps its revision. The
tenant's Guest profile is the row with `isSystem` true and that name, which `UNIQUE (tenant_id, name)`
makes one. A tenant row of either name with `isSystem` false fails the load with a named error, on
staging too; the Phase 7 converter maps a tenant's `Guest` onto the built-in row.
p2/04's built-in guard then protects name, description, system grants and delete with no new code.

New hooks:

- `users.profileId` refuses `Guest`: `400 VALIDATION_FAILED`. It is not a profile a person holds.
- `profile-object-permissions` refuses on `Guest`: a system-collection target, `canEdit` or
  `canDelete` true (C10, C15), `400 VALIDATION_FAILED` on the attribute.

The compiler always treats `createdBy` and `updatedBy` as `HIDDEN` for `Guest` (C25).

A bad row can arrive by a path that skips the hook. The compiler ignores a forbidden `Guest` grant
when it fills the Guest sets. A `User` holding the `Guest` profile is refused in `Compiled::request`
(Caller and principal).

Guest decision, in order, replacing p2/14's list for a `Guest` principal:

1. A read-only collection forbids writes.
2. A system collection denies.
3. A positive object grant allows that action, for `read` and `create` only.
4. Otherwise deny. No catalog `dataActions`, no absent-list rule.
5. C9's forbid on reads.

### Edge admission

`kn-routes::Auth` gains `Guest`, written `"guest"`:

| `auth` | No `Authorization` header | `Authorization` header present |
|---|---|---|
| `guest` | Guest admission (below). | As `required`. A bad credential is `401`, never guest. |

Only `core.api` (`/{slug}/api/**`) takes the mode. The route validator requires `tenant: true`, and
refuses `guest` on a route tagged `admin`, on `base: issuer`, on a `ws` route, and on any route of a
package other than core's, so a module cannot open itself to anonymous callers. `core.api.admin`
stays `required`. The `core.api` row changes to `guest` only once 18's budgets exist (§ 8): that row
is the switch, so no guest request of any kind ships first.

Guest admission, with no credential on a `guest` route:

1. Read the tenant's snapshot. If it is closed for any reason, a disconnected transport included, and
   the last known `guest.enabled` was true, answer `503 SERVICE_UNAVAILABLE`, `Retry-After: 1`, at
   once. With no last known value, or false, answer `401`: `core.api` is global, and a tenant with no
   guests must keep its `401` (R19). Do **not** take p2/14's refresh wait: an unauthenticated flood
   must not hold connections open.
2. If the snapshot's `guest.enabled` is false, answer `401`. **Do not confirm against
   `authz-head`.** That call exists so a deny is not stale; it costs core up to ten calls a second
   per tenant per replica, and anonymous callers could drive it on every tenant. A guest grant may
   take the settle budget to appear (R25), and `401` is the safe direction.
3. Build the route request with the fixed `User` entity id `guest` (never a UUID, so it matches no
   user), `userType: "GUEST"`, `context.amr: "none"`, `platformAdmin: false` and the Guest profile's
   permissions from the snapshot. The platform and tenant sets must both allow. A deny is `401`.
4. Forward with today's `tid`-only assertion.

`guest.enabled` is true when `Guest` holds at least one positive `canRead` or `canCreate` on a data
collection: the grant fact only, since this document is a pure function of the compiler input and
no settings reach it. The budgets are checked per request (Budget). Core computes it into the tenant policy document, with the Guest profile id.
`route-policies.cedar` adds `guest-not-admin`, the same shape as `portal-not-admin`, as a second
line of defense.

**Core is the decider.** Admission only filters. A `tid`-only assertion on a record route is
decided from Core's own bundle, so an edge bug cannot widen a guest.

**Revocation.** 24 P5 adds the head read and wait to `RecordGate::identify`; it skips a subject-less
identity, which must not open a transaction or wait before preflight. A guest request reads the head
inside the request's own tenant transaction, after preflight. Above the installed generation, Core
closes the bundle to that minimum and answers `503 DATABASE_BUSY`, `Retry-After: 1`, at once, for the
same flood reason as the edge. A guest create also takes 24's P6 write fence, and a fence refusal is
the same immediate `503`, with no retry. So a request served after a revoke's commit is decided on it,
on every replica, not only when the broadcast arrives; a read already past the head overlapped the
revoke (24 P5). The record route's 5 s retry loop does not apply to a guest.

`Authenticator::signed_in` answers `401` to a `tid`-only assertion (spec p1/06), but with
`Authentication required` (`core-api/src/error.rs:43`). A `Refusal::NoCredential` gives it the edge's
body. `POST /api/formula-checks` does not use `signed_in`: it calls `gate.identify` and answers `403`
naming `CUSTOMIZE_APPLICATION` (`core-api/src/formula_checks.rs:167-175`), and it changes to the same
`401`. A test walks kn-core's route table with a `tid`-only assertion and compares status and body
with the edge's, excepting only the two `/api/tenants` views and a record route inside a grant. A new
route is covered when it joins that table.

`/{collection}/_history`, `_history`, `_history/{version}`, `_diff` and `_revert` answer `401` to a guest on every collection
(slice 30).

### Guest answers

A subject-less request meets these in order. Nothing below step 3 runs for a refused request.

| # | Where | Check | Answer |
|---|---|---|---|
| 1 | Edge | Admission, then budgets, in that order: a tenant with no guests pays no ledger call (C23) | `401`, `503`, `429` |
| 2 | Core | Negotiation and unadmitted parameters, as for anyone: they name no collection | `400`, `406`, `415` |
| 3 | Core | **Preflight**, before `begin_write` or any transaction, keyed on `Op`: with a Guest entry, the collection is known from the bundle alone, the full Guest decision allows this action (C9 and read-only included), and it is not a `_history`-family op. | else the `401` of C11. A closed Core bundle answers `503`, `Retry-After: 1`, at once when the last known `guest.enabled` was true |
| 4 | Core | Head above the installed bundle (Revocation) | `503` |
| 5 | Core | Inside the grant | the ordinary `200`, `201`, `400`, `404`, `409` (unique, Q2), `413` |

Preflight matters: `attempt` calls `begin_write` before `admit` (`core-api/src/records.rs:619-627`), and
a write to `collections`, `fields` and the like takes the tenant's exclusive security lock there, so
an anonymous flood would pin the pool and block real metadata writers. No guest refusal opens a
transaction. It also replaces `admit_collection`'s `404` and `403 READ_ONLY_COLLECTION`
(`records.rs:513-519`) and the `identity.user` branch for a guest.

Core's `401` must be byte-identical to the edge's apart from `requestId` and `path`, and identical for
a known ungranted collection, an unknown one, a read-only one and a denied action.

Inside a grant, any name the guest may not read or write answers as an unknown field does, not with
24's `403`: in `filter`, `sort`, `fields`, `include`, aggregate `groupBy` and metrics, and a write
body, for hidden, computed and system-maintained names alike. Audit names keep 24's silent drop in a write
body. For a guest, step 3 reports every sent name outside the writable set, unknown ones included, in one
sorted `unknownAttribute` list, as 24 does for a caller without READ, so a second, unknown name beside a
candidate cannot split hidden from absent. Reads get the same single pass: for a guest, 24 §7's read
step 3 tests every name sent in `filter`, `sort`, `fields[...]`, `include`, `groupBy` and metrics against
the guest's readable set, so hidden and absent are one class, and it answers `400 INVALID_QUERY`, one
error per offending parameter, `source.parameter`, sorted, with one detail that does not depend on why
the name failed. A guest never meets 24's read `403`, and `fields[...]` does not intersect for it. Step 4,
the grammar, runs only when every sent name is readable, so a value's typing cannot show a hidden field's
type. So an anonymous caller cannot learn field names. Router fallbacks (`404`, `405`) have no gate and
answer as for anyone: they show the route table, which is public.

The post-write read accepts only `403` as "no read" (`records.rs:694`), and a guest's denial is `401`,
which today would roll a create back. It matches a typed denial instead of a status, so a public
form with a formula field commits and answers type and id. The same read runs whenever the read
scope is narrowed, not only for computed fields: outside it, the answer is type and id (C21).

Record answers already carry `Cache-Control: no-store` (`core-api/src/records.rs:242`), so no shared
cache keeps a guest row past a revoke.

**Budget (C23).** kn-edge counts and enforces, in 18's admission and its ledger; `usage.rs` is advisory
today. 18's defaults stay: unlimited, nothing seeded, and every finite path needs `kn rate-admission
install`. So guests are off until the budgets exist. **The edge decides per request, after
`guest.enabled`, from 18's strict settings view: either daily setting effectively `null` answers
`401`, and unknown answers 18's `503`.** So a grant alone stays at `401`, setting the budgets opens the
tenant whichever came first, and clearing one closes guests at once rather than removing the limit.

| Setting | Scope | Default | Meaning |
|---|---|---|---|
| `quota.guest-api-calls-per-day` | tenant, protected/admin | `null` | debited at admission per admitted guest request; those requests do not count toward `quota.api-calls-per-day` |
| `quota.guest-records-per-day` | tenant, protected/admin | `null` | debited at admission per guest **create attempt**, so a failed attempt spends it |
| `quota.guest-max-concurrent` | tenant, per process, protected/admin | `4` | in-flight guest requests, counted in memory in the edge and again in Core |

All three are protected, as `quota.api-calls-per-day` is, and kn-core owns the definitions: guest calls sit
outside that limit, so a tenant admin must not be able to raise anonymous throughput past it. Opening a
tenant to guests therefore takes a platform admin's budget.

18 debits before forwarding and has no response-time write, so all debits are at admission, inside its
two RPCs, after the snapshot's `guest.enabled` check. Past a budget or the edge's cap the answer is
`429`.
18's preauth IP rules run earlier, as 18 says, where an operator has configured them; its `[]` default
means none.

Core's `tenancy.request-concurrency` counts any request with a tenant (`kn-core/src/concurrency.rs:97-135`),
so guests would spend members' slots: a `tid`-only request on a `guest` route, matched with `kn-routes`
against core's package since the assertion carries no route, uses the separate
`quota.guest-max-concurrent` counter instead, and past it answers the existing `503
TENANT_CONCURRENCY_LIMIT`, since Core has no `429`. That bounds slow reads and the pool, which a rate
alone does not. The shell's anonymous boot call, `GET /{slug}/api/tenants`, and the rest of the tenant view
(routes `core.api.tenants` and `core.api.tenants.one`, both `optional`) keep their existing counter, so guests cannot stop members' page loads.

A flood spends guests' budgets, not the tenant's. 18's own overload answer, `503
RATE_LIMIT_UNAVAILABLE`, is shared with members; that part is 18's. Guest creates still count toward
stored-record limits, since the rows are real. Over days bounded guest creates can fill such a limit
and refuse members: accepted, and the tenant's answer is to revoke the grant. § 8 lists what 18 must add.

### Accepted disclosures

- **Uniqueness.** A unique constraint is global to the collection, so a scoped caller can learn that
  a value exists. The error names only the caller's value, never another row's id. For an anonymous
  caller see Q2.
- **Reference targets.** A signed-in caller's `LOOKUP` write accepts a target outside their read
  scope; linking grants no read, and the id must already be known. A guest's does not (C22).
- **Own or not.** With `ownerScopeReads` false and the owner `HIDDEN`, a scoped caller reads a row, and
  `200` versus `404` on a write says whether they own it (A2).
- **Audit times.** A guest reading a granted collection sees `createdAt` and `updatedAt` unless a field
  grant hides them.
- **Timing.** A `404` for a row outside scope and for a missing row take the same statements, but no
  constant-time claim is made.

Rollups (27) are computed by the platform over all children, so a rollup can summarize rows a scoped
reader cannot see. 27's spec must say whether a rollup on an owner-scoped child is allowed.

## 5. Resolved decisions

Craig accepted every recommendation on 2026-11-06.

**Q1. Guest edit and delete.** Decided: read and create only (C15). The reference lets a guest hold
them, production has 0 such grants, and a guest has no identity, so any visitor could change any row
the grant covers. A public edit flow can come as a Phase 3 flow with its own token.

**Q2. Unique fields on a public form.** Decided: keep the ordinary answer, bounded by guest budgets,
with a warning in the grant screen's help text. So a guest create on a collection with a unique field
tells any visitor whether a value exists, for example an email already registered. Refusing a
`canCreate` grant would break forms that want one entry per email; hiding the conflict would answer
`201` for a row not written.

**Design calls.** Craig also accepted C2 (no user-type claim in the assertion), C20 (no absent-list
access for a `PORTAL` caller) and C23 (a separate guest budget). C9 and C11 follow from a guest owning
nothing.

## 6. Test map

Black-box cases are drafts, tagged by `forSlice('p2/25')`; no run is claimed. Portal callers use an
admin-minted PAT (design call 8).

| Rules | Test | Where |
|---|---|---|
| R1, R3 | `owner-scope.spec.ts › a member lists only their own rows and the total counts only those` | acceptance/authz |
| R5 | `› another member's row answers as a missing row on get, update and delete`; `› a stale If-Match on another member's row is 404, not a conflict` | acceptance/authz |
| R2, R6 | `› VIEW_ALL_DATA reads every row but writes only its own`; `› MODIFY_ALL_DATA writes every row` | acceptance/authz |
| R4 | `› with reads open, members list every row and change only their own` | acceptance/authz |
| R7 | `› a row with no owner is outside every scoped caller's scope` | acceptance/authz |
| R8, R9, R10, C5, C6 | `› a LOOKUP owner: the creator is stamped, a different owner is refused, a change or clear is refused, an admin reassigns` | acceptance/authz |
| R11, C18, C19 | `› an owner field must be createdBy or a LOOKUP to users`; `› an owner field cannot be deleted` | acceptance/authz |
| R12 | `› turning a scope on narrows an existing token at once` | acceptance/authz |
| R3, R26, R27 | `› include and aggregate see only the caller's rows` | acceptance/authz |
| R13–R16 | `caller-context.spec.ts › a portal PAT is scoped under PORTAL and an internal member is not`; `› a portal caller with VIEW_ALL_DATA stays scoped`; `› a portal PAT is refused admin routes` | acceptance/authz |
| R17, C20 | `› Portal User holds API access and no collection`; `› a portal PAT reads no system collection` | acceptance/authz |
| R11 | `owner-scope.spec.ts › a collection can be created owner-scoped in one request`; `› an owner field cannot be retyped or deactivated` | acceptance/authz |
| C24 | `› a child cannot be hung on a foreign parent`; `hooks::target_decision_table`: `All`, `Conditions`, `Deny` on scoped and unscoped targets, `required` `LOOKUP`, guest, unchanged value | acceptance/authz; unit |
| R19, C12 | `guest-access.spec.ts › a tenant with no guest grant answers 401 to an anonymous caller`; `› a guest gets exactly the Guest grants` | acceptance/authz |
| R20 | `› a bad credential never falls back to guest` | acceptance/authz |
| R21 | `› a tenant header selects nothing` | acceptance/authz |
| R22, C9 | `› a guest reads a granted collection`; `› a guest reads nothing on an owner-scoped collection unless reads are open` | acceptance/authz |
| R23, C10, C11 | `› every refusal is the same 401`; `› Guest cannot be granted a system collection` | acceptance/authz |
| R24, C15 | `› a guest creates through a create-only grant and sees only type and id`; `› a public form with a computed field commits`; `› Guest cannot be granted edit or delete` | acceptance/authz |
| C22 | `› a guest cannot name an owner`; `› a guest cannot reference a collection it cannot read` | acceptance/authz |
| C22 | `guest::a_hidden_required_field_is_400_with_no_pointer`; `::a_hidden_required_field_with_a_default_takes_the_create` | kn-core integration |
| C11 | `› a read-only collection answers the same 401`; `› a hidden field looks like an unknown one`, also beside a second, unknown name; `› an unwritable name in a guest write looks unknown`, also beside a second, unknown name | acceptance/authz |
| C11 | `guest::read_names_are_one_pass`: `filter`, `sort`, `fields`, `include`, `groupBy`, a metric; a hidden and an absent name alone and together give one body; a mistyped value on a hidden name gives that same body | kn-core integration |
| C25 | `› a guest sees no audit user id`; `› a guest cannot group by or filter a user reference` | acceptance/authz |
| R22 | `› a guest include stops at what Guest may read` | acceptance/authz |
| C11 | `guest::refusal_opens_no_transaction`: a guest and an `Anonymous` POST to every `compiler_input` collection take no lock and answer the edge's body, also with Core's bundle closed; `::preflight_keys_on_op` | kn-core integration |
| A4 | `pipeline::name_pass_then_scope_then_if_match_then_owner`: a hidden name is `403` on foreign and missing alike, then `404`, then `412`, then `OWNER_*`; a required `READ_ONLY` `LOOKUP` owner is stamped | kn-core integration |
| A2 | `hooks::hidden_owner_writes_own_row`: `reads()` omits the owner field, N18's fixture | kn-core integration |
| R25 | `guest::fenced_create_is_503_at_once`; `::identify_opens_no_transaction_for_no_subject` | kn-core integration |
| R27 | `include::foreign_target_keeps_linkage_value` | kn-core integration |
| 30 | guest `401` on `_history`, `_diff`, `_revert`: acceptance `record-history.spec.ts › a guest gets 401 on history` | acceptance/authz |
| C21, R26 | `owner-scope.spec.ts › a write outside the read scope answers type and id` | acceptance/authz |
| R10 | `› a read-only owner field refuses reassignment` | acceptance/authz |
| R25 | `› revoking the last guest grant closes the tenant to anonymous callers` | acceptance/authz |
| C12 | `› Guest is not a profile a user can hold`; `› the Guest profile's system grants cannot change` | acceptance/authz |
| C1 | `core-authz` `owner_lowering_equals_concrete_decision`: every principal kind × grant state × action × scope × owner state × row, condition versus Cedar | unit |
| C1, R8 | `decision` differential covers `create`: `CreateScope` against R2 for each caller type | unit |
| C20 | `compiler::portal_write_on_config_is_forbidden`, with `CUSTOMIZE_APPLICATION` and a positive grant | unit |
| C1 | `› a residual with any other policy id is refused`; `› no grant with an owner residual denies`; `› a nonconstant policy cannot yield an all-row scope`; `› the policy id is the PolicyId` | unit |
| C1, R4 of p2/14 | `permissions::scoped_action_reports_true`, for read, edit and delete | unit |
| C3 | `read_scope_is_made_only_by_the_access_stage` stays; `actor::guest_is_an_api_caller`; `actor::guest_change_source_is_api`; `hooks::guest_actor_is_judged` for both hooks, on a nested write | unit |
| Schema | `compiler::guest_schema_validates_strictly`: a bundle with `Guest` compiles, and the record permits apply to `User` only | unit |
| C7 | `compiler::exemption_follows_data_actions`: a catalog entry naming `read` exempts; `VIEW_ALL_DATA` with `dataActions` emptied does not | unit |
| C2 | `principal::user_type_comes_from_the_row`: a PAT and a JWT for one user give one type, and an `iss`-valid assertion has no such claim to read | kn-core integration |
| C12 | `compiler::user_on_guest_profile_is_refused`, the row written directly | kn-core integration |
| C4 | `pipeline::scope_runs_before_if_match`; `engine::foreign_delete_is_404_before_if_match_and_cascade`, with a subtree over `cascade_max`; two-transaction race: an owner change commits while an update waits on the row lock, and the waiter re-checks | kn-core integration |
| C8 | `principal::unknown_user_type_refuses`, with the CHECK dropped as `authz_it/pats.rs` does; same for `SERVICE` (R18) | kn-core integration |
| C16 | `cascade::narrowed_delete_with_a_foreign_child_is_refused_whole`; `::a_child_without_a_delete_grant_is_refused_whole`; `::a_foreign_survivor_has_its_lookup_cleared`, also with that field `READ_ONLY` and `HIDDEN`; `::only_references_still_pointing_at_the_set_are_cleared`; `::a_survivor_without_edit_refuses_root_only`; `::a_narrowed_required_lookup_refuses_root_only`; `::an_all_all_caller_keeps_the_field_error`, and with the field restricted, 24's backstop `403`; `::a_repointed_reference_asks_the_authority_nothing`; `::an_own_row_over_the_cap_has_no_counts_when_narrowed` | kn-core integration |
| R11, R9 | `› updatedBy cannot be an owner field`, in `an owner field must be…` | acceptance/authz |
| C17 | `compiler::invalid_owner_config_closes_only_that_collection`, through `spec`, `resolve` and the loader; apply refuses it | unit, kn-core integration |
| R12 | owner-column-only write bumps revision and outbox atomically; rollback changes neither | kn-core integration |
| R20, R23, C11 | route-table walk with a `tid`-only assertion, comparing status and body (Design → Edge admission), formula checks included | kn-core integration |
| R25 | `guest::head_above_bundle_is_503_at_once`, with no wait | kn-core integration |
| C23 | `guest::budget_spent_is_429_and_members_are_unaffected`; `::guests_do_not_count_toward_api_calls`; `::no_guests_no_ledger_call`; `::concurrency_cap_is_429`; `::a_failed_create_spends_the_record_budget`; `::a_grant_with_null_budgets_stays_401`; `::budgets_then_grant_and_grant_then_budgets_both_open`; `::clearing_a_budget_closes_guests_at_once`; `::unknown_budget_is_503`; core `::guests_use_their_own_concurrency_counter`; `::both_tenant_routes_keep_their_counter`; `::a_tenant_admin_cannot_write_a_guest_budget` | kn-edge, with 18; kn-core |
| R28, C13 | `realtime::owner_scope_on_images`: enter, leave, foreign, undecidable delete; a scope turned on under a live socket | kn-core integration |
| R19, R25 | edge `guest::closed_snapshot_after_enabled_is_503_with_no_wait`; `::closed_snapshot_with_no_guests_is_401`; `::disabled_is_401_with_no_head_call`; `::route_validator_refuses_guest_on_admin_issuer_ws_module_and_tenantless_routes`; `::bad_credential_on_guest_route_is_401`; `::guest_not_admin_refuses_an_admin_route`; `::old_policy_document_without_guest_loads` | kn-edge unit |
| R29 | two tenants, same collection name, one guest-enabled | kn-core integration |

## 7. Contracts touched

Contract-first PR in kn-protocol, then kn-sdk-rust, before service code:

- `schemas/internal/edge-route.v1`: `auth` gains `guest`.
- `schemas/internal/tenant-edge-route-policies.v1`: `guest: { enabled, profileId }`, optional, default
  disabled. `TenantPolicyDoc` denies unknown fields and a failed reload closes the tenant, so the edge
  deploys first, then core sends it; it becomes required in a later release.
- `cedar/record.cedarschema`: `callerType`, `Guest`, optional `owner`, `config`, the `Profile` exempt
  and absent attributes, `Guest` in `appliesTo`.
- `cedar/edge-route.cedarschema` and the `kn-routes` copy: `userType` value `GUEST`, `amr` value
  `none`.
- `settings`: `quota.guest-api-calls-per-day`, `quota.guest-records-per-day`,
  `quota.guest-max-concurrent`. All carry the `quota.` prefix, which the edge's settings view reads.
- `collections.v1`: `ownerScope` enum; `ownerField` stays a plain string (Metadata).
- Error catalog: `OWNER_MISMATCH`, `OWNER_IMMUTABLE`, `INVALID_OWNER_FIELD`, `INVALID_OWNER_SCOPE`.
- Internal Rust, named here because the design needs them: `Compiled::request(Subject)`, `decision`'s
  result and `CreateScope`, `WriteAdmission::owner`, `Actor::Guest`, `AuthSubject`, `CascadeAuthority`,
`Refusal::NoCredential`, the guest preflight.
- `schemas/internal/kn-assertion.v1` does **not** change (C2).

## 8. Docs to update and order

Order: 24 lands its field half of `ReadScope` first, or 25 lands rows alone and 24 composes on top
(A1). 18 lands before the `core.api` row changes to `guest`; until then guests reach nothing, for
reads as for create. Follow-up to kelta-io/kn-dev#332 (spec 18, not edited here): it must exempt guests from its "forwarded
API work" count, add the two daily `quota.guest-*` debits to its admission bundle within the two RPCs,
extend its `pat-ip` key to `guest` routes with a credential, and own `429` on guest routes. Follow-up to spec 24, not edited here: P5 skips no-subject identities, the
reads table gains A2's exception, `with_cascade` gains the row-condition exemption and the deleted set, and N9's "as today" means the
root-only `403`. p1/08 Q12's "the clear skips the validator" is corrected to the built clear (C26). The Phase 7 converter maps a tenant's `Guest`
grants onto the built-in row, dropping none of the five production grants, and refuses to continue
on a grant C10 or C15 forbids.

Docs in the build PRs: kn-core `CLAUDE.md`, `docs/authorization.md`; kn-edge operations docs
(guest admission); `acceptance/authz/README.md`; p2/04's R2 note; p2/08's slice-25 note; p1/10's
modes table and its `Guest admission` follow-up; p2/08's `ownerField` ref (Metadata); the three
inventory rows. Slice 33 reads C9–C12
before it opens a public area; slice 32 applies R26 to `/api/_search`, with the same guest refusal
until it says otherwise.

## 9. Independent review

An independent reviewer, who had not seen the extractor's reasoning, read this spec against the kn-*
code and ran its Cedar claims on `cedar-policy` 4.14.0. First verdict: not ready, with 6 blockers, 8
majors and 4 minors. Every finding is closed in this text.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | Writes and `/me/permissions` stayed on concrete `allowed`, so an owner got `403` on their own row | Owner template → One decision for all four actions |
| Blocker | The residual rule omitted the permit check; `@id` is not a `PolicyId`; the `owners: Set` fallback was unneeded | Decision steps 1 to 4; `Policy::from_json`; fallback deleted; grant added to the differential test |
| Blocker | `Guest` in the schema failed strict validation and closed every bundle; the exemption input and `request()` were unspecified | Caller and principal; § 7 |
| Blocker | A portal PAT read system collections, so R17 was false | C20 |
| Blocker | `delete` ran `match_etag` and cascade before any owner check: two oracles | Writes → The early check |
| Blocker | `Actor::Guest` skipped both write hooks | Caller and principal |
| Major | The owner check sat in the engine, so direct pipeline writes passed it; cleared `LOOKUP`s were not trusted as stated | Writes → The hook; Cascades |
| Major | A guest could plant a row on a member; anonymous probes by `LOOKUP` and unique value | C22; Q2 |
| Major | A write response bypassed the read scope | C21 |
| Major | Guest create rolled back on a computed field | Guest answers |
| Major | The uniform `401` could not be built as written | C11; Guest answers; Edge admission |
| Major | The head-check sentence described code that does not exist | Edge admission → Revocation |
| Major | "The compiler enforces both" was false for `users.profileId` | `Compiled::request`; Built-in profiles |
| Major | Anonymous flood could lock members out; 18 was misstated; no shipping mechanism | C23; route row as the switch; § 8 |
| Minor | A4 contradicted R5 and C4 | A4 |
| Minor | Edge admission gaps: `amr`, entity id, `tenant: true`, global snapshot | Edge admission |
| Minor | `Op::Revert` rested on an unenforced premise | R11; § 4 |
| Minor | Rules with no test, and the hidden-field oracle | § 6; Guest answers |

**Round 2.** A second reviewer, fresh, tried to break the closures and ran the Cedar set on 4.14.0: the
policy shapes hold. Verdict: 3 blockers, 7 majors, 8 minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | An anonymous POST took the exclusive security lock before any refusal | Guest answers, preflight |
| Blocker | `Cleanup` could not be built across crates, and 24's screen defeated it | Cascades: 24's `with_cascade`, `CascadeAuthority` |
| Blocker | `createdBy` at collection create failed the `x-kn-ref` guard | Metadata: no ref, hook only |
| Major | Hidden-name oracle on writes and aggregates; "everything else is `401`" overreached | Guest answers, order table |
| Major | `CASCADE_TOO_LARGE` counted rows under a member's own record | Cascades |
| Major | A member could make another's row undeletable | C24 |
| Major | C23 had no builder, and its claim was false | Budget; stored-record risk stated |
| Major | Stage 5b had no input for create scope | `ownerExemptCreate`, `CreateScope`, `Request::create_scope` |
| Major | A required policy member closed tenants during rollout | § 7: optional, edge first |
| Major | Draft guest tests could pass on an unsettled `401`; rules untested | `grantGuest` waits on a positive signal; § 6 |
| Minor | R12 wording; owner field shape; Guest identity; inaccuracies; negotiation order; audit ids and FK body; `MASTER_DETAIL` in C22; C20's reach | R12, R11, Built-in profiles, Writes, Guest answers, C25, Create, C22, C20 |

C24, C25 and the wider C20 are new since Craig's 2026-11-06 acceptance, and C23 now states the
stored-record risk: all listed in the PR for his merge review.

Attacks that failed in round 2: strict validation of the spec's policy set, the decision order, concrete
fail-open on an unknown `owner`, relational filter and sort, include and to-many linkage, field rename
or retype, `userType` change, planting `createdBy`, the `MANAGE_TENANTS` exemption, a portal `SERVICE`
PAT.

**Round 4 note.** Round 3's `clear_references` is gone: round 4 showed it contradicted 24 N9.

**Round 3.** A third reviewer, fresh, tried to break round 2 and ran 8 more Cedar cases, all as the spec
says. Verdict: 1 blocker, 5 majors, 10 minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | C24 through `CascadeAuthority` in stage 5b was a crate cycle | Create: C24 runs in `CedarPermission` |
| Major | `Anonymous` reached `begin_write` when Core's bundle was closed | Caller and principal; order table, step 3 |
| Major | The budget contradicted 18 | Budget; § 8 |
| Major | Clearing kept an edit check, so a planted `LOOKUP` still blocked a delete | Superseded by round 4: C24 covers `required`; the optional case is accepted |
| Major | C24's scope was undefined | C24; Create; Cascades |
| Major | C17's closure could not happen on the current path | Metadata |
| Minor | Stage 5b on update; R9 and `createdBy`; `updatedBy` owner; C19's list; guest linkage; table gaps; closed-state answers; the C24 oracle; `clear_references` races; hook signal, `kind`, staging, manifest, `ETag` | `WriteAdmission::owner`, R9, R11, C19, C25, Guest answers, Edge admission, Create, Cascades, Compiler input, Built-in profiles, C20, C21 |

Attacks that failed in round 3: the Cedar shapes under strict validation, cross-tenant `Guest`,
`POST /api/tenants`, percent-encoded collection names, a portal read of `collection-definitions`,
include of a denied target, nested `Request` makers, display-field lookup through a hidden field.

**Round 4.** A fourth reviewer, fresh. Verdict: 1 blocker, 7 majors, 5 minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | `clear_references` ran no object check, against 24 N9 and p2/14 | Cascades: 24's `with_cascade`, object `edit` kept; C24 |
| Major | A `required` `LOOKUP` reopened the griefing | C24 |
| Major | A4 conflicted with 24 §7 and step 4 | A4 |
| Major | A2 conflicted with 24 R14 and N18 | A2's named exception |
| Major | `Request::owner_scope` rested on a false premise | `WriteAdmission::owner` |
| Major | Guest conflicted with 24 P5 and P6 | Revocation |
| Major | Budget was undefined and contradicted 18 | Budget: `null` defaults, `guest.enabled` needs budgets, Core counter |
| Major | C25 leaked member ids through custom `LOOKUP`s | C25 |
| Minor | `AuthSubject`; stamps on a clear; R9; router fallbacks; statement timeout dropped; stale wording | Caller and principal, Cascades, R9, Guest answers, Budget, C21 |

Attacks that failed in round 4: crate direction of `CascadeAuthority` and C24, a raw-body bypass of C24,
preflight from the bundle alone, the last-known `guest.enabled`, owner comparison on null, fail-open
in other `Actor` matches.

**Round 5.** A fifth reviewer, fresh, confirmed the cascade closure, C24, A4, `WriteAdmission::owner` and
Revocation. Verdict: 1 blocker, 1 major, 3 minors, all closed here.

| Severity | Finding | Closed by |
|---|---|---|
| Blocker | `guest.enabled` could not follow settings, and clearing a budget removed the limit | Budget: the edge decides per request; the document carries the grant fact only |
| Major | Core's guest counter caught the shell's anonymous boot call | Budget: `guest` routes only, tenant view exempt, `503` |
| Minor | C25 against Create; 18's follow-up; A2's disclosure | Create, § 8, Accepted disclosures; `guest.max-concurrent` renamed under `quota.` |

**Round 6 (confirmation).** A sixth reviewer, fresh, confirmed the `with_cascade` closure, the budget, Core's
guest counter, Create's text and § 8's follow-up to 18. Verdict: **no blockers**. Its non-blocking gaps are
closed here.

| Finding | Closed by |
|---|---|
| A `required` `LOOKUP` refusal changed the answer for an unnarrowed caller | C26: narrowed callers only; § 8 corrects p1/08 |
| "A re-pointed value survives" needed a re-read under the lock | Cascades; C26 |
| 24's `with_cascade` lacked the deleted set; N9's "as today" | § 8 |
| The guest budgets had no `protected` flag | Budget: protected, owned by kn-core |
| Core's route check and the second tenant route | Budget |
| A two-name probe split hidden from absent | Guest answers: one sorted list; the test sends both |
| Create's replacement of 24's step 4 dropped "without default" | Create |

**Final confirmation.** A fresh reviewer read head `3eaa4c5` of kelta-io/kn-dev#335, this spec with p2/30,
and looked for regressions. It read the code and specs and did not run the SQL. Verdict: **no blockers**.
Its five gaps were left open so the verdict applied to that exact text; the implementer closed them
before building.

| Finding | Closed by |
|---|---|
| Reads had no single pass: `filter[unknown]` with `filter[candidate]` could split hidden from absent | Guest answers; `guest::read_names_are_one_pass` |
| C12 said a grant alone turns guests on | C12 |
| Cascades did not order the re-read and the cleared-set check, or say what happens to a hidden field's error | Cascades |
| p2/30 § 7 named no `ROLLUP` key, and § 8 had no follow-up to 27 | p2/30 § 7, § 8 |
| No test for a collection-delete race, overlapping names in Phase 7, or a hidden required field with a default | p2/30 § 6; § 6 here |

## 10. Build record

Built by kelta-io/kn-protocol#102 and #106, kelta-io/kn-sdk-rust#54, kelta-io/kn-edge#43 and
kelta-io/kn-core#123 and #125.

- **Was open on spec p2/18, built since (see the status line):** `core.api` stayed `required`, so guests reached nothing in production.
  `guest::GuestLedger` replaces `guest::NoLedger` in kn-edge's `Edge::from_config`, with its own
  bounded call (rule 8). Open test rows: `::budget_spent_is_429_and_members_are_unaffected`,
  `::a_failed_create_spends_the_record_budget`, `::budgets_then_grant_and_grant_then_budgets_both_open`,
  `::clearing_a_budget_closes_guests_at_once`. Until then the `forSlice('p2/25')` guest cases stay
  drafts.
- **Deploy order changed.** kn-sdk-rust v0.19.0 changed the policy schema text, and an edge refuses
  a document with another text, closing every tenant. Edge and core move to v0.19.0 together, not
  edge first.
- **Test map names.** The native fixtures are in kn-core `authz_it/owner_guest.rs`, without the
  `guest::`, `pipeline::`, `cascade::` prefixes of § 6. `::the_policy_id_is_the_PolicyId` and
  `::a_nonconstant_policy…` are one test, `a_residual_with_any_other_policy_id_is_refused`.
  `::only_references_still_pointing_at_the_set_are_cleared` is
  `a_repointed_reference_asks_the_authority_nothing`. `::an_own_row_over_the_cap_has_no_counts_when_narrowed`
  is part of `foreign_delete_is_404_before_if_match_and_cascade`, `::an_all_all_caller_keeps_the_field_error`
  of `a_narrowed_required_lookup_refuses_root_only`, and the undecidable delete of
  `realtime::owner_scope_on_images` stays in `core-realtime`'s `check` unit tests (a live event
  always carries images).
- **Stale `If-Match` is `409`.** Where this spec says `412`, the code answers
  `409 STALE_WRITE`, the record routes' existing answer (spec p1/08); the order the rows pin
  holds, and the tests assert `409`.
- **Edge choices beyond the text:** order after the gate is null budget (`401`), unknown budget
  (`503`), concurrency cap (`429`), ledger debit, so a capped request spends nothing; one budget
  null and another unknown answers `401`; a Cedar error on a guest answers `401`; `create` for the
  ledger is `method == POST`, which spec p2/18 may refine.

### Collection-level custody

A regular profile’s object grant may set `ownerCustodian` for an `ALL` owner-scoped user collection. The flag requires `canRead` and an administrator holding `MODIFY_ALL_DATA` to change it. It removes only the owner predicate and owner stamp for the collection's positive CRUD actions. It grants no additional CRUD actions, keeps organization-tree and field scope, validation, seal and lifecycle rules, and has no effect for portal or guest callers. Existing grants without the flag remain scoped. Module install custody continues under the existing module provenance rule.
