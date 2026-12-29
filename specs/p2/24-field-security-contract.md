# P2.24 — Field security technical contract

> **Status:** companion of [the main spec](24-field-level-security.md); built, see its status line. §10 rows N3, N4 and N15 record what the build does.
> **Audited sources (origin/main, read-only):** kn-core `c30839ad20e7dcc6f24e02d33e96d39909758740`, kn-protocol `16ebb0185da42e9467e01a77cc70a1fe8c06b8a9`, kn-sdk-web `a69fa3e2d871aea1a32b1a9ed276cc1ae3e03509`, kn-shell `94c889705a9a5444fefc502c0ec381451edc1fea`, kn-edge `3613015fee6e40158e6dacb052a86072b7d30a34`, kn-identity `12447715405fa79c0c432f88da559047ee05e1af`, kn-notify `14e990797e861481d05304bbfd3f2f897a4abf65`, kn-sdk-rust `946226dc4511b08911939536f6ff9b207c471e6f`. A later commit that adds a consumer must add its row here in the same PR.

This file holds the technical closure: every consumer, the snapshot proof, formula closure,
relationships and counts, disclosure tiers, error precedence, writer ownership, the protocol
work, the fixtures and the Q3 change list. Paths are kn-core unless named.

## 1. The model

One value carries the decision. `FieldAccess` is a per-(profile, collection) map from served
field name to `Visible`, `ReadOnly` or `Hidden`, computed from the Cedar field actions when the
bundle compiles and stored in the immutable bundle. Nothing else may build one.

- **Read:** `ReadScope.fields` (today always `None`) holds the readable names, and `ReadScope`
  gains the bundle stamp. `read_scope_is_made_only_by_the_access_stage` keeps it the only
  source. `id` stays structural through `admits_field`.
- **Write:** a new `Admissions` value on `pipeline::Request` (next to `actor`, not inside it:
  `Actor` is `Copy` and has no collection) maps collection name to a `WriteAdmission`: the
  restricted names and the collection READ flag. One request may hold several
  entries, since `define.rs` writes `collections` and `fields` with one request. The stamp sits
  on `Admissions`, once per request. `Request` has three constructors: `Request::caller`
  from the access stage, taking the actor and `Admissions`, `Request::platform(writer)`, and
  `Request::platform_admin(actor)`. The last is tenant administration, including provisioning
  (`api.rs:756`), not a record session, so Q2 does not reach it and it has no field admission; Q3
  does bind it. An `Actor::User` create or update of a collection with no entry is refused `403`, so a forgotten
  path fails closed at run time. A delete names no field, but it too needs an entry, because the
  entry carries the closure's flags (§1 below): `update_closed`, `create_closed`, `delete_closed`.
- **Identity:** a grant names a field UUID. `FieldAccess` resolves UUID to served name through
  the bundle's metadata, in the same compile. Companion columns (`companion_of`) have no row and
  no grant: each inherits its parent's visibility. Inactive grants are ignored, as today. A name
  the bundle cannot resolve is treated as `Hidden`.
- **Stored-value closure:** `check` merges stored values before validators run
  (`pipeline.rs:540`), and normalize and access hooks receive stored values too, so a hook can
  answer from a field the caller cannot see. One rule closes this, with no field ever
  ungrantable: **a write a hook would answer from a hidden field is not available to that
  caller.**
  1. *Declaration.* `NormalizeHook`, `DefaultsHook`, `AccessHook`, `ValidatorHook` and `DeleteGuard` gain a
     required `reads(&Collection)` returning pairs of *trigger* and *stored fields*: a field name,
     `AnyCreate`, `AnyUpdate` or `Delete`, against the stored fields the hook branches on or echoes,
     its own field included. A stored field is qualified by its collection, because a hook can read
     another row: `guards.rs:57-70` echoes the parent's `collections.name` on a `fields` write. The argument is needed because `ReferenceGuard` binds to every config type
     (`references.rs:87,99`). A test walks the registry, and an empty answer is a reviewed
     statement. `DefaultsHook` is included: `fields.rs:415-418` echoes `collections.name`.
     `EffectHook` was audited, with no caller-visible answer from a restricted value.
  2. *Compile.* A stored field counts as hidden here if it is `Hidden`, or if the caller has no
     READ on its collection. For each pair with a hidden stored field, `FieldAccess` marks the
     trigger: a field becomes `ReadOnly`, and `AnyCreate`, `AnyUpdate` or `Delete` sets that flag,
     each refused as the uniform `403` of §7 step 3 without a pointer. The derived names feed
     `readOnlyFields` when the bundle compiles, so Cedar and `FieldAccess` still agree. Examples:
     hidden `users.email` makes `username` read-only for that caller, and `email` stays `Hidden`
     (`USERNAME_TAKEN`, `core-identity-data/users.rs:106,147`); hidden `users.status` or `userType`
     closes that caller's user updates, not its creates (`users.rs:189,218`); `collections.rs:163` and `fields.rs:546-547`
     are covered the same way.
  3. *Tenant relations* compile through the same step from the definitions, read by the loader's
     `FIELDS` query, which adds `picklist`. A picklist dependency works in both directions: writing
     a dependent tests a hidden controller, and writing a controller tests a hidden dependent.
     A composite unique key: every other member of a key with a hidden member is `ReadOnly`, or a
     `409` would say two rows share the hidden value. p2/26's rules join here.

  As a backstop, after step 3 of §7 the pipeline turns any `FieldError` at a restricted field into
  the uniform `403` with no pointer. The backstop keys on the pointer and is not the rule; the
  closure is.
- **Ceilings:** server-only (p2/21) applies after `FieldAccess` and is unaffected by it.
  System-maintained is a separate write rule (§9), not a visibility.

**Governance tier.** A caller holding any `writePermission` of `profile-field-permissions`
(today `MANAGE_USERS`, `MODIFY_ALL_DATA`; read from the collection's metadata, never listed in
code) can lift a restriction on itself, so a restriction is no boundary against that caller's
*definitions*. It binds that caller's *record session* all the same (Q2). The governance tier
sees complete definitions (§6). No record route shows it a hidden value without a grant change,
which is audited. Its administrative commands are enumerated in §2.

**Copies.** A hidden field's value can sit in a stored copy that another service serves. A
`permissions` catalog row may carry `copies`, a list of qualified fields whose values the
permission's route serves as stored copies. A profile with any of those fields `Hidden` loses the
permission from its effective set, whichever grant gave it. This is applied in two places, and both
are needed. `principal::read` (kn-core `principal.rs:22,52-60`) reads `profile_system_permission`
by raw SQL and serves `/internal/principals`, which kn-notify's `api.caller` calls per request; it
strips the permission in that same transaction from the stored grants, so the first request after
the commit is refused even with the relay stalled. The compile strips it from `Input.profiles`
before `PolicyDocument::compile`, so the edge's snapshot and `/api/me/permissions` agree. Both call
one predicate: an active HIDDEN grant on a listed field, with a listed name that resolves to no
field counting as hidden. `copies` is refused on a permission named in any collection's
`readPermission` or `writePermission`, because `records.rs:45-47` (`HOLDS_ANY`) is a third raw
grant reader. No service needs a field decision. At the audited SHA one row has it: `VIEW_EMAIL_LOG` copies
`users.email` and `users.firstName`, since kn-identity sends the address and the name in
delivery commands (`delivery/commands.rs:295-297`, `crypto.rs:277-279`) and kn-notify serves `to`,
`subject`, `filter[to]` and `filter[record]` from them (`email_log.rs:25,97,207`, `api.rs:387`). A
profile that hides a user's email gives up the email log; it cannot have both. Only an explicit
`Hidden` triggers this: `VIEW_EMAIL_LOG` is itself an approved read of those copies, so lacking
`users` READ does not remove it (residual 13).

**Field-governed collections.** A field grant has an evaluator only where the collection is
read through `ReadScope`. Definition attribute `fieldGrants: false` (default `true`) marks a
collection whose rows are read or written by a route with no scope; its field grants are
refused `400`. It is data in the system metadata, and a source scan (N11) lists every direct `store::` reader, every raw
SQL read of a system collection in any crate, and every `/internal` read reachable from a public
route in any repo, so a new one cannot appear unreviewed. This applies p2/19's rule that a
restriction with no evaluator closes the capability, and closes it at grant time.
At the audited SHA that is `profiles`, `profile-system-permissions`,
`profile-object-permissions`, `profile-field-permissions` (administrative grant editing stays
outside record restrictions, Q2), `tenants`, `setting-values`, `ui-routes`,
`ui-setup-categories`, and the catalogs that other code merges into definitions or the shell:
`global-picklists` (`core-storage/definition.rs:245-248` merges its values into every using field),
`field-types`, `permissions` and `components`. `message-templates` joins them, because `SEND_EMAIL`
makes a caller drive an unscoped read: kn-notify renders the template and returns its `subject`
(`api.rs:172,199`; kn-core `core-authz/internal.rs:97`). Tiers and tokens are not collections and have no field rows. The migration
refuses to run while a grant exists on these collections, and names the rows, so no restriction
silently turns VISIBLE; no production tenant exists yet, and staging clears them by hand.

## 2. Read consumers

Every path that returns or derives from stored field data. "Scope" means `ReadScope.fields`
applied by the named code.

| Consumer | Today | Required |
|---|---|---|
| `GET /api/{c}`, `GET /api/{c}/{id}` (`Op::List`, `Get`) | scope built, `fields: None` | SQL selects only admitted columns; `resource_with_formula_scope` projects attributes and relationships |
| `{id}` as a display-field value (`core-query/get.rs::lookup`, `engine.rs:585-590`; every record route with `{id}`) | exact match on a unique required display field, so `200` versus `404` confirms a value | `lookup` takes the `ReadScope`: an unreadable display field gives `Lookup::Nothing`, so a guess answers as a missing record. Write routes take UUIDs only (`record_id`) |
| `?fields[...]` (`grammar::sparse_fields`) | no scope argument | intersect with scope; a hidden name is dropped silently (`200`); unknown stays `400` |
| `?filter`, `?sort` (`grammar::parse`, `query_field`, `served_field`) | no scope argument | name scan first (§7), then grammar |
| `?include` (`include.rs::plan`, `compound`, `relation`, `fieldsets`) | level scope, field set always `None` | each level's scope; hidden traversal `403`; names under a denied level neither resolved nor validated |
| `GET /api/{c}/_aggregate` (`aggregate.rs`) | `field()` checks scope with `400`; `grammar::filters` does not | one name scan over filter, groupBy and measures; `403` |
| Write responses (`records.rs`, write `scope` is `from_access_stage(None, None)`) | full attributes returned to any writer | always compute the read scope; main spec R11 |
| `POST /{id}/_revert` response (`metadata-reverts` + included record) | full record | same as a write response |
| `_history`, `_history/{version}`, `_diff` (`jsonapi::version`, `diff`; `engine.rs:136` `Admitted::can_read` always true) | no scope at all | `RecordAccess` takes the `ReadScope`; §5.4 |
| Realtime `read_decisions`, `core-realtime/src/check.rs`, `hub.rs` | row check only; `changedFields` not decoded | decode `changedFields` (present in slim events); §5.5 |
| `ETag`, `meta.etag`, `If-Match`, `If-None-Match`, `Location` (`etag.rs`, `core_query::etag`) | base64url of `updatedAt`, and it needs that column | R12: no `ETag` and no precondition for a caller who cannot read `updatedAt`; `Location` stays |
| `meta.formulaErrors`, computed attributes (`formulas.rs`) | `is_readable` closure on the scope | unchanged rule, now fed a real field set (§5.1) |
| `core_metadata::resource::resource_with` `links.related` | filtered by `keep(relationship.name)` | also dropped when the child reference is hidden (§5.2) |
| `GET /api/collection-definitions`, `/{name}` (`collection_schema.rs`, `core-authz/collections.rs`) | whole schema on `collections` READ | §6 tier D2 |
| `GET /api/collections`, `/api/fields` as records | full rows | §6 tier D3 |
| `GET /api/admin/config/**` (`config_api.rs`, `config.rs`) | VIEW_SETUP; `visible()` filters platform settings only | §6 tier D4 |
| `POST /api/formula-checks` (`formula_checks.rs`) | CUSTOMIZE_APPLICATION, caller-supplied values; reads definition rows (lines 186, 201), no data record | unchanged; diagnostics give name and type, never value, default or option |
| `GET /api/ui-views/{name}/render`, `POST /api/ui-view-validations`, realtime view watches (`core-authz/views.rs`, p2/29, after the audited SHA) | own admission; raw reads of `ui_view`, `component`, `ui_route` | `ui-views` takes `fieldGrants: false`, like `components` and `ui-routes`, because no read scope runs there; `validate` shares formula-checks' rule: name and type, never a value; a definition is authored text, and record data reaches a view only through record routes |
| `GET /api/ui/manifest` menus and favorites, `/api/me/ui-menus` (`core-authz/api.rs`, `personal.rs`, p2/22, after the audited SHA) | `store::list_shared`, `list_owned`, no read scope | `ui-menus` takes `fieldGrants: false`, and `/api/me` writes through `Admissions::closed_route`, which refuses any collection that takes grants |
| `GET /api/ui/manifest` slots (`core-authz/api.rs`, p2/34, after the audited SHA) | `store::list`, no read scope | `ui-slot-assignments` takes `fieldGrants: false`; a target reaches a member only after `filter_manifest_targets` |
| `GET /api/me/permissions` (`access.rs`) | separate `FIELD_GRANTS` read per request | reports from the same bundle as enforcement; shape unchanged, so a closure-derived `ReadOnly` shows as `READ_ONLY`; the closed flags have no slot, and a UI learns them from the `403` |
| `GET /api/me` | fixed identity projection | unchanged and enumerated: a caller's own identity is not read through `users` grants |
| `GET /api/ui/manifest`, settings routes, tenants, tiers, tokens, picklists (`api.rs:516`, `core-settings`, `pats.rs`, `picklists.rs`) | closed routes, `store::list` | outside FLS through `fieldGrants: false`; `picklists.rs` returns options, not records |
| Reference refusal `dependants` and the `in_use` `detail` (`guards/references.rs:215-235`) | `{type,key,path}`, keys in the detail | names and paths only (tier D1); never a value; a dependant reached only through a field hidden from the caller is left out and only the count-free refusal remains |
| Unique, reference and cascade refusals (`error.rs`, `cascade.rs::write_error`), `CASCADE_TOO_LARGE` `meta.counts` (`cascade.rs::collect`, `error.rs:422`) | may name fields and values; counts cross hidden references | §7 redaction |
| Validators and delete guards reading stored values (`picklists.rs::validate_record`, `core-identity-data/users.rs`, `message_templates.rs`, `guards.rs`, `guards/references.rs`, every `ValidatorHook` and `DeleteGuard`) | answer from stored values through `check`'s merge | stored-value closure (§1); mapping left out of definitions (§6) |
| `/internal/**` reads that serve no end caller (kn-edge, kn-identity's own) | token routes | not caller paths, listed so nobody adds a caller through them; the rows below are the ones a caller does reach |
| `approval-requests`, `approval-assignments` reads (Phase 3, spec p3/11 C13): get, list, aggregate, realtime, `include` | none yet | `fieldGrants: false`; one typed involvement scope (submitter, approvers, approvals admins) made by the access stage; the record filter runs the record's read gate as the caller first; `include=record` authorizes per target |
| LLM review (p10/12 R27, `core-metadata/src/flows.rs`, `kn-core/src/llm/review.rs`) | The author names one approval process and the flow worker later reads its decision and the stored model answer. | Flow save resolves the name only with READ of `approval-processes.name` and `collection` in the author's admitted bundle. A hidden and a missing reference give the same response. The worker reads the proposal and decision for its pending step after row-level tenant and node scoping. |
| Approval submitter labels (`core-authz/src/approvals.rs`) | Tenant-scoped lookup of first and last names for user IDs in projected `submittedBy` relationships on approval records | Expose only the display name in relationship metadata after approval row authorization and relationship projection. Reading approval records gives no additional access to user records. |
| Owner scope's pending-approver branch (Phase 3, spec p3/11 C14) | none yet | `core_query::Condition::PendingApprover`, ORed with the owner condition by the read scope and lowered to one correlated `EXISTS` on every owner-scoped read path; undecidable in memory until a path loads the caller's pending set (spec p3/11 B8) |
| kn-notify email log (`api.rs:387,415`, `email_log.rs`) | `VIEW_EMAIL_LOG` serves stored copies of user data | **Copies** (§1) |
| kn-identity user commands (`commands.rs:246,502`, `manual.rs`; kn-core `identity_security.rs:195`) | MANAGE_USERS or platform admin; refusals depend on `status`, `userType` | enumerated closed route, governance tier only; residual 11 |
| `/userinfo` (kn-identity `oidc/userinfo.rs:136-155`) | the caller's own claims | unchanged and enumerated, as `/api/me` |
| kn-notify send (`SEND_EMAIL`, `api.rs:172,199`, `email_log.rs:209`; kn-core `core-authz/internal.rs:97`) | a caller drives an `/internal` template read and receives the rendered `subject` | `message-templates` is `fieldGrants: false` (§1) |
| `POST /api/collection-definitions` response (`core-authz/collections.rs`) | unprojected `resource()` rows | R11, through the `collections` and `fields` scopes |
| `GET /api/audit-events`, `GET /api/admin/audit-events` (p2/11, after the audited SHA) | tenant log is a generic collection; the platform log is `audit_log.rs` | tenant log: the record routes' `ReadScope`, so grants apply; platform log: enumerated closed route for platform operators, the scan lists it |
| `GET /api/admin/platform-admins` (`grant.rs:52,214`) | `users.email` of grantees | enumerated closed route: platform-admin administration, not a record session (Q2); the scan lists it |
| Outbox `RecordWrite::payload` (`core-outbox`) | full images except server-only, NATS only | stays internal; a subscriber-facing consumer must use the realtime check. Webhooks and flows are later slices |
| Record tools `record.create`, `.update`, `.delete`, `.query`, `.aggregate` (Phase 3, spec p3/06 C3, C8; kn-core `record_tools.rs`) | as required (kn-core v0.45.0) | the record routes' own stages through `core_api::records::tool_call` as the run's actor, so the same `ReadScope`, name scan and projection; reads open no field key, so encrypted values and formulas over them stay out of the run state |
| A flow save's record-tool literal check (Phase 3, spec p3/06 C12; kn-core `record_tools/literals.rs`, the validator `record-tool-literals` on `flows`) | as required (kn-core v0.45.0) | definition reads only (`collections` by name, its `fields` rows); the `422` names the author's literal and the collection, never a value |

Not built at these SHAs, so they inherit the boundary when they land: config export (p2/20 says
a denied item fails the whole export; a field restriction on an exported type is such a denial),
audit routes, search (32), user history (30), owner scope (25), bulk or atomic write routes.

## 3. Write consumers and writer ownership

`Actor::Platform(&'static str)` is public today, so any crate can claim any purpose by writing a
string. It becomes `Actor::Platform(PlatformWriter)`. `PlatformWriter` is a closed enum in
core-metadata with a private constructor path: one `pub const` per purpose below, no
`Deserialize`, so an HTTP body cannot mint one and no crate can invent a purpose. Rust cannot
limit a public constant to one downstream crate, so which crate uses which constant is
enforced by a source-scan test, `platform_writer_is_used_only_by_its_owners`, modelled on
`read_scope_is_made_only_by_the_access_stage`. Every purpose still runs storage, coercion,
validation, history and outbox. A purpose may write a maintained field only if that field is in
the set declared on its enum variant; `screen` checks the set.

| Writer (location) | Today | Under this spec | Maintained fields it may write |
|---|---|---|---|
| Record routes (`core-api/records.rs`: create, update, revert, delete) | `Actor::User` | `Actor::User` + `WriteAdmission` | none |
| Cascade (`core-query/cascade.rs:174,183`) | caller's `Request` | stays `Actor::User` with the caller's `Admissions` and stamp, so object checks, quota and attribution are unchanged (p2/14: a parent delete does not authorize a gated child write). `cascade::run` calls `admissions.with_cascade(collection, fields, deleted)`, which exempts a row condition as well as the cleared fields and takes the deleted set (spec p2/25 → Cascades), creates the child's entry from the bundle if the request has none, keeps its closure flags, and exempts exactly the references the plan clears, and nothing else. A child delete closed by §1 refuses the whole delete with the uniform `403`; scan-pinned to `cascade.rs` | none |
| Definition route (`core-authz/collections.rs:206` to `define.rs:533,542,572`) | `Actor::User` | `Request::caller`; the route calls the access stage for `collections` and `fields` with the `for_caller` evidence (`api.rs:161`) to get its entries; §6 | none; `platform_set` hooks fill after the screen |
| Audit field rows, reference deletes (`collections.rs:284`, `guards/references.rs:500`, `definitions.rs:36`) | `Platform("definitions")` | `PlatformWriter::DEFINITIONS` (core-metadata) | `fields.columnName`, `collections.path`, `collections.currentVersion`, `collections.systemCollection` |
| Grant cleanup (`core-authz/profiles.rs:45,319`) | `Platform("profile-grants")` | `PlatformWriter::GRANT_CLEANUP` (core-authz) | none |
| First admin (`core-authz/grant.rs:406`) | `Platform("bootstrap")` | `PlatformWriter::BOOTSTRAP` (core-authz) | none |
| Migration, package install (`core-metadata/loader.rs:846`; direct `store::insert/update` at 407, 422, 1033, 1049) | `Platform(MIGRATE)`, `PACKAGE_INSTALL` | `PlatformWriter::MIGRATE`, `PACKAGE_INSTALL` (core-metadata) | those of the package: `profiles.isSystem`, definition fields above |
| Tenant provisioning (`core-tenancy/provision.rs:189,207`) | caller's `PlatformAdmin` actor, or platform | `Request::platform_admin`, keeping actor, quota and log unchanged | none; maintained seed values come from the package loader above, and the implementer confirms it |
| Tenant admin (`core-authz/api.rs:386,916`) | `PlatformAdmin` | `Request::platform_admin`; stage 4 now binds it (Q3) | none |
| Settings (`core-settings/api.rs:873-877`, `service.rs:453,503`, `tenant_settings.rs:241,394`) | `User` or `PlatformAdmin` | `Admissions::closed_route(collection)`, defined with `Admissions` in core-metadata because core-authz depends on core-settings; it refuses at run time unless the collection has `fieldGrants: false`, so it can never bypass a grant | none |
| Tokens (`core-authz/pats.rs`) | direct SQL, builds no `Request` | stays direct, listed | n/a |
| Sign-in counters (`core-identity-data/signin.rs:23-26`), token and security SQL | direct SQL, no pipeline | stays direct, listed as the owner of `users.lastLoginAt`, `loginCount` | n/a |
| `users.mfaEnabled` | kernel maintained; no writer exists at these SHAs | stays unwritable; the slice that adds MFA adds its owner here | none |
| Converter (Phase 7) | planned label | `PlatformWriter::CONVERTER` when it lands | its own validated set |
| Approval outcomes, requests and assignments (Phase 3, spec p3/11 C9, C18) | raw SQL in `ApprovalService` today | `PlatformWriter::APPROVALS` (core-approvals) through one scan-pinned constructor, `Request::approval_outcome(request, acting user)`, whose private attribution member `Actor::stamp` returns for a user of the record's tenant; change source `APPROVAL`; bounded on every save by the current writer's rights (p3/11 C12) | tenant-set `systemMaintained` fields of user collections, not computed |
| Record tools (Phase 3, spec p3/06 C2, C5) | none | `Actor::User` through the run identity and `Request::caller`, with the change source `WORKFLOW` set by its one scan-pinned constructor; no `PlatformWriter` | tenant-set `systemMaintained` fields of user collections, not computed, named literally in the task |

SERVICE principals and PATs are callers: they arrive as `Actor::User` with the same admission.
Flows write as their run's actor, never as a purpose (spec p3/06 C5). A core job type that writes
as the platform gets its own purpose with its slice (spec p3/01 C16).

**Where admission runs.** The record route calls the name pass after the object check and
before `body::sent` (§7). `Pipeline::screen` then refuses `403` any key the admission marks
restricted. It asserts "not restricted", not "in the writable set", so computed, unknown,
maintained and server-only keys still reach their own step-7 rules. The assertion catches a path
that skipped the pass, so a controller is not the only enforcer. An `Actor::User` whose evidence
is missing fails closed through the existing no-evidence denial; there is no missing-caller
allow.

## 4. Snapshot cohesion proof

**Claim.** Each request's field decision comes from one bundle that also matches the served
definition the request planned against, and a grant commit is never overtaken by a request
admitted before it, beyond the linearization point stated below.

- **P1, one read.** `loader.rs::load_after_revision` already reads profiles, objects and fields
  in one REPEATABLE READ snapshot. Add `profile_field_permission` to that read, to
  `ProfileInput` and to `fingerprint`. Grants, definitions and revision are then one snapshot.
- **P2, one head.** Add `profile-field-permissions` to `compiler_input` in
  `core-events/src/authz.rs`. Today it is absent, while `security_fence`, `begin_write` and
  `check_security_footprint` already cover it. Every grant create, update and delete then bumps
  `authz_revision` and writes the outbox event in its own transaction; rollback bumps nothing.
  `package_platform_variant_covers_every_compiler_input` extends over it. Pipeline `finish`
  already bumps once per transaction, so a field grant needs no new mechanism.
- **P3, one evaluation.** `runtime::decision` returns `FieldAccess` from the same
  `snapshots.with_current` closure as the object decision, after the same `metadata.version ==
  stamp` and `same_metadata(expected, collection)` checks. A mismatch is the existing
  `DATABASE_BUSY` retry. So a request cannot pair a current policy with a stale definition.
- **P4, one stamp per request.** `ReadScope` and `Admissions` carry the stamp. A request
  needing several collections (include, realtime re-read) compares each level's stamp with the
  first; a difference is `503 DATABASE_BUSY`, retried inside `api.authz-refresh-wait-ms`.
- **P5, read-your-writes.** p2/14 promises that every authenticated request reads the durable
  head and decides on a bundle at least that new, but it is built only in `caller.rs::signed_in`
  (line 153). `RecordGate::caller` reads the principal and never the head, so a record read on
  another replica can serve the old grants until NATS delivers (a no-subject identity skips P5: spec
  p2/25 → Guest answers). **This slice builds it**, in
  `RecordGate::identify`, before step 4 opens the request's transaction, as `caller.rs` commits
  before it waits: the rebuild uses the same pool, so waiting inside a transaction would pin
  connections for every tenant. It reads `authz_revision.revision` and calls `at_least` with
  `api.authz-refresh-wait-ms`, answering `503 DATABASE_BUSY` on expiry. Its stamp is at least that
  head, and P3 still checks the rest. `read_decisions` (realtime) does the same. After a grant commits, the first read on any replica
  is then projected or `503`, never the old field set. The draft's `eventually` poll tightens to
  this. Without this step the slice's guarantee does not hold, so it comes first.
- **P6, write fence.** A write admitted at head H could commit after a grant at H+1 commits.
  Immediately before the outbox commit, a caller write runs `SELECT revision FROM authz_revision
  WHERE tenant_id = $1 FOR SHARE`. A revision other than the evidence's is `503 DATABASE_BUSY`,
  and the attempt retries from admission. `FOR SHARE` is required, not `FOR KEY SHARE`, because
  the bump is a non-key update and must conflict. A transaction that will bump the revision
  (every `compiler_input` writer) compares instead after its exclusive lock, before the write,
  with the same `503`. The prepared path of `begin_write` already does this; its non-prepared path
  (`collections`, `fields`, `field-types`, `global-picklists`, `permissions`) does not, and the
  define route (`core-authz/collections.rs:206-244`) has no `begin_write`. Both gain it, the
  define route against its `for_caller` evidence. Under READ COMMITTED the lock waits and rereads; under REPEATABLE READ the
  conflict is a serialization failure, already mapped to the same retry.
- **P7, profile moves.** A user's move to another profile bumps no revision (`compiler_input`
  says so), so P6 cannot see it. Every request reads the profile with the principal, so a request
  that starts after the move is correct. For a write in flight, the write transaction's first
  statement is `SELECT profile_id FROM platform_user WHERE tenant_id = $1 AND id = $2 FOR SHARE`,
  compared with the admission's profile, with the same `503`. Locking at admission rather than at
  the fence means a concurrent move waits until the write commits, and a caller moving itself
  does not read its own uncommitted value. Two concurrent self-moves can deadlock on the share
  lock; `40P01` is already `DATABASE_BUSY`. PATs and SERVICE principals act through a user row.

**Linearization.** A read linearizes at its bundle stamp; a write at its fence. A read already
past P5 when a grant commits may finish with the old set: it overlapped the grant, and is
ordered before it. Nothing that starts after the grant's commit returns sees the old set.

**Cost accepted.** Each field-grant edit closes the tenant's edge snapshot until the new head
compiles (p2/14 confirm-before-deny), and each caller write takes a shared row lock on one row
per tenant. Shared locks do not conflict with each other, only with a bump. Postgres can let new
share lockers pass a waiting updater, so sustained writes could delay a bump: N17 measures it, and
the implementer stops if a grant edit is delayed past `api.authz-refresh-wait-ms`. P5 adds one
short read per record request.

**Loss or corruption.** No new path: an invalid or missing compile refuses admission through
slice 14's recovery. A `FieldAccess` can never be defaulted, because `Option` does not appear in
it, and `ReadScope.fields: None` is refused for a caller-driven collection read after this slice,
with a test that `None` remains only for system paths the access stage labels.

## 5. Formula closure, relationships and counts

### 5.1 Expression dependency closure

`core-metadata/src/formulas.rs::is_readable` already walks the static transitive closure,
including lazy branches that a given record never evaluates, and `evaluate_checked` skips a root
that fails before evaluating it. With a real field set that gives this rule: a computed field is
readable only if it is `Visible` or `ReadOnly` itself and every field in its closure is
readable. Static closure rather than evaluated branches is deliberate, so the result's presence
never depends on a stored value. A root that fails closure is absent, its `meta.formulaErrors`
entry absent, and a filter, sort, group or measure on it is the same `403` as a hidden field.
A formula's path through a reference (`account.region`, p8/40 R46) puts the reference, the target
collection and every field on the path in the closure, so closure crosses collections: a caller who
cannot read one of them does not get the formula field. It is still decided from definitions only. Companions
count as their parent. A definition edit that adds a dependency recompiles, so closure is always
evaluated against the bundle's definitions. A dependency the bundle cannot resolve is `Hidden`.
Validation rules, flows and any later expression reader must take the same closure in their
own slices. This is an exposure rule, not a timing proof.

### 5.2 Relationships

One identity serves both directions: the reference field's UUID on the collection that holds
it. `ToMany` has `{name, child collection, child reference field}`, so an inverse relation's
identity is the child field, under the child collection's `FieldAccess`.

| Case | Result |
|---|---|
| Hidden to-one on a read | key absent from `relationships`; no linkage, no `links`; the value's column is not selected |
| Inverse to-many whose child reference is hidden | key absent, `links.related` absent, even though the parent holds no such field |
| `include=` crossing either | `403 FORBIDDEN`, `source.parameter: include`, at any depth, before any level is read |
| `fields[...]` naming either | silently dropped, same as an attribute |
| Child collection denied outright | p2/03 D4 stands: level empty, no `403`, names below it not resolved |
| Write of a hidden or read-only to-one under `relationships` | `403`, pointer `/data/relationships/<f>` |
| Inverse name under `relationships` in a write | existing silent ignore for a visible name; `403` when its identity is restricted; `403` always for a caller without READ |
| Included resources | projected by their own collection's `FieldAccess`, never the parent's; deduplicated by `(type, id)`, safe because one type has one projection per request |
| Filter on a child's hidden reference | `403`, so `links.related` cannot be rebuilt by hand |

Each level is the caller's own profile under the policy for that collection. The URL parent
plays no role.

### 5.3 Counts

No relationship count is emitted at the audited SHA. The disclosures to close are:
`_aggregate` with a hidden `filter`, group or measure (`403`); `meta` page totals (row scope only:
a query that names a hidden field never runs, so no total is reported); `include` of a hidden
to-many (`403`, so `included` cannot be counted). A later relationship count takes the same
identity rule. Read-only fields stay usable in all of these.

### 5.4 History identity

Built history exists only on `Kind::Config` collections; user collections are always
`Kind::Data` (`core-storage/definition.rs:198`), and system field rows refuse API writes. Slice
30 adds user history and inherits this rule.

- `record_version` gains `field_ids jsonb`, name to field UUID at write time, filled by
  `write_version` from the served definition. The migration leaves old rows `NULL`.
- Reading `snapshot`, `changedFields` or `changes`: a key is shown only if its mapped UUID is
  currently readable for the caller. An unmapped or ambiguous key, or any key of a `NULL` row, is
  omitted for everyone. Pre-migration rows exist only on staging, and there is no backfill:
  guessing a mapping is exactly the default-VISIBLE this rule refuses.
- A name reused by a new UUID is decided by the old UUID, so a recreated `secret` cannot unlock
  the old `secret`. A deleted UUID has no current `FieldAccess` and is omitted.
- `_revert`: refused `403` for a caller without READ (`newVersion` would show whether a snapshot
  equals the current row), and when the caller is restricted on any field of the revert body set
  (`history::revert_body`: tracked, not audit, server-only, maintained or immutable). The check
  uses the definition and the grants, never the stored values, so it is not an oracle.
- History, version and diff take the record's `ReadScope` through the `RecordAccess` seam,
  replacing `Admitted`. So a row outside `ReadScope.rows` (a `fields` row hidden under D3) answers
  as a missing record. `GET /api/fields/{id}/_history` is therefore closed for a hidden field's
  row, and no default, option or formula leaks through it.
- A definition row is tested per version as well as now: for a caller outside the governance tier,
  `formula` and `picklist` are left out of `fields` snapshots and diffs, since an old version of a
  now-visible row may name a hidden field.
- The version's own members are projected too: `createdAt` only if `updatedAt` is readable, and
  `changedBy` only if `updatedBy` is readable.
- p2/19's history tier (VIEW_SETUP + current READ) stands on top.

### 5.5 Realtime

The wire `record.changed` stays five members with no field name or value. Per subscriber, with
that subscriber's current `FieldAccess`: `CREATED` and `DELETED` follow row admission. `UPDATED`
is delivered when the subscriber has no restriction on the collection, or when `changedFields`
(which `RecordWrite` fills even in a slim event) holds at least one readable name that is
neither an audit attribute nor server-only. `changed_fields` removes only `updatedAt`, so
`updatedBy` and server-only names can appear, and they must not count, or a hidden-only edit by
another user would be delivered. A name not in the current definitions counts as not readable. An
`UPDATED` with no qualifying name is not delivered to a restricted subscriber. The field rule runs
before `check()`'s early return on `is_all()` (`scope.rs:66`), which looks at rows only. This is p2/02's rule made
concrete; `consumer.rs` must decode `changedFields`.

## 6. Disclosure tiers

Tier D0 is record data. A hidden value appears in none of these tiers. Names are not secret from
a caller the tier admits.

| Tier | Route | Admission | A caller outside the governance tier sees | Governance tier sees |
|---|---|---|---|---|
| D0 | Record routes | object action + `FieldAccess` | admitted fields only | the same (Q2) |
| D1 | `/api/me/permissions` | signed in, as approved in p2/04 | own restricted names and visibility; no type, default or value | same |
| D2 | `collection-definitions` | `collections` READ | per-caller view: `schema`, `attributes.fields` and `included` `fieldRecords` take the `fields` `ReadScope` (D3's rows and that collection's own field grants), and `collection` the `collections` scope, so this route cannot serve more than D3; hidden names leave `schema` and its `required` list; a dependent picklist's `dependency.mapping` is left out when its controller is hidden; `schemaHash` is computed over that view (p2/10); `READ_ONLY` shows as `readOnly: true` | complete definition |
| D3 | `collections`, `fields` as records | object READ | the `fields` rows of fields hidden from the caller, of formulas failing closure (the expression could carry the input's literals), and of dependents whose picklist mapping would show a hidden controller's options, are removed by `ReadScope.rows` (`id` not in those UUIDs, from the bundle), on history too (§5.4); `collections` rows stay, under their own field scope; `uniqueConstraints` and `displayFieldId` carry only names and ids, which D1 already gives | complete rows |
| D4 | `/api/admin/config/**` | VIEW_SETUP + current READ (p2/19) | item attributes under the type's scope; `fields` items as D3; graph edges through a hidden reference absent; a type whose natural key is hidden is closed `403` | complete, except field values of data rows, which config never serves |
| D5 | `formula-checks` | CUSTOMIZE_APPLICATION | name and type of a referenced field, never value, default or option; p2/16 stands | same |

**Definition writes.** A caller outside the governance tier cannot change a definition removed
from its view, and a write response could not be projected if it did: a `fields` update or delete
on any row D3 removes, a `collections` write naming, or removing, a hidden field in
`uniqueConstraints` or `displayFieldId`, a `_revert` that would do either, or a `fields` create or update whose
`picklist.dependency.field` names a hidden field, or a `global-picklists` `values` write on a
global used by any row D3 removes, is `403`, before any definition check runs. This closes
indirect oracles: making a hidden field unique reports whether its stored values repeat, and a
guessed mapping key reports whether it is one of the controller's options, and dropping a global's
option reports whether it is a hidden field's default. Deleting a whole collection still removes
its hidden `fields` rows through `PlatformWriter::DEFINITIONS` (`references.rs:500`): that is
a consequence of an object-level delete, and shows nothing. Adding a formula field over a
hidden input is allowed and useless to its author, because closure suppresses the result.

## 7. Error precedence

All restricted decisions depend only on the bundle, the sent names and the sent preconditions,
never on stored values, and run before any record is read. Validators that read stored values
come later, and the stored-value closure (§1) keeps them away from restricted data. A refused request reads no record, so `404` versus `403`
cannot probe a row through a restricted name.

**Reads.**

| # | Check | Result |
|---|---|---|
| 1 | negotiation, authentication, tenant, collection `404`, object action | existing |
| 2 | parameter syntax that needs no definition (shape, page bounds, unknown family) | `400 INVALID_QUERY` |
| 3 | name scan over filter, sort, group, measures, include | `403 FORBIDDEN`, one error per offending sent parameter, `source.parameter`, sorted, no value |
| 4 | grammar: unknown name, operator, value typing | `400 INVALID_QUERY` |

Step 3 precedes step 4 because typed value errors on a hidden field would disclose its type.
`fields[...]` is not in step 3: it intersects. A hidden name in `include`, previously unknown
under p2/03 item 4, is `403`; the field set was always `None`, so no built behaviour changes.
Unknown names remain `400`: readers already learn hidden names in D1, so `403` versus `400`
discloses nothing new.

**Writes.**

| # | Check | Result |
|---|---|---|
| 1 | negotiation, authentication, tenant, collection `404`, `READ_ONLY_COLLECTION`, object action | existing |
| 2 | document shape, `type`, `id` agreement (no definition needed) | existing `400`, `409` |
| 3 | field name pass over raw `attributes` and `relationships` keys; `If-Match` on PATCH, DELETE or revert from a caller who cannot read `updatedAt` (R12) | `403 FORBIDDEN`, one error per restricted sent path, `source.pointer`, sorted, detail `Insufficient permissions for <action> on <collection>`, no value; the precondition refusal has `source.header: If-Match` |
| 4 | create only: a required field without default that the caller may not write | `403 FORBIDDEN`, no pointer |
| 5 | `body::sent` relationship and linkage errors | existing `400` |
| 6 | update: record `404`, then `STALE_WRITE` | existing |
| 7 | `Pipeline::screen`: computed, read-only, server-only drop, `tenantId`, unknown, audit drop, system-maintained, immutable | existing `400`s, stage 4 per Q3 |
| 8 | validation, required, unique, reference, guards, quota | existing |

- **Sent value is not read.** Resending a stored value is still a supply. An equal value, a
  `null` and a different value are refused alike, so no comparison runs on a restricted field.
  The immutable equal-compare in step 7 is never reached for one.
- **FLS beats system-maintained.** A field both hidden and maintained answers `403`. A visible
  maintained field answers `400 systemMaintained`. Both are decided without stored data.
- **Audit attributes.** A hidden or read-only audit attribute is `403` at step 3; otherwise it
  is dropped as p1/08 Q20 says.
- **Server-only** stays a silent drop (p2/21 R8) for a caller with READ, never reported as a
  visibility. A server-only name in step 3 is skipped, so the pass does not disclose it.
- **Caller without collection READ.** Every stored field that any hook reads counts as hidden for
  it (§1), so immutable fields, the equal-accepted `derived` attributes, closure members and
  picklists with retained inactive options are not writable on update, and a `users` update, whose
  hooks read `userType`, is closed. A caller with MODIFY_ALL_DATA but no READ pays that cost; it
  can add READ, as a customizer does on what the `fields` hooks read (`field-types`, and
  `global-picklists` through VIEW_SETUP). Beyond that, any sent name outside its writable set, whether hidden, read-only,
  computed, maintained, audit, server-only or unknown, is the same `403` at step 3, so it cannot
  use the write route to enumerate the collection. For this caller the uniform refusal replaces
  p2/21's drop and p1/08's audit drop; a silent `200` for server-only names beside `403` for unknown
  ones would list them.
- **Redaction after step 3.** A `unique` or `409 UNIQUE_VIOLATION` error on a key with a
  restricted member has no restricted field name or value, and no `source.pointer` on it. A
  cascade or reference refusal through a hidden reference names no hidden field.
  `CASCADE_TOO_LARGE` leaves out `meta.counts` when the plan crosses a reference hidden from the
  caller. Bounded logs follow the same rule.

## 8. Protocol-first contracts

These merge in kn-protocol before any Rust.

| File | Change |
|---|---|
| `cedar/record.cedarschema` | `entity Field`; actions `field.read`, `field.write`; `Profile` sets `hiddenFields`, `readOnlyFields`. Record values stay out of Cedar: "No record field attributes are exposed" remains true |
| constant policies | `forbid field.read` when hidden; `forbid field.write` when hidden or read-only; a default `permit`. An oracle test checks every bundle's `FieldAccess` against direct Cedar evaluation |
| `errors.yaml` | `FORBIDDEN`: add the field and query forms (`source.pointer`, `source.parameter`); `systemMaintained`: "any supplied value, null or equal included, by any caller, under p2/24"; a new `400` code `fieldGrantsClosed` for a grant on a `fieldGrants: false` collection; `source.header` on the precondition refusal |
| `openapi/core/records.yaml` | write responses for a caller without READ (`type`, `id`, `links.self` only, no `ETag`); `403` on list, get and aggregate; `ETag` optional, absent per R12; `source.header` |
| `openapi/core/collections.yaml`, `config.yaml`, `formulas.yaml`, `me.yaml` | per-caller view wording; `schemaHash` per view; tier notes |
| `schemas/authz/profile-field-permission.v1`, `schemas/config/types/profile-field-permissions.v1` | "slice 24 enforces it"; `MASKED` still refused |
| `schemas` of `permissions` rows | optional `copies`, a list of `<collection>.<field>`; kn-core's vendored kn-notify `permissions.json` sets it on `VIEW_EMAIL_LOG` |
| collection and field definition schemas | collection `fieldGrants` boolean, default true; system metadata, refused from a tenant |
| `asyncapi` for realtime | unchanged: five members |

Generated SDK types follow from these. `visibleFields`, `isEditable` and `fieldVisibility`
(kn-sdk-web `packages/blocks/src/fields.ts`) keep working unchanged, because they already treat
restricted fields as not editable. They remain hints, never enforcement.

## 9. Q3: what changes

**The rule.** Stage 4 of `Pipeline::screen` applies to every writer that is not a
`PlatformWriter` holding that field, `Actor::PlatformAdmin` included. Any supplied key flagged
`system_maintained` is `400 systemMaintained`, at its pointer. The null and equal-value removals
go, and no stored comparison remains. Hooks that fill maintained fields (`platform_set`,
`columnName`) run after the screen and are unaffected.

**Unchanged on purpose.** `derived` attributes (`indexed`, `relationshipType`, `cascadeDelete`)
are not flagged maintained and keep p1/07 C17's equal-accept. `tenantId` keeps stage 3, a tenant
binding rule: equal or null dropped, foreign `400`. `define.rs` keeps its own
`'path' cannot be set by a tenant`.

**Who feels it.**

| Who | Before | After |
|---|---|---|
| A client creating with `"<maintained>": null` | accepted | `400` |
| A client PATCHing back a whole fetched record | accepted when maintained values are equal | `400` at each maintained attribute; send only changed attributes |
| `Actor::PlatformAdmin` | trusted | `400` through the pipeline; its real routes (tenants, setting values, tiers) carry no maintained field, so no route changes |
| Tenant user fields with `systemMaintained: true` | could be sent as null on create | omit them; only the default applies |

kn-sdk-web is safe: `isEditable` excludes maintained fields, `RecordForm` PATCHes changed fields
only, codegen skips `readOnly` in create inputs (`codegen/generate.ts:209`), and no client was
found sending one. kn-shell only reads `systemCollection`. p2/20's file format must keep
excluding maintained attributes, as `config.rs::in_item_form` does, so a config tree never
sends one back. Phase 7's port of tenant clients must drop round-tripped maintained attributes.

**Built tests to change** (kn-core): `crates/core-metadata/src/pipeline/tests.rs`
`system_maintained_rules` (lines 71–115: create null accepted, PlatformAdmin trusted, equal
update accepted) and line 277; `collections/tests.rs:99-118` `platform_set` cases;
`fields/tests.rs:112`; `define/tests.rs:72-110`; `crates/kn-core/src/authz_it.rs:2311`;
`collections/it.rs:583,731`. `foreign_tenant_id_refused` stays.

**Acceptance cases to change** (kn-dev):
`acceptance/metadata-contract/tests/editor-projection.spec.ts:102,135` send
`{...content, isSystem: false}` and expect `403 FORBIDDEN`. The refusal now comes from stage 4
unless an earlier rule answers: change them to `400 systemMaintained` at `isSystem`, and
remove `isSystem` from any body meant to reach the built-in guard (a validator, which runs after
the screen). `acceptance/authz/tests/profiles.spec.ts:97` accepts either status and passes.
`acceptance/api/tests/collections.spec.ts:119,125`, `users.spec.ts` near 173,
`fields.spec.ts:267` (derived) and `metadata-contract/tests/validator.spec.ts:155` keep passing,
and the implementer reruns them.

## 10. Fixtures

Black-box cases are in `acceptance/authz/tests/field-security.spec.ts` under
`forSlice('p2/24')`. Native means an in-repo kn-core test with real SQL.

| # | Fixture | Expected | Where |
|---|---|---|---|
| A1 | Match versus miss on a hidden filter | byte-identical `403` bodies | acceptance |
| A2 | Hidden name with a bad operator or a value of the wrong type | `403`, not `400` | acceptance |
| A3 | `_aggregate` with hidden group, measure and filter | `403`; read-only control `200` | acceptance |
| A4 | Write-only caller creates and edits | `201`/`200`, `type`, `id`, `links.self` only, no `ETag` | acceptance |
| A5 | Write-only caller sends unknown, hidden, read-only, audit, computed and, on update, immutable names | identical `403`s apart from the pointer | acceptance; server-only in N12 |
| A6 | Hidden to-one and hidden inverse to-many, both directions, two profiles, depth 2 | no linkage, no link, include `403` | acceptance |
| A7 | Parent and child with different field restrictions in one include | each resource under its own policy | acceptance |
| A8 | Filter on hidden child reference to rebuild `links.related` | `403` | acceptance |
| A9 | Sent equal stored value, null, different value on hidden and read-only | identical `403`, nothing committed | acceptance |
| A10 | Missing record with hidden name in the body | `403`, same as an existing record | acceptance |
| A11 | Required hidden field, no default, on create | `403`, no pointer, no field name | acceptance |
| A12 | Maintained field: null and equal, as admin and as restricted user | `400 systemMaintained`; hidden one `403` | acceptance |
| A13 | Formula over a hidden input, direct and through another formula | result and error absent; filter and sort `403` | acceptance |
| A14 | `collection-definitions`, `fields` as user; `schemaHash` differs from admin's | hidden absent; governance tier complete | acceptance |
| A15 | Grant on `profile-field-permissions`, `message-templates`, `global-picklists` | `400 fieldGrantsClosed` | acceptance |
| A16 | Definition writes without governance: a hidden field's row, a unique constraint on it, a dependency naming it with guessed keys, a `values` edit of a global it uses | `403` each, same for good and bad keys | acceptance |
| A17 | First read after grant edit, without polling | projected or `503`, never old | acceptance |
| A18 | Composite unique key with a hidden member: writing the other member, with and without a conflict | the same `403`; no `409` | acceptance |
| A19 | `UPDATED` touching only a hidden field; barrier write on a visible one | hidden event not delivered, barrier delivered | acceptance |
| A20 | Hidden `updatedAt`: no `ETag` header or `meta.etag`; `If-Match` refused on PATCH and DELETE; `If-None-Match` ignored; a plain PATCH works | `403` on the precondition, `200` otherwise | acceptance |
| A21 | History on a config row with a hidden attribute; `_revert` refused | omitted; `403`; row unchanged | acceptance |
| A22 | Dependent picklist with a hidden controller, and a controller with a hidden dependent: try each option; read the definition | one `403` for all options; no `dependency.mapping`, no `fields` row | acceptance |
| A23 | `GET /api/fields/{hiddenId}/_history`, `_diff`, and `GET /api/fields/{hiddenId}` | missing record, no default, option or formula | acceptance |
| A24 | Hidden unique required display field: `GET /api/{c}/<stored value>` and a miss | the same `404` | acceptance |
| A25 | HIDDEN `users.email`: the grant is accepted; `username` equal to another user's email, and not | the same `403`, no `USERNAME_TAKEN` | acceptance |
| A26 | Profile with `VIEW_EMAIL_LOG`, then HIDDEN `users.email` | log `200`, then at once `403` or `503`, never `200`; `/api/me/permissions` no longer reports it | acceptance |
| N1 | Grant-only write, committed and rolled back | head and outbox move together in one transaction; rollback moves neither | native |
| N2 | Same-head reuse, both replicas, stale ticket | an old field allow is never restored | native + `runtime-faults` extension |
| N3 | Race: write admitted, grant commits, write reaches the fence; same for a definition write on the bumping path | `503`, or `403` when the request's own retry from admission settles first; nothing committed | native, two connections with a barrier |
| N4 | Race: definition change during a request (a field name is `immutable`, so delete and recreate) | `DATABASE_BUSY` or consistent; never old policy on the new identity | native |
| N5 | Include across a bundle flip between levels | `503`, no mixed stamps | native |
| N6 | Refused write | no history, outbox row or storage-quota change | native |
| N7 | Rename preserving UUID, delete, recreate old name with a new UUID; `NULL` row | no leak, no revert | native (user fields have no history) |
| N8 | Source scans for `PlatformWriter`, `ReadScope`, `Request::caller` (access stage only), `closed_route`, `with_cascade`; no `Deserialize`; `Actor::User` write with no entry; `closed_route` on a `fieldGrants: true` collection | only owners use them; both refused | native |
| N9 | Cascade clears a hidden reference with child edit granted; again without it | first commits, attributed to the caller; second refused by the object check with the root-only `403` (spec p2/25 C16) | native |
| N10 | Every (profile, collection, field) | `FieldAccess` equals direct Cedar | native |
| N11 | Source scan of direct `store::` reads, raw SQL reads of system collections, and public routes reaching `/internal` reads | equal to the checked list of §2 (`/api/me`, definition routes and closed routes included) | native, each repo |
| N12 | Server-only and secret ceilings | no `FieldAccess` serves one; `Secret<T>` stays unserializable | native + p2/21 |
| N13 | Companion of a restricted field | follows its parent on read, filter, sort, write | native |
| N14 | Lazy formula branch that never runs | still suppresses the root | native |
| N15 | Race: write in flight, user moved to a tighter profile | `403` under the new profile or `503`, never a commit under the old one: the write's row lock comes first, and the principal is read under it | native |
| N16 | Grant commits on replica A, immediate read on replica B; same for `read_decisions` | projected or `503` | native + `runtime-faults` extension |
| N17 | Sustained writes on one tenant, then a grant edit | the bump completes inside `api.authz-refresh-wait-ms` | native, load |
| N18 | Every hook declares `reads()`, per collection; a pair with a hidden stored field, in this or another collection, closes its trigger for `AnyCreate`, `AnyUpdate`, `Delete` and a field; a caller without READ gets the same; a planted `FieldError` at a restricted field becomes the uniform `403` | holds | native |
| N19 | No READ on `users`, edit granted through a permission without read: update users that differ in `userType` | the same `403` | native (needs a seeded SERVICE row) |
| N20 | HIDDEN on a copied field with the relay paused; inactive grant; unresolved `copies` name; `copies` on a collection-gated permission | `principal::read` strips at once and the email log refuses; both enforcement points agree; the catalog row is refused | native + `runtime-faults` extension |

## 11. Accepted residuals

Stated so that nobody claims more than this delivers. Each may be reopened as a product question.

1. A caller who can read a record sees that it changed, through a visible `updatedAt` or a new
   `ETag`, even if only hidden fields changed. Not what changed. Realtime does not add to this.
2. Two creates that leave a composite key to defaults alone can conflict, which says the defaults
   are in use. A caller cannot aim this at a stored value, since it cannot write the members.
3. `id` is structural and UUIDv7 embeds creation time, so hiding `createdAt` does not hide
   creation order. Default list order rests on the same fact.
4. This is an exposure model, not a noninterference proof: timing is not covered.
5. A governance-tier caller can lift its own restriction. The boundary is the audit trail, not
   the grant.
6. D5 lets a customizer learn the type of a hidden field by name.
7. A write-only caller still learns validation results on the fields it may write, including a
   `unique` refusal, which says another row holds a value the caller supplied.
8. A delete refused by a reference, or `CASCADE_TOO_LARGE`, says that dependent records exist, even
   through a hidden reference. Counts and names are not given.
9. Options of a shared `global-picklists` row reach any caller with `collections` READ through
   the schema of a visible field that uses them, and `global-picklists` takes no field grants.
   Options are definitions, not record values.
10. A definition edit of a visible controller can get a mapping error that shows which of its
    options a hidden dependent maps. It shows no value.
11. kn-identity's user commands refuse by `status` and `userType`, so a MANAGE_USERS caller with those
    fields hidden learns them by trying. That caller can lift the restriction anyway.
12. `SEND_EMAIL` stores what the sender supplies, `to` and a rendered `subject`, so a value a sender
    can read reaches readers of the log. `copies` cannot express this: the sender chose to send it.
13. A profile with `VIEW_EMAIL_LOG` and no `users` READ reads addresses in the log. That permission
    is an approved read of the copies; an explicit HIDDEN removes it.
14. Realtime's `timestamp` tells a subscriber with hidden `updatedAt` when a visible change landed.
