# P4.03 — Install, consent, upgrade, uninstall

> **Status:** ✅ Built 2026-11-12: kelta-io/kn-protocol#189 and #190 (the contracts);
> kelta-io/kn-sdk-rust#76 (v0.28.1) and #77 (v0.28.2: the bounded tenant guard, B4);
> kelta-io/kn-core#228, first released in kn-core v0.53.0; the black-box case fixes
> and this status in this spec's kn-dev PR. The 37 cases of `install-consent.spec.ts` and the
> install-dependent cases of p4/02 passed on a local all-in-one Phase 4 test stack built from the
> slice's kn-core (B12). Spec reviewed (Craig, 2026-11-11: "Auto-approve everything"; drafted
> 2026-11-11). Security slice: the spec gets the reviewer bot, and its answers are in §9. Code PRs
> touch security paths: kn-core `crates/core-modules/` (the install plan, the consent bound, the
> install apply and its routes, the lifecycle notices, the calls to spec p4/02's principal
> functions; B1), `crates/core-authz/` (`serviceGrantable: false` on four more permissions, the
> derived grantable rule, the caller's grants read for the bound, a service profile's grants
> compiled only while grantable, the module package's apply session), `crates/core-metadata/src/pipeline.rs`
> and `crates/kn-core/src/module_signing/calls.rs`. `crates/core-wasm/` is p4/11's (B9), and
> `PlatformWriter::MODULE_HOST`'s scope in `crates/core-metadata/src/actor.rs` is p4/02's,
> unchanged. The apply route's `session-only` tag is a route row of kn-core's package; kn-edge's
> `pat-no-session-only` policy enforces it unchanged. They merge on green under rule 10's Phase 4
> exception, and each PR body names the security paths it touches.
> **Repos:** kn-core, kn-protocol, kn-sdk-rust, kn-dev (`acceptance/modules/`) · **Extractor
> session:** the p4/03 extractor session, 2026-11-11 · **Implementer session:** the p4/03
> implementer session, 2026-11-11–12
> **Reference:** `kelta-io/kelta` at `f0d4278`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`, `UI/` = `kelta-ui/app/src/`, `DOC/` =
`.claude/docs/`. Short names: `ES` = `W/module/ExternalModuleService.java`, `PL` =
`W/module/ExternalModulePlanner.java`, `MC` = `W/controller/ModuleController.java`, `MP` =
`W/module/ModuleMetadataProvisioner.java`, `UN` = `W/module/ModuleUninstaller.java`, `SP` =
`W/service/ModuleServicePrincipalService.java`, `REG` = `W/module/ExternalModuleRegistry.java`,
`HC` = `W/module/ModuleHttpClient.java`, `PS` = `W/module/ModuleProvenanceStore.java`. "Spec
p1/NN", "p2/NN", "p3/NN" and "p4/NN" are other slices, and their terms are used as defined there:
`TenantTx`, `PlatformTx`, `ConfigChanged`, the plan and apply of spec p2/31 (plan digest, tenant
guard, `PLAN_STALE`, access section, destructive step), provenance decisions of spec p2/36
(`provenance::decide`, `provenance::removal`), module versions and their two stores (spec p4/01),
service principals, the module call client and `PlatformWriter::MODULE_HOST` (spec p4/02), wasm
bindings and the install checks (spec p4/11). The README's design calls 1, 2, 4 and 5 and its
Decisions Q1 and Q2 apply.

## 1. Scope

Inventory rows: `core.modules.install-plan`, `core.modules.registry` (the tenant half).

Today a tenant admin installs a module from its manifest URL. A plan shows what the module's
package adds, what its service principal may do and what the module calls. The admin consents,
and the platform provisions the package, creates the principal, registers the capabilities and
tells the module. Disable stops the module's work, enable resumes it, upgrade applies a newer
version and keeps the tenant's edits, and uninstall removes what the module added and keeps the
tenant's data. Kelta Next keeps those jobs. It changes what is unsafe or lossy today: the install
is one transaction, consent is recorded and bound to what the consenting admin holds, the plan is
the exact work the apply does, the module is told after commit and retried, and disable ends the
principal's tokens.

This slice builds:

- **`tenant-modules`**, a JSON:API resource: one row per installed module of a tenant, its
  version, its state (`pending`, `active`, `failed`, `disabled`), its consented grants and its
  principal. `PATCH {enabled}` enables and disables.
- **The module plan** (`POST /api/tenant-module-plans`): for an install, an upgrade or an
  uninstall, everything the apply would do. It covers the package's steps against the tenant,
  every grant, capability, egress host, credential read and required port the admin consents to,
  the blockers and the warnings. It is computed, never stored, and identified by its digest.
- **The module apply** (`POST /api/tenant-module-applies`): the admin's consent to one plan
  digest, applied in one transaction through spec p2/31's engine. The package's rows get
  provenance `module:<id>@<version>`. The apply also creates or updates the principal and writes
  the wasm bindings. Its row is the consent record.
- **Lifecycle notices**: `installed`, `upgraded`, `enabled`, `disabled` and `uninstalled` calls to
  the module, sent after commit through spec p4/02's call client, in order, retried on the job
  queue.
- **The uninstall plan**: what is removed, what stays and why, and the module's data, kept unless
  the admin removes it.

It moves no gate suite. Its black-box cases are `acceptance/modules/tests/install-consent.spec.ts`
(`forSlice('p4/03')`), which the Phase 4 gate runs (slice 15). Spec p4/02's 9 cases that need an
installed module and spec p4/11's install cases run once this slice is built: this slice fills
their install helpers (`acceptance/modules/support/installs.ts`, `support/wasm.ts`).

### Terms

| Term | Meaning |
|---|---|
| install | One `tenant-modules` row: one tenant's install of one module, at one version. A tenant has at most one install per module id. |
| version | A stored module version (spec p4/01 C15): a `tenant_module_version` row of the tenant (`source: tenant`) or a `module_version` row of the platform registry (`source: platform`). |
| package | The version's package document (spec p4/01 C8): `package.json` plus tree files. |
| package key | `module:<id>`. The `package_key` of the install's `package_install` and `package_resource` rows (spec p1/03). Their `package_version` is the installed version, so a row's provenance reads `module:<id>@<version>`. |
| plan | The answer of `POST /api/tenant-module-plans` for one operation (`install`, `upgrade`, `uninstall`). It writes nothing. |
| consent | An admin's apply of one plan digest. It approves every grant, capability, egress host, credential read and package step the plan listed, all or nothing. |
| grants | The version's declared `permissions` (spec p4/02 C15a): `system`, `objects`, `fields`. `API_ACCESS` is always added. |
| widening | An upgrade's change that gives the module more than the installed version had (C25). |
| notice | A lifecycle call to the module's `POST {baseUrl}/lifecycle` (C22). |
| acknowledged | The module answered `2xx` to the `installed` or `upgraded` notice of the installed version. |
| contributor | Core code that turns one manifest list into tenant state at apply (C10). Spec p4/11's wasm bindings are the first. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Before installing, the admin sees a plan: the metadata the package adds or changes, the permissions the module's principal gets, the capabilities it registers (actions, schedules, event subscriptions, hooks), the hosts it calls and the credentials it reads. A plan writes nothing. | `PL:121-206`, `:320-424`; `MP:53-61` |
| R2 | A plan can have blockers. A plan with blockers is shown but cannot be applied. | `PL:52-66`, `:202-204`; `MC:166-186`, `:325-339` |
| R3 | The install applies only the plan the admin saw: the request carries the plan's hash, and a plan that changed since is refused. | `PL:44-47`, `:536-552`; `ES:122-125`, `:351-359`; `MC:354-359` |
| R4 | A tenant has at most one install of a module. | `MIG/V1__baseline.sql:4935` (`uq_tenant_module`) |
| R5 | The install provisions the package's collections, fields and other metadata. It records which rows the module created and which tenant rows it adopted. An existing tenant row with the same name is adopted, not overwritten. | `MP:53-61`, `:125`; `PS:44-66`; prod: 10 adopted collections in 2 tenants |
| R6 | The install creates the module's service principal with the module's declared grants. | `ES:252-264`; `SP:258-285` |
| R7 | The module is told when it is installed, upgraded, enabled, disabled and uninstalled. A module that refuses the `installed` or `upgraded` notice leaves the install failed. | `HC:47`, `:127-149`, `:255-267`; `ES:281-287`, `:342-349` |
| R8 | A disabled module does no work: its hooks are unregistered, its actions fail, its schedules are skipped and its credential reads are refused. | `ES:192-200`; `REG:50-56`, `:382-389`; `W/service/ScheduledJobExecutorService.java:190-211`; `DOC/specs/module-platform/9-external-modules.md:296-298` |
| R9 | Enable resumes a disabled install. Enabling a failed install retries it. | `ES:177-188`; `MC:233-254` |
| R10 | An upgrade applies the new version's package and grants. A row the tenant edited keeps the tenant's edit. | `ES:147-160`, `:258-261`; `SP:308-347`; `MP:125`, `:169`, `:182` |
| R11 | An upgrade plan shows when the new version widens the module's grants. | `PL:447-451`; `UI/components/modules/ModulePlanReview.tsx:138-145` |
| R12 | An upgrade to a lower version is refused. | `PL:289-292` |
| R13 | The uninstall plan lists what is removed and what is kept, and why. A collection that holds data is kept unless the admin asks to remove the data. | `UN:30-43`, `:125-185`, `:197-201`; `UN:113` (`purgeData`) |
| R14 | The uninstall removes only what its plan listed, under the plan's hash. | `UN:90-115`, `:206-253`; `MC:301-316` |
| R15 | Uninstall deactivates the principal for good. | `SP:349-373`; spec p4/02 R10 |
| R16 | Every install, upgrade, enable, disable and uninstall tells the other replicas (a config event). | `W/module/ModuleConfigEventPublisher.java:24-49` |
| R17 | A tenant admin installs a version the platform operator registered or any module by URL (Q1). | `ES:121-144`; prod: 3 installs by URL in 30 days |
| R18 | Installing, upgrading, enabling, disabling and uninstalling need a setup permission, fail closed. Today it is `CUSTOMIZE_APPLICATION`; Kelta Next uses spec p4/01's `MANAGE_MODULES` with it (C4). | `MC:45`, `:60`, `:102-115` |

## 3. Deliberate changes

### The resources

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`tenant-modules`** (JSON:API, spec p2/40; shape: Annex A). Table `tenant_module` (tenant-scoped, RLS forced, every access in a `TenantTx`): `id uuid` (UUIDv7, assigned before the principal is created, C14), `tenant_id`, `module_id`, `tenant_module_version_id` and `module_version_id` (exactly one set, `CHECK`; each a foreign key `ON DELETE RESTRICT`), `version`, `base_url` (the version's, null for none), `enabled`, `principal_id` (`NOT NULL`, unique, a foreign key to `platform_user`, spec p4/02 C16), `acknowledged_version`, `last_error jsonb`, `notice_sequence`, `delivered_sequence`, `installed_at`, `installed_by`, `upgraded_at`, `updated_at`, `last_apply_id`, and `status`, a stored generated column holding C21's expression, so the read, the filter and every later slice's check share one definition. A unique index on `(tenant_id, module_id)` keeps one install per module (R4). `tenant-modules` is a system collection of core's package (`readOnly: true`, `readPermission: [VIEW_SETUP]`). The generic record routes serve its reads (sorted by `moduleId`, `filter[moduleId]`, `filter[status]` and `filter[enabled]` with spec p2/40's operators, paging, sparse fieldsets), so slice 09's views bind to its definition, and they refuse its writes with `403 READ_ONLY_COLLECTION`: install and uninstall go through a plan and an apply (C2, C3). Its one write route is `PATCH /api/tenant-modules/{id}`, a dedicated route of `core-api/src/modules/` in the route table (rule 7), matched before the generic `/{collection}/{id}` because its first segment is literal. It takes `enabled` only and needs `MANAGE_MODULES`. Any other attribute is `400 immutable` at its pointer. | yes | Rule 2. One resource for the install, read by the setup views (slice 09) and every later slice. The reference's install `POST` re-fetched and re-planned in one call (`ES:121-144`), so the bytes and the plan an admin reviewed could differ from what it installed |
| C2 | **The plan** (`POST /api/tenant-module-plans`, document: Annex B). The body names `operation` (`install`, `upgrade`, `uninstall`). An `install` names the relationship `moduleVersion`. An `upgrade` names `tenantModule` and the target `moduleVersion`. An `uninstall` names `tenantModule` and takes `removeData` (default `false`, C28). The answer is `200`, type `tenant-module-plans`, `id` = the digest, `Cache-Control: private, no-store`, no `Location`, as spec p2/31 R25. The plan reads under spec p2/31 R10's snapshot program: no row, history, outbox or cache change, and no write lock. Admission is `VIEW_SETUP` (spec p2/31 R11), so a read-only admin and a PAT may plan. The plan of a version the caller cannot see is `404`. An install of a module the tenant already has is `409 MODULE_ALREADY_INSTALLED` with `meta.tenantModule`. An upgrade to another module's version is `422 MODULE_ID_MISMATCH`. A `system`- or `platform`-tier version is platform-scoped (spec p4/01 C4), not a tenant install: `422 TIER_NOT_ALLOWED`. A withdrawn registry version is `409 MODULE_VERSION_WITHDRAWN`. An install by URL is two requests: the fetch (spec p4/01 C16), then the plan of the stored version. | yes | R1, R2, R17. The plan is the apply's own computation, so "what you saw" and "what ran" are the same code |
| C3 | **The apply** (`POST /api/tenant-module-applies`). The body repeats the plan request and adds `planDigest` (required) and `allowDestructive` (default `false`). A committed apply answers `201` with `Location` and the `tenant-module-applies` row (Annex A): the operation, the module and both versions, the digest, the consented grants, egress hosts, credential reads, capabilities and package counts, `widened`, `removeData`, `allowDestructive`, the actor and `createdAt`. That row is the consent record. `tenant-module-applies` is a system collection of core's package (`readOnly: true`, `kind: log`, `readPermission: [VIEW_SETUP]`), as `config-applies` is: the generic routes read it, newest first, with `filter[moduleId]` and `filter[operation]`, and refuse writes. Its one writer is the apply route, which is a dedicated `POST` like spec p2/31's. No route edits or deletes a row, and spec p3/04's retention does not purge it. The row keeps the version's `manifestSha256` and `packageSha256`, so the record stands after the version is deleted. An apply of an empty plan (an upgrade to the installed version) writes nothing and answers `200` with `meta.outcome: "no-changes"`, as spec p2/31 R38. A refused apply leaves no row. It writes the audit event `tenant-module.apply-refused` in its own transaction, best effort (C31). | yes | The reference kept no record of what an admin consented to: `installed_by` only, never updated by an upgrade (`W/module/JdbcModuleStore.java:36-45`, `:158-166`) |
| C4 | **Who may do what.** Plan: `VIEW_SETUP`. Apply: an active, non-portal user with `MANAGE_MODULES` and `CUSTOMIZE_APPLICATION`. `MANAGE_MODULES` is spec p4/01 C18's (setup-grade). This slice sets `serviceGrantable: false` on it, so no module can install, upgrade or remove modules, and on `CUSTOMIZE_APPLICATION`, `MANAGE_GROUPS` and `MANAGE_SHARING`, which gate access-model writes in code (collection definitions, groups, sharing) that no `writePermission` names (C9). Every apply needs a signed-in session (`amr` `oidc`). The edge route of `POST /api/tenant-module-applies` is tagged `session-only`, and core checks it again, answering `403 MODULE_CONSENT_NEEDS_SESSION`. `PATCH {enabled: true}` needs the same session, checked by core with the same code. `PATCH {enabled: false}` admits a PAT: disable is a kill switch, and automation may need to pull it. A principal token (`amr` `service`) is bound like a PAT (spec p4/02 C18), and no principal holds `MANAGE_MODULES`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C2: the permission catalog gains `delegationGrantable` (data), which decides a delegated system permission in place of `serviceGrantable` and `system-write`; it is `false` for every `platformOnly` permission, `MANAGE_TENANTS`, `MANAGE_USERS`, `MANAGE_DELEGATED_ADMINS`, `MANAGE_CONNECTED_APPS`, `MANAGE_CREDENTIALS`, `MODIFY_ALL_DATA` and `MANAGE_MODULES`. | yes | Consent is a person's act (README design call 4). A PAT that leaked must not be able to grant a module access to the tenant's data, or revive one an admin disabled. Spec p2/31 R50's approvals could later let CI apply a person's approved digest (D6) |

### The plan

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **What a plan shows** (Annex B). `consent`: the grants with their flags (`setupGrade` from the catalog; `dataWide` when the catalog entry's `dataActions` is non-empty; `own`, C8), each capability (C10), the egress hosts with the base URL's host first, the credential reads (`CREDENTIAL_MISSING` is a warning when the tenant has no credential of that key), the required ports, the UI bundle and how it will run (`same-origin` for a `platform`-source version, `isolated` for a `tenant`-source one, slices 08 and 14), and on an upgrade `widened` (C25). `package`: the steps by type and key with their decision (C7), the rows adopted and kept, and on an uninstall the rows removed and kept with their reason, and each removed collection's record count (C28). `access`: spec p2/31 R21's section. A package writes no grant row (C7), so an install's is empty, and an uninstall's lists the tenant's grant rows of the module's permissions that the removal deletes (C27). `destructive`: every step that loses tenant state (spec p2/31 R18). `blockers` and `warnings`: each a `{code, detail, pointer?, meta?}`. A finding about the manifest has `pointer` into it (`/permissions/objects/0/collection`). A finding about a package row has `meta.type`, `meta.key` and `meta.file` (the package path), and a conflict adds `meta.owner`. `settings` is empty until slice 04 adds module settings (X3). Amended by spec [p5/01](../p5/01-delegated-tokens.md) C3: `consent.delegated` lists the delegated grants with their flags, apart from `consent.grants`, and each acting route's capability entry carries `actsFor: "caller"` and its disclosure; both appear only when the version declares delegated grants or an acting route. | yes | R1, R11, R13; README row 03 ("egress hosts, credential reads, required ports, settings") |
| C6 | **The package is applied as a tree, merged.** Each `records/<type>.json` file of the package is the items of config type `<type>` (spec p2/08) in item form, keyed by natural key. The apply compares them with the tenant's rows through spec p2/31's engine in `merge` mode, with the install's package key in place of a bundle's (`core_config::plan::compute`'s `Inputs.bundle`, given a `module:<id>` installation). References resolve against the package and the tenant (spec p2/31 R8): a missing target is `REFERENCE_UNRESOLVED`, a blocker naming the file and the key. A row the engine's tree checks refuse (spec p2/31's `TREE_INVALID`: a malformed item, an unknown attribute, a key that does not match its row) is `PACKAGE_ROW_INVALID`, one blocker per problem with `meta {type, key, file, detail}` (amended 2026-11-14 by the p4/15 gate: these were one bare `REFERENCE_UNRESOLVED`). | yes (the plan's steps) | README design call 1. One engine, so module rows get the validators, quotas, history and events every config write gets |
| C7 | **What a module package may write: an allowlist held as data.** A config type is package-writable only if its collection definition sets `moduleWrite` (a new attribute, absent by default) to `user` or `host`. A `user` type is written as `Actor::User`, the consenting admin, with the admin's request evidence (spec p2/31 R33), so the admin's own authority bounds every package write and spec p2/31's `selfLockout` applies unchanged. A `host` type is a read-only catalog, written as `PlatformWriter::MODULE_HOST` with `owner` `module:<id>`. This slice sets `user` on `collections` and `fields` (user collections and their fields) and `host` on `permissions`, which is what today's packages use (prod: collections and fields only). Each later slice sets it on the types it gives behavior, with its reason: `flow-tools`, `job-types`, `credential-types` and `message-templates` (04), `event-types` (05), its route type (06), `components`, `ui-views`, `ui-routes`, `ui-slot-assignments` and `ui-messages` (08, which also admits a module's own namespace in those types' tenant-prefix rules, spec p4/08 C13). Every other type is the blocker `PACKAGE_TYPE_NOT_ALLOWED` at its file. That covers `flows`, `scheduled-jobs` and `approval-processes`, which run as their author (spec p3/06 C17), so a packaged one would run with the consenting admin's authority, beyond the principal's consent. (Amended 2026-11-12 by spec [p4/04](04-invocation.md) C16: slice 04 admits a packaged `scheduled-jobs` row of the module's own `runsAs: system` job type, which carries no one's authority; every other scheduled job stays refused.) It also covers the `profile-*-permissions` grant rows, profiles, `setting-values` and users. `collections/*.json` (system collection definitions: the distribution's only) and records of a user collection (no data seeds: a module writes its data through the API as its principal) are refused with the same code. A module's own automation is its `actions` and `jobs` (slice 04), which run as its principal. **A permission a module defines** has a name that starts with the module id in upper snake case and two underscores (`acc-example` → `ACC_EXAMPLE__`). No core permission name holds `__` (a kn-core test), so a module never takes a name a later core release adds, and two modules never collide (module ids have no `_`). It has `dataActions: []`, no `copies`, `platformOnly: false` and `serviceGrantable: true`. Anything else is the blocker `MODULE_PERMISSION_NOT_ALLOWED` at its key. The admin grants a module's permissions to the tenant's profiles after the install, in setup, as for any permission (spec p2/04). **`MODULE_HOST`'s scope is closed** (spec p4/02 C16): rows of a `moduleWrite: host` type whose `owner` is the install's `module:<id>`, and spec p4/02's service user, profile and grant rows of the install's principal. A validator refuses any other `MODULE_HOST` write. `platform/*.json` and `route-policies.cedar` cannot reach a tenant-tier package (spec p4/01 C8). | yes | Rule 1: which types a module may extend is data on the type, and an allowlist fails closed when a type is added. A type that runs as a user or changes identity, sharing, grants or settings is a person's to configure, not a package's. A module permission with data actions would grant data access on every collection to whichever profile holds it. The reference imported flows, approval processes and users from a package (`W/service/PackageImportService.java`); its module packages used none of them |
| C8 | **Adopt, never overwrite, never take another owner's row.** Each item's decision is spec p2/36's `provenance::decide` (kn-core `core_metadata::provenance::decide`). Absent: `create` (ownership `CREATED`). Present with no package provenance: `adopt` (ownership `ADOPTED`, the row unchanged, `content_hash` the current content), listed in the plan and the consent with the warning `ADOPTED`. Present with this install's `CREATED` provenance: `update` when unedited, `keep-modified` when the tenant edited it (C24). Present with this install's `ADOPTED` provenance: `keep` at every upgrade (`provenance.rs:155`), so the module never writes a row it adopted. A row whose provenance is another package (`core`, `bundle:<name>`, another `module:<id>`) is the blocker `MODULE_PACKAGE_CONFLICT` naming the owner. **Own** means `CREATED` by this install: a row this plan creates, or one this install created. C9's exemption and Annex B's `own` count only those. An adopted row stays the tenant's, and C9 bounds a grant on it as on any tenant row. | yes | R5. The reference adopted silently and kept no hash, so it could not tell an edit later (`PS:44-66`). An adopted row counted as own would let a manifest grant the principal the tenant's existing data without the bound |
| C9 | **Grants are checked against the tenant and bound by the consenting admin.** Each declared name resolves in the tenant's `permissions` catalog, collections and fields, or in the package's own rows. Otherwise the blocker is `PERMISSION_UNKNOWN`, `COLLECTION_UNKNOWN` or `FIELD_UNKNOWN`, at the name's pointer. **A permission is grantable** to a principal only if its catalog entry does not set `serviceGrantable: false` (else `PERMISSION_NOT_GRANTABLE` with `meta.reason: "catalog"`), and it confers no write on a system collection: it is in no system collection definition's `writePermission`, and its `dataActions` holds no `create`, `edit` or `delete` (else `PERMISSION_NOT_GRANTABLE` with `meta.reason: "system-write"` and `meta.collections`). The rule reads the compiled catalog and definitions, so a later system collection or catalog entry applies by itself (rule 1). At today's seed the second test refuses `MODIFY_ALL_DATA` (the grant rows), `MANAGE_APPROVALS`, `MANAGE_LISTVIEWS` and `VIEW_SETUP` (`setting-values`), besides the catalog's flags. `create`, `edit` or `delete` on a system collection in `objects` is `SYSTEM_COLLECTION_WRITE` at the entry's `actions` (spec p4/02 C15a). **The bound** is checked for the applying caller, against the tenant's compiled Cedar bundle (spec p2/14), for every grant of the version, at install, at every upgrade (C25) and at enable (C23). Only permissions and collections this install owns (C8) are exempt: (a) each system permission, held by grant; (b) each object action, held through an object grant or a data action; (c) a field the caller cannot read (`HIDDEN` for the caller, spec p2/24) is `HIDDEN` for the principal; (d) on a collection where the principal gets `create` or `edit`, a field the caller cannot write is `READ_ONLY` or `HIDDEN` for the principal. Each failure is the blocker `CONSENT_EXCEEDS_CALLER` with `meta.grant`. The bound depends on the caller, so it is not in the digest. A plan reports it for the planning caller, and the apply checks it again for its own, as spec p2/31 R49 does for settings. **Held grants follow the catalog.** The Cedar bundle compiles a `servicePrincipal` profile's grant (spec p4/02 C15) only while this rule admits it. A catalog or definition change that makes a held grant ungrantable therefore withdraws it on every pod at the next `ConfigChanged` compile (rule 3), with no write. The compile counts it (`kn_module_grants_withheld_total`), and the install's next enable or upgrade plan shows the blocker. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C2: delegated grants are checked and bound by the consenting admin as grants are, except that a delegated system permission needs `delegationGrantable` instead of `serviceGrantable` and `system-write` (else `PERMISSION_NOT_GRANTABLE`, `meta.reason: "delegated"`); delegated grants with no acting route warn `DELEGATED_UNUSED`. | yes | Spec p4/02 C15a, X2; README design call 4. An admin cannot hand a module more than the admin could do, and no principal may change the tenant's access model: a system permission that writes the grant rows, collection definitions or settings is as strong as a write action on those collections. The reference granted the manifest's permissions without any bound (`.claude/docs/concerns.md:529-550`) |
| C10 | **Capabilities go through contributors.** A contributor is core code wired explicitly in `core_modules::contributors()` (an ordered list, rule 6). It turns one manifest list into tenant state. It has a plan hook (blockers, warnings and consent entries) and an apply hook, which runs in the apply's transaction for install, upgrade, enable, disable and uninstall. Spec p4/11's wasm bindings (`hooks`, `validators`, `wasmComponents`) are the first. A manifest list whose contributor is not built yet is the blocker `MODULE_CAPABILITY_UNSUPPORTED` at the list's pointer (`/actions`, `/ui`), or for the package's routes at its file: `actions`, `jobs` (slice 04); `subscriptions` (05); the package's `module-routes.json` (06, spec [p4/06](06-module-routes.md) C5); `provides` (07); `ui` (08 for a `platform`-source version, 14 for a `tenant`-source one). `egress` and `credentials` are consent items, not contributors: they are shown, consented and stored on the apply row, and slice 04 enforces them. `requires` is checked here (C12). Each slice that adds a contributor lifts its blocker in the same PR. (Amended 2026-11-13 by spec [p4/14](14-isolated-module-ui.md) C17: the `ui` contributor's `tenant`-source branch is built.) | yes | README design calls 1 and 5: each capability runs on an engine that already exists, and the install never claims a capability nothing runs. An install whose UI or actions silently did nothing would pass consent for work that never happens |
| C11 | **Wasm checks** (spec p4/11 → Install checks). The plan of an install or upgrade runs `core_wasm::check` on every component the version pins, and `extensions::check_declarations(tx, install)` for the tenant checks. Each failure is a blocker with its code (`WASM_COMPONENT_INVALID`, `WASM_WORLD_UNSUPPORTED`, `WASM_WORLD_MISMATCH`, `WASM_IMPORT_NOT_ALLOWED`, `WASM_CAPABILITY_LIMIT`, `WASM_DECLARATION_INVALID`), a pointer into the manifest and spec p4/11's detail. For each hook and validator, the consent shows its kind, collections, events or operations, `reads` and `writes`. A capability with `reads` carries spec p4/11's disclosure: "This module's messages may include what it reads from: …". A capability bound to a collection where guests may create or edit carries `guestWritable: true` and states it explicitly. A capability bound to `*` lists `collections: ["*"]`, and its disclosure says it covers every user collection, including ones added later (spec p4/11 C3); its `guestWritable` is true when guests may write any user collection. These facts are the plan's, at plan time. A later change to the tenant's guest grants is the tenant's own access-model change (spec p2/31's access section shows it), and it needs no module consent. The next enable or upgrade plan shows the new value. | yes | Spec p4/11's hand-offs |
| C12 | **Required ports.** Each `requires` entry that is not `optional` needs a provider of the port at the version or later: the `provides` of an enabled install of the tenant, or of a distribution version (spec p4/01 C22). None is the blocker `PORT_UNAVAILABLE`, at `/requires/<n>`. An optional port without a provider is the warning `PORT_UNAVAILABLE`. Brokering and `PORT_CONFLICT` are slice 07's. Built and made precise by spec [p4/07](07-ports-notify.md) C3: a required port is met at the required version or later, and the consent names the provider and its description. | yes | README row 07: install blocks on an unmet required port |
| C13 | **The digest.** SHA-256 over the domain `kn-module-plan\0v1\0` and RFC 8785 canonical JSON of `{tenantId, operation, version: {id, manifestSha256, packageSha256} or null, install: {id, version, enabled, grantsDigest} or null, removeData, consent, steps, access, destructive, blockers}`, without the caller-bound blockers (C9), without `warnings` (each derives from a step or a consent item that is in the digest) and without record counts (C28). A step holds the action, type, key, decision and the hash of the desired item form, as spec p2/31 R24's. Any change to the version, the install's state or the tenant's affected rows changes the digest. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C4: the digest also covers `consent.delegated`, each route's `actsFor` and a `delegatedGrantsDigest` beside `grantsDigest`, when the version has delegated grants or an acting route. | yes | R3. The version is pinned by digest (spec p4/01 C10), so the reference's second manifest fetch is gone |

### The apply

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **One transaction, one order.** (1) Admission (C4). (2) The version and its blobs are read: a tenant version in a `TenantTx`, a registry version through spec p4/01's labelled read `module-registry-read`. A withdrawn registry version is `409 MODULE_VERSION_WITHDRAWN`. `core_wasm::check` runs on the components here, before any lock. (3) One `TenantTx` takes spec p2/31's locks in its order (catalog guard, tenant guard, UI fence, metadata fence, admin lock) under `config.apply.lock-timeout-ms` (`503 SCHEMA_BUSY` with `Retry-After`, spec p2/31 R41), and the install row `FOR UPDATE`. (4) It recomputes the plan. The recompute's own refusals come first: `409 MODULE_ALREADY_INSTALLED` and `409 MODULE_VERSION_WITHDRAWN` win over a digest difference. Otherwise a digest difference is `409 PLAN_STALE` with `meta.currentPlanDigest`. (5) Blockers, the caller's included, are `409 PLAN_BLOCKED` with `meta.blockers`. A destructive step without `allowDestructive` is `409 DESTRUCTIVE_NOT_ALLOWED` with `meta.steps`. (6) The writes, in this order: the package steps (C7, C8); the principal, created with the install's pre-assigned id (C17); the install row, whose `principal_id` is then known; the package's provenance rows (`package_resource` per row, `package_install` with the version and package digest); the contributors (C18); the quota counter (C20); the apply row; the audit event; the config event (C19); the notice job (C22). (7) Spec p2/31 R37's convergence pass and the security commit check (`check_security_commit`, last administrator). Then commit. Any refusal, timeout or crash leaves the tenant as it was, DDL included (spec p2/31 R36), and the deadline is `config.apply.deadline-seconds`. | yes | The reference installed step by step with no transaction and left a half-provisioned `FAILED` install on any error (`ES:232-295`, `:333-340`) |
| C15 | **History.** Each package write carries the module apply, so its history row has `change_source = 'APPLY'` whatever its actor (kn-core `pipeline.rs` stage 11 takes `APPLY` from the apply, not from `Actor::change_source`), and `apply_id` the module apply's id (spec p2/31 R34). A `record_version.apply_id` resolves in `config-applies` or `tenant-module-applies` (UUIDv7, one id space). | yes (history) | One history model |
| C16 | **Provenance `module:<id>@<version>`** is `package_key` `module:<id>` and `package_version` `<version>` on every `package_resource` row, and `package_install` holds the installed version and `package_hash` (the version's `packageSha256`). Unedited module rows are package rows: a tenant's config plan never names them, and they are not in the tenant's export (spec p2/31 R14). Their `config-items` `provenance` (spec p2/08) reads `module:<id>`. An edited one is the tenant's change to a package row, as for core's. | yes (export, plans) | One provenance model for core, bundles and modules |
| C17 | **The principal** (spec p4/02 C16). Install calls `create(install id, displayName, grants)` after the package steps, so the collections and permissions it names exist, and before the install row, which then holds `principal_id` (`NOT NULL`, C1). The install id is assigned first, because spec p4/02 C15 names the profile `module-<install id>`. `displayName` is the manifest's `name`. The grants are the consented ones plus `API_ACCESS`. An upgrade calls `set_grants` with the new version's grants in the same transaction. A `disabled` or `failed` install's principal is suspended (C21, C23). | yes | R6, R10 |
| C18 | **Wasm bindings** (spec p4/11 → bindings). For an install that is `active` or `pending` (C21), the contributor writes one `module_wasm_binding` row per wasm capability, with provenance `module:<id>@<version>`. It bumps `definition::bump_version` on each bound collection (for `*`, every user collection of the tenant). Upgrade rewrites the rows. Disable, a settle that fails the install (C22) and uninstall delete them, and uninstall does so first, before any package removal. | yes | Spec p4/11's hand-off |
| C19 | **The config event.** Every apply, every enable or disable, and every notice settle that changes `acknowledged_version` or `last_error` (so `status`, C22) emits `kn.config.tenant-modules.changed.<tenantId>` through the outbox, in its own transaction (spec p1/05's Phase 4 name). `UserCollections`' `ConfigChanged` handler reloads on it (spec p4/11), and each later slice's cache of installs reloads only there (rule 3). | no | R16; rule 3 |
| C20 | **Quota.** `quota.module-installs` (spec p2/06, per tenant, counter `count` of `tenant_module` rows, default 25) is checked by the install's write. At the limit, the plan has the blocker `QUOTA_EXCEEDED` and the apply is `409 QUOTA_EXCEEDED`. | yes | Bounded state per tenant; the reference had no limit |

### State and notices

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **`status` is derived from stored facts**, by one expression (C1's generated column). `disabled` when `enabled` is false. Otherwise `failed` when `lastError` is set. Otherwise `active` when the version has no `baseUrl` (a wasm-only or package-only module) or the module has acknowledged a version (`acknowledgedVersion` is not null). Otherwise `pending`. So only a first install waits for the module. An upgrade stays `active` while its `upgraded` notice is in flight, and `acknowledgedVersion` shows which version the module took. What runs in each status: `active` runs everything; `pending` runs the wasm bindings (they need nothing from the module's server) and keeps the principal active, but slices 04 and 05 do not call it yet; `failed` and `disabled` run nothing: no bindings, no calls, the principal suspended. A failed upgrade leaves the new version and its grants in place, held: the retry (C23) sends `upgraded` again, and the way back is a new version or an uninstall (D7). `health` is slice 04's own attribute. `lastError` is `{code, detail, at}`, with no response body. | yes | The reference stored `INSTALLING`, `ACTIVE`, `FAILED`, `DISABLED` and `DEGRADED` and lost writes between them: a failed upgrade retried ran as installed (`ES:188`, `:258`), an upgrade re-enabled a disabled module (`ES:289`), and a failed install disabled and enabled again turned `ACTIVE` without the module ever accepting it (`ES:177-184`) |
| C22 | **Lifecycle notices** (Annex C). **Rows, then one job per install at a time.** Each install, upgrade, enable, disable and uninstall of an install with a `baseUrl` increments `notice_sequence` and inserts a notice row in the apply's or the change's `TenantTx`. The row goes in table `tenant_module_notice` (tenant-scoped, RLS forced): `id`, `tenant_module_id` (no foreign key, so it outlives the install), `sequence`, `event`, the call's payload (base URL, versions, `enabled`, `removeData`) and `state`. When the install has no unsettled notice ahead of it, the same transaction enqueues the queue job `modules.lifecycle-notice {noticeId}` (kn-jobs, spec p3/01), so commit and notice are one (rule 8). Every settle enqueues the job of the install's next unsettled notice in its own transaction. A job therefore never waits for a predecessor, never holds a worker or a lease while one is pending, and notices of one install are sent in `sequence` order. **The call.** The job sends `POST {baseUrl}/lifecycle` through spec p4/02's call client (C11 there), with `Idempotency-Key` the notice's id and the deadline `modules.notices.timeout-ms`. The principal token rides only on `installed`, `upgraded` and `enabled`. **Settle** (a new transaction, C30; it deletes the notice row and sets `delivered_sequence`). A `2xx` settles the notice. For `installed` or `upgraded`, it sets `acknowledged_version` by compare-and-set on the version the notice named, and it never touches `enabled`. `408`, `425`, `429`, `5xx`, a timeout, a connection failure and spec p4/02's transient codes are retried with kn-jobs' backoff (`JobPolicy`: `modules.notices.backoff-seconds`, doubling, at most `modules.notices.max-attempts`). At the defaults (5 s, 8 attempts, 10 s per call) the last attempt ends within 12 minutes: 635 s of waits and 80 s of calls. Any other answer, or the last attempt, settles it as failed. For `installed` or `upgraded`, the install gets `lastError` (`MODULE_NOTICE_REFUSED` or `MODULE_NOTICE_UNDELIVERED`), so it is `failed`. The same transaction suspends the principal, deletes the bindings and audits `tenant-module.failed` (C21). For the others, the failure is logged, counted and audited (`tenant-module.notice-failed`). A settle that changes `acknowledged_version` or `last_error` emits the config event (C19). **Holds.** An `installed` or `upgraded` notice of a disabled install settles without a call, and enable sends it instead of `enabled`. `enabled` and `disabled` go only to a module that acknowledged a version. `uninstalled` goes only to one that did. **Uninstall** marks every earlier unsettled notice of the install `superseded` in its transaction, then inserts `uninstalled`. A superseded notice's job, when claimed, settles without a call and enqueues the next, which ends with `uninstalled`; a call already in flight finishes first. The notice rows carry what each call needs, so no job reads the deleted install. | yes (modules, `status`) | R7. The reference called the module synchronously inside the install request, with no retry, and failed or half-applied on a slow module (`HC:61-62`; `ES:281-287`). A queue job is the platform's one retry engine (README design call 5) and needs no outbox hop, since it is a row in the same transaction |
| C23 | **Enable and disable** take only the tenant guard and the install row `FOR UPDATE`, in C14's order, under `config.apply.lock-timeout-ms`. That serializes them with every apply, since each takes the tenant guard. The binding deletes and the collection version bumps take row locks only, so disable needs neither the metadata fence (which would stall identity admission, spec p2/31 A7) nor the catalog guard. Each also advances the tenant's `authz_revision`, last in its transaction, when it changes the served set of module routes (spec [p4/06](06-module-routes.md) C8; so does an apply or a settle that changes `status`). **Disable** (`PATCH {enabled: false}`) always succeeds unless a lock times out. It sets `enabled`, suspends the principal (spec p4/02 `suspend`, which ends its tokens, C24 there), deletes the bindings, emits the config event, enqueues `disabled` and audits. **Enable** (`PATCH {enabled: true}`) first reruns the checks that depend on the tenant or the catalog: `extensions::check_declarations`, the capability limits, the required ports, C9's grantable rule and `SYSTEM_COLLECTION_WRITE`, and the consent bound (C9) for the enabling caller, for every grant, and the `ui` contributor's checks (spec p4/08 C15). Any failure is `409 MODULE_ENABLE_BLOCKED` with `meta.blockers`, and nothing changes. Then it resumes the principal, rewrites the bindings, clears `lastError`, enqueues `enabled` (or the held `installed` or `upgraded`, C22) and audits. Enabling a `failed` install that is already enabled is the retry (R9): after the same checks, it clears `lastError`, resumes the principal, rewrites the bindings and enqueues its `installed` or `upgraded` notice again. Enabling an install that is `active` or `pending` changes nothing and answers `200`. | yes | R8, R9. The reference's disable left the principal's token alive (spec p4/02 C24), and its enable checked nothing (`ES:177-184`) |

### Upgrade

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **An upgrade plans the new package against provenance.** For each item of the new package, `provenance::decide` (C8): unedited `CREATED` rows are updated, adopted rows are kept as they are (`keep`), edited rows are kept (`keep-modified`, warning `KEPT_TENANT_EDIT` with the pointers that differ), rows the tenant deleted stay deleted (`keep-deleted`, warning `KEPT_TENANT_DELETE`), and new rows are created or adopted (C8). The kept rows' provenance moves to the new version with their recorded hash unchanged, so a later upgrade still sees the edit. A row of the old package that the new one drops follows `provenance::removal`: a `CREATED` row the tenant did not edit is deleted (a destructive step, written as C29 says), unless it holds data or a surviving row references it (C27's reasons). Any other dropped row is orphaned: its provenance row is deleted, so the row becomes the tenant's (warning `ORPHANED`). The upgrade reruns C9–C12 for the new version. A disabled install stays disabled and gets no bindings. Its `upgraded` notice is held until it is enabled. | yes | R10. The reference's upgrade never updated a provisioned row (`MP:125`, `:169`, `:182`), so upgrades fixed nothing in the tenant, and it only listed the rows the new version dropped (`PL:488-502`) |
| C25 | **Widening asks for consent again.** The plan's `consent.widened` lists each widening: an added system permission or object action; a field whose visibility relaxes (`HIDDEN` to `READ_ONLY`, either to none); a new capability, or a capability's new collection, event, operation, `reads` or `writes`; a new egress host, credential read or required port; a new UI bundle; a changed `baseUrl` origin (scheme, host and port, from none or to none included), since the principal token goes there; and a `source` change (a tenant version to a registry one, or back), since it changes how the UI runs. The upgrade's apply is the consent. C9's bound applies to every grant of the new version at every upgrade, widening or not. An admin who could not install the version cannot upgrade to it, so no admin can point another admin's consented grants at a host the first admin chose: tenant versions come from any URL (R17), and a version's `id` and `baseUrl` are what its author wrote. Until the upgrade applies, the install runs the old version with the old grants. Nothing upgrades on its own. The apply row records `widened`. Amended by spec [p5/01](../p5/01-delegated-tokens.md) C5: a route that gains `actsFor`, an added delegated system permission or object action, and a delegated field whose visibility relaxes also widen; removing one does not. | yes | R11; README design call 4 ("An upgrade that widens them asks again; until then the old grants hold"). The reference showed a banner and applied the new grants anyway (`PL:447-451`). It refused a base URL change (`BASE_URL_MISMATCH`, `PL:57`, `:278-281`); bounding every upgrade keeps that protection and still lets a module move host |
| C26 | **Versions.** An upgrade's target is a version of the same module id with a higher semantic version: lower is the blocker `MODULE_DOWNGRADE_NOT_ALLOWED`, and the same version is an empty plan. Its source may differ (C25). A registry version that is withdrawn after an install keeps serving that install. Neither the plan nor the apply re-reads `withdrawn` for the installed version, and an upgrade to a withdrawn version is `409 MODULE_VERSION_WITHDRAWN`. Deleting a version an install uses is refused by the foreign key: `409 MODULE_VERSION_IN_USE`, with `meta.tenantModule` for a tenant's own version (spec p4/01 C16's `DELETE`, in the tenant's `TenantTx`). For a registry version the answer has no `meta`: the foreign key decides (referential checks bypass RLS), so no read crosses tenants (rule 4). | yes | R12. A rollback is a new version with the old content: the module's own data migrations only run forward. A withdrawal stops new installs and must not break running ones |

### Uninstall

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C27 | **The uninstall plan** decides each row of the package key with `provenance::removal`, in the desired graph (spec p2/31 R19), iterated until nothing changes. A `CREATED` row the tenant did not edit is removed, unless it is kept. Every other row is kept, and the plan says why: `adopted`, `modified`, `unverifiable` (no hash), `has-data` (a collection with records or record history (spec p2/30), or a field with a value in any record, while `removeData` is `false`), or `in-use` (a row that survives the plan references it with a restricting edge; a tenant field that looks a collection up is such a row). A kept row's provenance row is deleted, so it becomes the tenant's. A `moduleWrite: host` row is never kept: when a surviving row uses it, the plan has the blocker `MODULE_ROW_IN_USE` instead, at an uninstall or at an upgrade that drops it (spec p4/08 C18; a view that places a module's component is such a use). A removed permission takes its grant rows with it, listed as cascade members in the access section. Every removal is a destructive step (spec p2/31 R18), so an uninstall that removes a row needs `allowDestructive`. `package.dataStays` lists the collections kept for their data, and says that records the module wrote through the API into collections it did not create are tenant data and stay. | yes | R13. The reference counted the rows it could not inspect as holding data (`UN:197-201`) and re-decided at apply what the plan had shown (`MC:301-312`) |
| C28 | **`removeData: true`** removes the collections and fields the module created, with their data, unless another reason keeps them. Each is a destructive step, and the apply needs `allowDestructive` as for any removal (C27). A removed collection goes the way of any collection the admin deletes, with its records. The step shows the collection's record count to a caller who may read it, and `null` to anyone else, so a `VIEW_SETUP` plan discloses no count of data its caller cannot read. Counts are display only and not in the digest (C13). The apply removes the collection with whatever it holds then, records written after the plan included: the admin consented to removing the collection, not a number. | yes | R13 (`purgeData`). A count in the digest would make every plan of a module that still writes stale before it could be applied |
| C29 | **The uninstall apply**, in C14's transaction: delete the bindings first (spec p4/11); run each contributor's uninstall hook; apply the removals as each type was written (C7): a `user` type's rows as `Actor::User`, the uninstalling admin, with the admin's request evidence, so the admin's access checks, `selfLockout` and validators apply; a `host` type's rows as `PlatformWriter::MODULE_HOST`. Both carry the apply, so history reads `APPLY` (C15). No module hook runs, since the bindings are gone (spec p4/11 `runs_bindings`). Then delete the kept rows' provenance; delete `package_install`; clear the principal's grants (`set_grants(principal, [])`) and `retire` it; delete the install row; write the apply row and audit; emit the config event; supersede the earlier notices and insert `uninstalled` (C22). A provider of a port that an enabled install requires cannot be uninstalled: the blocker `MODULE_PORT_IN_USE` names the dependants. No tenant install can be a provider until slice 07 builds `provides` (C10), so slice 07's tests cover it. Disable is not refused for that reason: it is a kill switch. Built by spec [p4/07](07-ports-notify.md) C5 (`MODULE_PORT_IN_USE`, `meta.dependants`). | yes | R14, R15. The reference deleted the install first and its rows after, outside one transaction, and kept a failed uninstall half-done (`ES:208-228`; `.claude/docs/concerns.md:571-574`) |

### Concurrency, audit, metrics, settings

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C30 | **Concurrency.** Two applies for one tenant serialize on the tenant guard (C14). The second recomputes against the first's result: an install of a module just installed is `409 MODULE_ALREADY_INSTALLED` (C14 (4): it wins over `PLAN_STALE`), and an upgrade, uninstall, enable or disable that ran in between makes the plan `409 PLAN_STALE`. The unique index is the last line. Its violation is mapped to `MODULE_ALREADY_INSTALLED`, never a `500`. A plan against a version that is withdrawn before the apply is refused at C14 (2); one deleted before it, by the foreign key. A withdrawal that commits while an apply is past C14 (2) does not stop that apply (D8). A notice job never holds a database lock across its HTTP call: it reads its notice row, calls, then settles in a new transaction with a compare-and-set. | yes | The reference answered a concurrent duplicate install with `500` (`MC:346-349`; a sequential one was `409`, `ES:129-131`, `MC:341-342`), and its last write won on concurrent changes |
| C31 | **Audit** (spec p2/11): security `event-types` rows, category `module`, each with the install as its target (`targetId`). `tenant-module.installed` (module, version, source, origin, apply id, grants, egress hosts, credential reads); `.upgraded` (from, to, `widened`, grants added and removed); `.enabled`; `.disabled`; `.uninstalled` (`removeData`, removed and kept counts); `.failed` (the notice code); `.notice-failed` (event, code); `.apply-refused` (operation, module, digest, code). Spec p4/02's `module-principal.*` entries are written by its functions in the same transaction. | yes (audit log) | The reference audited none of these |
| C32 | **Metrics.** `kn_module_applies_total{operation,outcome}`, `kn_module_lifecycle_notices_total{event,outcome}` (`acknowledged`, `refused`, `retried`, `undelivered`, `held`, `superseded`), `kn_module_grants_withheld_total` (C9). Counters only, never a tenant label: a count of installs by status would need a read across tenants (rule 4). | no | Operations |
| C33 | **Settings** (rule 1; Annex E). `modules.notices.timeout-ms`, `modules.notices.max-attempts`, `modules.notices.backoff-seconds` (platform scope, guard settings), and the quota `quota.module-installs`. The locks and the deadline are spec p2/31's `config.apply.lock-timeout-ms` and `config.apply.deadline-seconds`. | yes | Rule 1 |

## 4. Not ported

| What | Why (dead / stub / unused / reference bug) | Evidence |
|---|---|---|
| Re-fetching the manifest at plan and at install, and the `planHash` of two fetches | spec p4/01 C10: one fetch, pinned; C13's digest covers the stored version | `ES:121-125`, `:351-359` |
| The synchronous `installed` call inside the install request, failure leaving the install half-provisioned | C14, C22 (a §3 change) | `ES:281-287`, `:333-340` |
| Stored `INSTALLING` and `DEGRADED` statuses, and the reconcile scheduler | C21 derives the status; health is slice 04's (README → Cut or merged) | `MIG/V225__*.sql:73-75`; `W/module/ExternalModuleReconcileScheduler.java:43-60` |
| An upgrade that re-enabled a disabled module, a failed upgrade retried as an install, a failed install re-`POST`ed as `NO_OP`, disable and enable turning a failed install `ACTIVE` | reference bugs, fixed by C21–C23 (§3 changes) | `ES:289`, `ES:188`, `:258`, `ES:126-128`, `ES:177-184` |
| An uninstall without a plan hash that removed nothing, and an apply that re-decided | C27–C29: the digest binds the removals | `MC:301-316` |
| A duplicate install answered `500` | C30 | `MC:346-349` |
| `/kelta/v1/lifecycle` and the v1 notice body with `settings: null` | C22, Annex C (`/lifecycle` under the base URL); settings are slice 04's | `HC:47`, `:127-149`; `ES:283-284` |
| Per-install settings objects | slice 04 (README → Cut or merged) | `MIG/V221__*.sql:20` |
| A package of any type but collections and fields (flows, approval processes, users, layouts, pages, menus, list views, validation rules, picklists, reports, dashboards) | C7's allowlist: a packaged flow or process runs as its author, and users are identities. Today's module packages hold collections and fields only (prod: 15 collections, 35 fields). Later slices add the types they give behavior | `W/service/PackageImportService.java` (its type switch); prod `module_provisioned_resource` by type |
| Package grant rows on the tenant's profiles | C7: the admin grants a module's permissions after the install, in setup, so the consent never hides who gets access | — |
| `BASE_URL_MISMATCH`: an upgrade could not move the module to another base URL | C25 bounds every upgrade by the applying admin's grants, which keeps the protection, and lists the base URL change as a widening | `PL:57`, `:278-281` |
| The `uninstalled` notice sent while the principal could still get a token | C22, C29: it is sent after the commit that retires the principal, with no token. `removeData` in it is informational: the module's copies outside the platform are its own to delete, and the uninstall plan removes its data inside the tenant | `ES:202-209` |
| `KEEP_HAS_DEPENDENTS` (layouts, notes, history) | C27 covers it: record history counts as data (`has-data`), and a layout or view is a surviving row with a restricting edge (`in-use`) | `UN:39-40` |

## 5. Open questions

None for Craig. Q1 and Q2 settle the product calls. Design calls this spec makes, open to review:

- **D1. Plans and applies are operations, not a `POST` or `DELETE` of `tenant-modules`.** An install
  carries consent to a digest, and an uninstall carries destructive consent, so neither is a plain
  create or delete. Spec p2/31's shape (a plan resource that is never stored, an apply resource
  that is the log) is the one an admin and a CLI already know, and one apply route serves all three
  operations.
- **D2. An allowlist of types, written as the consenting admin or the module host.** Spec p2/31
  writes as the caller so the caller's authority bounds the tree. A module package is the same
  case: the admin is the one deciding. Read-only catalogs need a platform writer, because no user
  writes them, and that writer's scope is closed. The `moduleWrite` attribute keeps which types a
  module may extend as data, and a type nobody marked is refused. An open set would let a package
  carry automation that runs with the admin's authority, which the consent cannot describe.
- **D3. Notices on the job queue, one job per install at a time.** A queue job is inserted in the
  apply's transaction, so there is no outbox hop to lose, and the queue already has leases,
  backoff, timeouts and per-tenant fairness (spec p3/01). Ordering per install is the notice rows
  and a chain: each settle enqueues the next notice, so no job waits inside a worker slot. kn-jobs
  needs no change. Slice 05's event deliveries are work consumers, because they fan out from
  streams that exist.
- **D4. No consent narrowing.** The admin approves all of the version's grants or none (spec p4/02
  C15a). A narrowed install would look healthy while calls failed.
- **D5. Unsupported lists block the install.** An install whose actions, subscriptions, routes or UI
  nothing runs yet would pass consent for work that never happens, and a later slice would then
  turn it on without consent. Each slice lifts its own blocker.
- **D6. Installs are not in the config tree in Phase 4.** An install is a person's consent, per
  environment, to a version fetched by URL, and it creates a principal. A tenant tree that uses a
  module's rows (a view placing its component, a flow calling its action) resolves only where the
  module is installed: a plan elsewhere answers `REFERENCE_UNRESOLVED` naming the module's row.
  Promoting installs through git (a `tenant-modules` tree type applied under spec p2/31 R50's
  person-approved digest) is a later slice if tenants need it.
- **D7. A downgrade is refused.** Module data migrations run forward. Rolling back is a new version.
- **D8. An install keeps its version after a withdrawal.** Withdrawal stops new installs and upgrades
  (spec p4/01). Breaking running installs is the operator's decision, by an upgrade or an uninstall,
  not a side effect. So an apply that read the version before a concurrent withdrawal committed
  may still commit: that install is the same as one that committed a moment earlier, and the
  withdrawal stops every apply that reads after it. Locking the platform's version row from a
  tenant apply would couple tenants for no gain.
- **D9. Every upgrade is bounded by the applying admin.** A narrower rule (only widened grants)
  lets an admin without a module's grants move its token to a host of the admin's choosing. An
  admin who could not install a version cannot upgrade to it. A module whose grants exceed every
  remaining admin's is upgraded after an admin is granted them, the same as a fresh install.

Hand-offs to other slices (each slice's spec answers its own):

- **X1. Slice 04** adds the `actions` and `jobs` contributors, `health`, and enforcement of the
  consented `egress` and `credentials`. It calls only `active` installs and reads their consented
  egress hosts and credential reads from the install's last apply. Its credential read of a
  disabled install is refused.
- **X2. Slice 05** adds the `subscriptions` contributor. Its consumer delivers only to `active`
  installs.
- **X3. Slice 04** adds module setting definitions and fills the plan's `settings` section with
  them and the tenant's values.
- **X4. Slice 06** adds the `module-routes.json` contributor (spec [p4/06](06-module-routes.md) C5,
  C7; amended there): the install's `tenant_module_route` rows, not `edge_route` rows, written by
  install and upgrade and deleted by uninstall. Enable and disable write no rows: only `active`
  installs' routes are served, so disable stops them at once.
- **X5. Slice 07** adds the `provides` contributor, `PORT_CONFLICT`, and brokering. Its port call
  needs both installs `active`.
- **X6. Slices 08 and 14** add the `ui` contributor for `platform`-source and `tenant`-source
  versions. The consent's `ui.runs` tells which.
- **X7. Slice 09** builds the pages from these resources: the plan's sections, the consent dialog
  (flags, disclosures, `widened`) and the apply log.
- **X8. Spec p2/20 annex step 3** (export's package check) compares a module's package rows with the
  stored version of the install, not with core's binary. `core_metadata::packaged` (reset,
  `packageUpdate`, safe mode) reads an installed module's package document from its stored
  version.
- **X9. Phase 7** (`kn-migrate-from-kelta`): today's `tenant_module` rows become installs of fetched
  versions. Today's `module_provisioned_resource` rows become `package_resource` rows, `CREATED` or
  `ADOPTED`, with the current content hash. The migration writes no consent record; the first
  upgrade asks for one.

## 6. Test map

### Black-box (`acceptance/modules/tests/install-consent.spec.ts`, `forSlice('p4/03')`)

The cases serve module versions from the suite's module fixture (`support/modules.ts`
`publishModule`), fetch them by URL (spec p4/01), and install them through `support/installs.ts`,
which this slice fills. A module with a base URL answers its notices from a handler the case gives.

| Rule | Test |
|---|---|
| R1, C2, C5 | `install-consent.spec.ts › a plan lists the grants, egress hosts, credential reads and package steps and writes nothing` |
| C2, C13 | `install-consent.spec.ts › a plan is not stored and its id is its digest` |
| C1, C3 | `install-consent.spec.ts › the install resource takes only enabled, and plans and applies are its only writers` |
| R18, C4 | `install-consent.spec.ts › a member cannot plan, apply or change an install, and anonymous is 401` |
| C4 | `install-consent.spec.ts › a personal access token may plan and disable but not install, enable or uninstall` |
| C2 | `install-consent.spec.ts › a distribution version is not a tenant install` |
| C2, C6, C10, C12 | `install-consent.spec.ts › an upgrade to another module, an unresolved reference, an unsupported list and a missing port are refused` (every contributor is built since spec p4/14, so the UI case asserts the `ui` contributor's `MODULE_UI_INVALID` `DESCRIPTOR_MISSING` at `/ui`) |
| C4, C9 | `install-consent.spec.ts › an unknown or ungrantable name, and a write on a system collection, are blockers at their pointers` |
| C9 | `install-consent.spec.ts › a field hidden from the admin must be hidden from the principal` |
| C8, C9 | `install-consent.spec.ts › an adopted collection is the tenant's, so the consent bound applies to it` |
| C7 | `install-consent.spec.ts › a package of a system collection or of record data is not allowed` |
| C7 | `install-consent.spec.ts › a module permission outside its rules, a package flow and a package grant row are blockers` |
| C8 | `install-consent.spec.ts › a row another package owns is a conflict` |
| R3, C14 | `install-consent.spec.ts › an apply with another digest is PLAN_STALE with the current one` |
| R2, C14 | `install-consent.spec.ts › an apply of a blocked plan is PLAN_BLOCKED` |
| R5, R6, C3, C14, C16, C17 | `install-consent.spec.ts › an install creates the install, its principal, its package rows and its consent record` |
| R5, C8, C27 | `install-consent.spec.ts › an existing tenant collection is adopted, never changed, and kept at uninstall` |
| R4, C30 | `install-consent.spec.ts › a second install of the module is refused, and two concurrent applies install it once` |
| R7, C21, C22 | `install-consent.spec.ts › the installed notice carries the principal token and the install turns active on 2xx` |
| C21, C22 | `install-consent.spec.ts › a module without a base URL is active at once and gets no notice` |
| C22 | `install-consent.spec.ts › a module that is down gets its notice retried` |
| R7, R9, C21, C23 | `install-consent.spec.ts › a refused notice leaves the install failed, and enable retries it` |
| R8, C23 | `install-consent.spec.ts › disable is immediate and sends a disabled notice without a token` |
| C23 | `install-consent.spec.ts › enable reruns the consent bound and refuses a caller who no longer holds a grant` |
| R10, C24 | `install-consent.spec.ts › an upgrade updates unedited rows and keeps the tenant's edits` |
| C24 | `install-consent.spec.ts › an upgrade deletes an unedited row it drops and orphans an edited one` |
| R11, C25 | `install-consent.spec.ts › a widening upgrade is flagged, and the old grants hold until it applies` |
| C25, D9 | `install-consent.spec.ts › every upgrade is bound by the applying admin's grants` |
| R12, C26 | `install-consent.spec.ts › a downgrade is a blocker and the same version is an empty plan` |
| C21, C24 | `install-consent.spec.ts › an upgrade of a disabled install keeps it disabled and holds its notice` |
| R13, C27 | `install-consent.spec.ts › the uninstall plan lists what is removed and what stays` |
| C28 | `install-consent.spec.ts › removing the module's data needs allowDestructive` |
| R14, R15, C29 | `install-consent.spec.ts › uninstall removes the package rows, retires the principal and sends a tokenless uninstalled notice` |
| C26 | `install-consent.spec.ts › a stored version an install uses cannot be deleted` |
| C26 | `install-consent.spec.ts › a withdrawn registry version cannot be installed and keeps serving its installs` |
| C31 | `install-consent.spec.ts › each lifecycle change is audited` |
| C1 | `install-consent.spec.ts › tenant B sees none of tenant A's installs or applies` |

Client-visible codes with no black-box case, and why: `QUOTA_EXCEEDED` (C20) needs 25 installs or
a platform tier change; `SCHEMA_BUSY` (C14) needs a held lock; `MODULE_PORT_IN_USE` (C29) needs a
tenant provider, which slice 07 builds. Each has its internal test below.

### Internal (unit and integration tests)

As built (B10). The integration tests are kn-core `authz_it::module_installs::*`: they need core's
router, authorization, settings, outbox, NATS and a module server (B3).

| Rule | Test | Where |
|---|---|---|
| C1 | `kn_core::authz_it::module_installs::the_install_table_holds_its_invariants` (one install per module, both version foreign keys restrict, exactly one version column, `principal_id` not null, `status` one generated column); `kn_core::routes::tests::route_table` (the `PATCH` and the two `POST` routes, the apply route `session-only`) | kn-core integration |
| C2, C13 | `core_modules::plan::tests::digest_vectors` (kn-protocol `module-plan-vectors.json`), `::the_assembly_builds_each_vectors_input`, `::counts_and_warnings_are_not_in_the_digest`; `kn_core::authz_it::module_installs::a_plan_writes_nothing` (no row, history, outbox or cache change) | kn-core |
| C3 | `core_modules::plan::tests::requests_name_what_their_operation_needs` | kn-core |
| C4 | `kn_core::authz_it::module_installs::apply_and_enable_need_oidc_and_disable_admits_a_pat`; `kn_edge_core::authz::tests::pat_and_missing_amr_are_refused_on_session_only` (existing, for the apply route) | kn-core, kn-edge |
| C6, C7 | `core_modules::plan::tests::module_permission_names_carry_the_module_prefix`, `::module_permissions_have_no_data_actions_or_copies`, `::decisions_name_the_engine_actions`, `::host_types_are_the_catalogs` (B2); `core_metadata::pipeline::tests::module_host_writes_nothing_else`; `core_model::registry::tests::core_permission_names_hold_no_double_underscore` | kn-core |
| C7, C15, C16, C17 | `kn_core::authz_it::module_installs::an_install_writes_package_principal_history_and_one_notice` (history `change_source` `APPLY` and `apply_id`, user rows as the admin and host rows as `MODULE_HOST`, provenance `module:<id>`, the principal created with the consented grants) | kn-core integration |
| C8, C24 | `core_modules::plan::tests::decisions_name_the_engine_actions`, `::apply_counts_group_kept_rows`; `core_modules::installs::grants::tests::own_package_permissions_are_exempt` | kn-core |
| C9 | `core_modules::installs::grants::tests::consent_bound_system_object_and_field_rules`, `::data_actions_cover_object_grants`, `::own_package_permissions_are_exempt`, `::grantable_rule_reads_write_permission_and_data_actions`, `::stored_grants_are_in_fixed_order`; `core_authz::service_grants::tests::service_grants_compile_only_while_grantable` | kn-core |
| C10, C11 | `core_modules::contributors::tests::unsupported_lists_are_blockers_naming_the_list` (hooks, validators and `wasmComponents` until p4/11, B9), `::contributors_run_in_order_for_each_operation`, `::egress_and_credentials_are_consent_items`; `core_modules::plan::tests::egress_lists_the_base_url_host_first_once`, `::credentials_missing_are_warnings` | kn-core |
| C12 | `core_modules::plan::tests::required_port_needs_an_enabled_or_distribution_provider` | kn-core |
| C14 | `kn_core::authz_it::module_installs::applies_recompute_under_the_locks_and_install_once` (`PLAN_STALE` with the current digest, `MODULE_ALREADY_INSTALLED`), `::a_late_failure_rolls_the_whole_apply_back` (a failure after the package's DDL leaves no row and no table), `::a_held_tenant_guard_bounds_the_apply_and_the_toggle` (`SCHEMA_BUSY`) | kn-core integration |
| C18 | `core_modules::status::tests::bindings_run_for_active_and_pending_only` (the seam p4/11 writes the bindings through, B9) | kn-core |
| C19 | `kn_core::authz_it::module_installs::disable_and_enable_send_their_notices_in_order` (a config event per change and per settle, `changedFields`) | kn-core integration |
| C20 | `kn_core::authz_it::module_installs::module_installs_quota` | kn-core integration |
| C21 | `core_modules::status::tests::derivation_table` (every combination of `enabled`, `lastError`, `baseUrl`, `acknowledgedVersion`), `::the_column_is_this_expression`; `kn_core::authz_it::module_installs::a_refused_installed_notice_fails_the_install` | kn-core |
| C22 | `core_modules::installs::notices::tests::the_body_is_annex_c_and_the_row_carries_what_the_call_needs`, `::judged_maps_answers_and_call_errors`, `::only_installed_upgraded_and_enabled_carry_the_token`, `::last_errors_name_annex_d_codes`, `::the_job_timeout_covers_the_call_and_the_settle`; `kn_core::authz_it::module_installs::transient_answers_retry_until_max_attempts`, `::a_refused_installed_notice_fails_the_install`, `::disable_and_enable_send_their_notices_in_order` | kn-core |
| C23 | `kn_core::authz_it::module_installs::disable_and_enable_send_their_notices_in_order` (disable suspends and needs no module; a repeated enable changes nothing), `::a_held_tenant_guard_bounds_the_apply_and_the_toggle` (the toggle takes the tenant guard under `config.apply.lock-timeout-ms`, B4) | kn-core integration |
| C24, C25 | `core_modules::plan::tests::widening_table` (each widening kind), `::source_change_widens`, `::base_url_origin_change_widens`, `::ui_widens_when_its_bundle_changes`; `kn_core::authz_it::module_installs::an_upgrade_widens_and_sets_the_grants` | kn-core |
| C26 | `kn_core::authz_it::module_installs::an_uninstall_retires_the_principal_and_frees_the_version` (`MODULE_VERSION_IN_USE` with `meta.tenantModule`, then `204`) | kn-core integration |
| C27, C28 | `core_modules::uninstall::tests::removal_reasons` (adopted, modified, unverifiable, has-data, in-use; the fixed point), `::a_cascade_member_in_use_keeps_its_root`, `::a_refusal_outside_the_package_is_stuck`, `::rows_outside_the_package_are_never_kept_for_data`, `::history_counts_as_data`; `core_config::plan::tests::bundles::a_module_package_removal_takes_its_grant_rows` (B6); `kn_core::authz_it::module_installs::an_uninstall_keeping_data_removes_an_empty_collection_and_the_permission` | kn-core |
| C29 | `kn_core::authz_it::module_installs::an_uninstall_retires_the_principal_and_frees_the_version` (removals as each type's writer with the apply id, grants cleared to `API_ACCESS`, the principal retired, consent records kept, `uninstalled` without a token); `MODULE_PORT_IN_USE` waits for slice 07 (B8) | kn-core integration |
| C30 | `kn_core::authz_it::module_installs::applies_recompute_under_the_locks_and_install_once` (two concurrent applies: `201` and `409 MODULE_ALREADY_INSTALLED`, B5) | kn-core integration |
| C31, C32 | `kn_core::authz_it::module_installs::*` (each change audited; `tenant-module.apply-refused` best effort); `core_modules::metrics::tests::module_metrics_have_no_tenant_label` | kn-core |
| C33 | `core_settings::seed::tests::module_notice_settings_are_guards` | kn-core |

## 7. Contracts touched

kn-protocol:

- `openapi/core/modules.yaml`: `GET /api/tenant-modules`, `GET|PATCH /api/tenant-modules/{id}`,
  `POST /api/tenant-module-plans`, `POST|GET /api/tenant-module-applies`, `GET
  /api/tenant-module-applies/{id}` (`x-kn-caller: admin`). Schemas
  `schemas/modules/tenant-module.v1.schema.json`, `tenant-module-plan.v1.schema.json`,
  `tenant-module-apply.v1.schema.json` (Annexes A, B).
- `schemas/modules/module-plan-vectors.json`: plans and their digests (C13), with the caller-bound
  blockers left out. `scripts/module-plan-vectors.test.mjs` recomputes them.
- `module/openapi.yaml` (the v2 text slice 01 lands): `POST /lifecycle` (Annex C), the answers and
  what each one does (C22). The draft's `/kelta/v2/lifecycle` path and its `settings` and
  `purgeData` members are cut.
- `schemas/modules/lifecycle-notice.v1.schema.json` (Annex C).
- The `collection-definitions` schema: `moduleWrite` (`user` | `host`, absent by default). Core's
  `collections` and `fields` definitions set `user`, and `permissions` sets `host` (C7).
- System collection definitions `tenant-modules` (`readOnly`) and `tenant-module-applies`
  (`readOnly`, `kind: log`), both `readPermission: [VIEW_SETUP]` (C1, C3).
- The `permissions` catalog seed: `serviceGrantable: false` on `MANAGE_MODULES`,
  `CUSTOMIZE_APPLICATION`, `MANAGE_GROUPS` and `MANAGE_SHARING` (C4). C9's derived rule needs no
  seed.
- `schemas/events/event-types.v1.yaml`: C31's rows (category `module`).
- `errors.yaml` (Annex D): `MODULE_ALREADY_INSTALLED`, `MODULE_ID_MISMATCH`,
  `MODULE_VERSION_WITHDRAWN`, `MODULE_VERSION_IN_USE`, `MODULE_CONSENT_NEEDS_SESSION`,
  `MODULE_ENABLE_BLOCKED`; the blocker and warning codes; the notice codes.
- Settings: Annex E's definitions in core's package, and the quota `quota.module-installs`.
- Route rows (kn-core's package): `core.tenant-modules` (the `PATCH`), `core.tenant-module-plans`,
  `core.tenant-module-applies` (`POST` tagged `session-only`); the reads are the generic record
  routes. Each has spec p2/31 R44's
  `maxBodyBytes` and `timeouts`. The apply route's total timeout covers
  `config.apply.deadline-seconds`.
- The job queue kind `modules.lifecycle-notice` (kn-core's, not a `job-types` entry: it has no
  schedule and no run row), and the table `tenant_module_notice` (C22).

## 8. Docs to update

- kn-core `CLAUDE.md` (crate map: `core-modules`' install, plan, contributors and notices; security
  paths), `docs/modules.md` (install, consent, upgrade, uninstall, notices, contributors),
  `docs/runbooks/modules.md` (new: a failed install, a stuck notice, an uninstall that keeps rows),
  `docs/errors.md`.
- kn-dev `CLAUDE.md`: rule 10 already lists this slice's paths (kn-core's authz and module-host
  paths: `crates/core-authz/`, `crates/core-modules/`, `crates/core-api/src/modules/`,
  `crates/core-wasm/`), so it does not change. kn-core's `.github/CODEOWNERS` covers `crates/core-modules/`, `crates/core-authz/` and
  `crates/core-metadata/src/actor.rs`. Specs p4/02 and p4/11 add `crates/core-api/src/modules/` and
  `crates/core-wasm/`; this slice's kn-core PR adds either line that is still missing.
- `acceptance/modules/README.md`: the status line and the inventory table. `support/installs.ts` and
  `support/wasm.ts` follow this spec's routes (this PR).
- Spec p2/31 (a pointer: module applies write `apply_id` and are logged in `tenant-module-applies`),
  spec p2/36 (C5's module uninstall uses `provenance::removal`, here C27), spec p4/01 C16 (the
  `DELETE` refusal's `meta`).
- Changes in this PR to merged specs: spec p4/02 X2 (the `disabled` and `uninstalled` notices are
  sent after the commit that suspends or retires the principal, C22; the bound applies at
  install, enable and every upgrade, C9) and spec p4/11 → Bindings (a failed install's settle
  deletes the rows too, C21).
- `inventory/features.yaml`: `core.modules.install-plan` gets this slice's tests; it turns green
  when this slice is built. `core.modules.registry` stays yellow until slice 09. Spec p4/02's rows
  `core.modules.signing-jwks` and `core.modules.service-principals` turn green once their †
  cases run.
- [`README.md`](README.md): row 03's Spec link.
- This status line.

## Annex A — Resources

```json
{
  "jsonapi": { "version": "1.1" },
  "data": {
    "type": "tenant-modules",
    "id": "0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b",
    "attributes": {
      "moduleId": "acc-example",
      "name": "Example",
      "version": "1.1.0",
      "tier": "tenant",
      "source": "tenant",
      "origin": "fetched",
      "url": "https://modules.example.com/example/1.1.0/kn-module.json",
      "baseUrl": "https://modules.example.com/example/api",
      "enabled": true,
      "status": "active",
      "lastError": null,
      "acknowledgedVersion": "1.1.0",
      "noticeSequence": 3,
      "deliveredSequence": 3,
      "grants": {
        "system": ["API_ACCESS"],
        "objects": [{ "collection": "invoices", "actions": ["read", "create", "edit"] }],
        "fields": [{ "collection": "invoices", "field": "notes", "visibility": "HIDDEN" }]
      },
      "installedAt": "2026-11-11T12:00:00Z",
      "upgradedAt": "2026-11-12T09:30:00Z",
      "updatedAt": "2026-11-12T09:30:02Z"
    },
    "relationships": {
      "moduleVersion": { "data": { "type": "module-versions", "id": "0193f5a2-…" } },
      "principal": { "data": { "type": "users", "id": "0193f5b0-…" } },
      "installedBy": { "data": { "type": "users", "id": "0193e000-…" } },
      "lastApply": { "data": { "type": "tenant-module-applies", "id": "0193f5c1-…" } }
    },
    "links": { "self": "/tenant-a/api/tenant-modules/0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0b" }
  }
}
```

`grants` is the principal's current grants, `API_ACCESS` included. The name, tier, source, origin,
URL and base URL are the installed version's. `status` is C21's generated column. Every attribute
but `enabled` is read-only.

The plan and apply request body:

```json
{
  "data": {
    "type": "tenant-module-applies",
    "attributes": {
      "operation": "upgrade",
      "planDigest": "…64 hex…",
      "allowDestructive": false
    },
    "relationships": {
      "tenantModule": { "data": { "type": "tenant-modules", "id": "0193f5b0-…" } },
      "moduleVersion": { "data": { "type": "module-versions", "id": "0193f6d4-…" } }
    }
  }
}
```

A plan request has type `tenant-module-plans` and no `planDigest` or `allowDestructive`.
`removeData` (uninstall only) is an attribute of both.

A `tenant-module-applies` row: `operation`, `moduleId`, `fromVersion` (null for an install),
`toVersion` (null for an uninstall), `manifestSha256` and `packageSha256` (the target version's, or
the removed one's), `planDigest`, `widened` (Annex B's array, `[]` when nothing widened),
`removeData`, `allowDestructive`, `grants` (the consented grants), `egress`, `credentials`,
`capabilities` (each `{kind, key}`), `counts` (`create`, `update`, `adopt`, `delete`, `keep`,
`orphan`), `createdAt`. Relationships: `actor` (`users`), `tenantModule` and `moduleVersion`. A
relationship whose target is gone (an uninstalled install, a deleted version) keeps its `data` and
adds `meta: {"exists": false}`, so the record keeps naming what was consented to. One type,
`module-versions`, covers both stores, as in spec p4/01; `meta.source` (`tenant` or `platform`)
says which.

## Annex B — The plan document

```json
{
  "data": {
    "type": "tenant-module-plans",
    "id": "…the digest…",
    "attributes": {
      "operation": "install",
      "digest": "…64 hex…",
      "moduleId": "acc-example",
      "fromVersion": null,
      "toVersion": "1.0.0",
      "empty": false,
      "consent": {
        "grants": {
          "system": [{ "name": "API_ACCESS", "setupGrade": false, "dataWide": false, "own": false }],
          "objects": [{ "collection": "invoices", "actions": ["read", "create"], "own": true }],
          "fields": []
        },
        "capabilities": [
          {
            "kind": "hook",
            "key": "stamp",
            "runtime": "wasm",
            "collections": ["invoices"],
            "events": ["beforeCreate"],
            "reads": ["customers"],
            "writes": ["note"],
            "guestWritable": false,
            "disclosure": "This module's messages may include what it reads from: customers."
          }
        ],
        "egress": ["modules.example.com:443"],
        "credentials": [{ "key": "stripe", "type": "api-key", "present": false }],
        "requires": [{ "port": "notify.send", "version": 1, "optional": false, "provider": "kn-notify" }],
        "ui": null,
        "widened": []
      },
      "package": {
        "steps": [
          { "action": "create", "type": "collections", "key": "invoices", "decision": "create" },
          { "action": "create", "type": "permissions", "key": "MANAGE_INVOICES", "decision": "create" }
        ],
        "adopted": [],
        "kept": [],
        "dataStays": null
      },
      "access": [],
      "destructive": [],
      "blockers": [],
      "warnings": [{ "code": "CREDENTIAL_MISSING", "detail": "No credential named stripe yet", "pointer": "/credentials/0" }],
      "settings": []
    }
  }
}
```

`own: true` marks a grant on a permission or collection this install owns: one this plan creates
or this install created, never an adopted one (C8). An upgrade's `widened` holds `{kind, pointer,
before, after}` per widening (C25); `kind` is `system`, `object`, `field`, `capability`, `egress`,
`credential`, `requires`, `ui`, `baseUrl` or `source`. An uninstall's `package.kept` holds `{type,
key, reason}`, `dataStays` is `{collections: [names kept for their data], note}`, and a
collection's removal step adds `records` (a count, or `null` for a caller who cannot read it,
C28).
`ui` is `{sha256, runs: "same-origin" | "isolated", components, disclosure}` or null; `components` lists each module component's `key`, `displayName` and `placements`, and `disclosure` is spec p4/08 C2's sentence for `same-origin` (spec p4/08 C2). For `isolated`, `disclosure` is spec [p4/14](14-isolated-module-ui.md) C17's sentence.

## Annex C — The lifecycle notice

`POST {baseUrl}/lifecycle`, through spec p4/02's call client, `Content-Type: application/json`,
`Idempotency-Key: <notice id>`.

```json
{
  "event": "upgraded",
  "noticeId": "0193f5d0-…",
  "sequence": 3,
  "installId": "0193f5b0-…",
  "tenantId": "0193e000-…",
  "moduleId": "acc-example",
  "version": "1.1.0",
  "fromVersion": "1.0.0",
  "enabled": true,
  "removeData": null
}
```

- `event` is `installed`, `upgraded`, `enabled`, `disabled` or `uninstalled`. `fromVersion` is set on
  `upgraded`. `removeData` is set on `uninstalled`. It is informational: the principal is retired
  and the notice has no token, so the module can act only on its own copies outside the platform.
- The principal token (`Kn-Access-Token`, spec p4/02 C21) is sent with `installed`, `upgraded` and
  `enabled` only.
- A module applies a notice whose `sequence` is higher than the last it applied for the install, and
  answers `2xx` to one it already applied. `Idempotency-Key` repeats on a retry.
- Answers: `2xx` acknowledges. `408`, `425`, `429`, `5xx`, a timeout or no connection is retried.
  Any other status refuses. The body of the answer is not read.

## Annex D — Error, blocker and warning codes

| Code | Status | When |
|---|---|---|
| `MODULE_ALREADY_INSTALLED` | 409 | an install of a module the tenant has (`meta.tenantModule`) |
| `MODULE_ID_MISMATCH` | 422 | an upgrade to another module's version |
| `MODULE_VERSION_WITHDRAWN` | 409 | an install of, or upgrade to, a withdrawn registry version |
| `MODULE_VERSION_IN_USE` | 409 | `DELETE` of a version an install uses |
| `MODULE_CONSENT_NEEDS_SESSION` | 403 | an apply, or an enable, without a signed-in session |
| `MODULE_ENABLE_BLOCKED` | 409 | enable whose checks fail (`meta.blockers`) |
| `READ_ONLY_COLLECTION` | 403 | kn-core's code: a generic write to `tenant-modules` or `tenant-module-applies` |
| `TIER_NOT_ALLOWED` | 422 | spec p4/01's code: a `system`- or `platform`-tier version |
| `PLAN_STALE`, `PLAN_BLOCKED`, `DESTRUCTIVE_NOT_ALLOWED`, `SCHEMA_BUSY`, `QUOTA_EXCEEDED` | spec p2/31, p2/06 | as there |

Blockers (in `blockers`; an apply answers `409 PLAN_BLOCKED` with them in `meta.blockers`):
`CONSENT_EXCEEDS_CALLER`, `PERMISSION_UNKNOWN`, `PERMISSION_NOT_GRANTABLE`,
`SYSTEM_COLLECTION_WRITE`, `COLLECTION_UNKNOWN`, `FIELD_UNKNOWN`, `PACKAGE_TYPE_NOT_ALLOWED`,
`MODULE_PACKAGE_CONFLICT`, `MODULE_PERMISSION_NOT_ALLOWED`, `MODULE_CAPABILITY_UNSUPPORTED`, `PORT_UNAVAILABLE`, `MODULE_DOWNGRADE_NOT_ALLOWED`,
`MODULE_PORT_IN_USE`, `QUOTA_EXCEEDED`, `REFERENCE_UNRESOLVED`, `PACKAGE_ROW_INVALID`, and spec p4/11's `WASM_*` codes.

`PERMISSION_NOT_GRANTABLE` has `meta.reason` `catalog` or `system-write` (with `meta.collections`).

Warnings: `ADOPTED`, `KEPT_TENANT_EDIT`, `KEPT_TENANT_DELETE`, `ORPHANED`, `CREDENTIAL_MISSING`,
`PORT_UNAVAILABLE` (an optional port).

Notice codes on `lastError`: `MODULE_NOTICE_REFUSED` (`meta.status`), `MODULE_NOTICE_UNDELIVERED`
(the last attempt's reason).

## Annex E — Settings

| Key | Scope | Range | Default |
|---|---|---|---|
| `modules.notices.timeout-ms` | platform, guard | 500–30000 | 10000 |
| `modules.notices.max-attempts` | platform, guard | 1–12 | 8 |
| `modules.notices.backoff-seconds` | platform, guard | 1–60 (doubling per attempt) | 5 |
| `quota.module-installs` | spec p2/06 | 0–1000 | 25 |

## 9. Review

The reviewer bot's findings (kn-dev#512 comment 6811415444, review of d2e6ab4) and where each is
answered:

| Finding | Answer |
|---|---|
| B1 an adopted row reads as "the package's own", escaping the bound; adopted rows said to be updated | C8 (**own** = `CREATED` by this install; an adopted row is `keep` at every upgrade, `provenance.rs:155`, and stays the tenant's), C9 (only owned rows are exempt), C24, Annex B (`own`); tests `::only_created_rows_are_own`, `::adopted_rows_are_kept_at_every_upgrade`, `::adopted_rows_are_bounded`; black-box `an adopted collection is the tenant's, so the consent bound applies to it` |
| B2 a package writes every tree-writable type as the admin: flows and approvals run with the admin's authority | C7 inverted to an allowlist held as data (`moduleWrite: user \| host`, absent = `PACKAGE_TYPE_NOT_ALLOWED`; this slice seeds `collections`, `fields`, `permissions`; later slices name theirs); `flows`, `scheduled-jobs`, `approval-processes`, grant rows, profiles, settings and users refused; §4 row (prod packages hold collections and fields only); D2; test `::unmarked_types_are_refused`; black-box `a module permission outside its rules, a package flow and a package grant row are blockers` |
| B3 `MODIFY_ALL_DATA`, `CUSTOMIZE_APPLICATION`, `MANAGE_SHARING`, `MANAGE_GROUPS`, `MANAGE_APPROVALS` stay grantable and write system collections | C9's grantable rule, derived from data: no permission in a system collection's `writePermission` and none with write `dataActions` (`meta.reason: system-write`); C4 and §7 seed `serviceGrantable: false` on `MANAGE_MODULES`, `CUSTOMIZE_APPLICATION`, `MANAGE_GROUPS`, `MANAGE_SHARING` (code-gated); test `::grantable_rule_reads_write_permission_and_data_actions`; the black-box ungrantable case adds `MODIFY_ALL_DATA` |
| B4 widened-only bound plus a free base-URL change lets an admin redirect the principal token | C25 and D9 (C9 bounds every grant of the new version at every upgrade; a `baseUrl` origin change is a widening kind), §4 row (`BASE_URL_MISMATCH` replaced), Annex B (`kind`); tests `::every_upgrade_bounds_every_grant`, `::base_url_origin_change_widens`; black-box `every upgrade is bound by the applying admin's grants` |
| B5 a notice settle changes `status` without a config event | C19 (a settle that changes `acknowledged_version` or `last_error` emits the event in its transaction), C22; test `::config_event_on_every_change_and_status_settle` |
| M6 "waits for its predecessor" is no mechanism; queued notices at uninstall | C22 (notice rows in `tenant_module_notice`, one job per install at a time, each settle enqueues the next; uninstall supersedes earlier notices; rows carry their payload), D3 (kn-jobs unchanged), Annex E (8 attempts, 1–60 s backoff: within 12 minutes); tests `::one_job_per_install_at_a_time`, `::settle_enqueues_the_next`, `::uninstall_supersedes_earlier_notices`, `::notice_rows_carry_their_payload` |
| M7 what runs in `failed` and `pending`; every upgrade an outage | C21 (`active` once any version is acknowledged, so an upgrade keeps serving; the status table: `failed` and `disabled` run nothing and suspend the principal; a failed upgrade's state), C22 (the failing settle suspends and unbinds), C17, C18, C23 (the retry resumes); tests `::failed_suspends_and_unbinds`, `::upgrade_stays_active_while_its_notice_is_in_flight`; black-box refused-notice case checks the principal |
| M8 package grant rows never appear in the consent, and R11's grant-write authority is not admitted | C7 (a package writes no grant row: the admin grants the module's permissions in setup), C5 (`access` holds only an uninstall's cascades), §4 row, Annex D (`MODULE_GRANT_NOT_OWN` removed) |
| M9 `MODULE_HOST` has no closed scope; uninstall deletes user-type rows as the host; `change_source` | C7 (`MODULE_HOST`'s closed scope and its validator), C29 and C24 (removals as each type's writer: `user` rows as the uninstalling admin), C15 (`APPLY` comes from the apply, `pipeline.rs` stage 11); tests `::module_host_writes_nothing_else`, `::removals_written_as_their_types_writer`, `::history_is_apply_for_user_and_host_writes` |
| M10 counts vs the digest; history and files; dependents; counts disclosed | C13 and C28 (counts are display only, not in the digest; the apply removes the collection as it is; a count is `null` for a caller who cannot read the collection), C27 (record history is `has-data`; a layout or view is `in-use`), §4 row (`KEEP_HAS_DEPENDENTS`); tests `::counts_and_warnings_are_not_in_the_digest`, `::history_counts_as_data`, `::counts_hidden_from_callers_who_cannot_read` |
| M11 `meta.installs` and the install gauge read across tenants | C26 (a registry `MODULE_VERSION_IN_USE` has no count: the foreign key decides), C32 (the gauge cut; counters only); test `::registry_in_use_answers_without_a_count` |
| M12 consent facts never re-evaluated on catalog or tenant change | C9 (the Cedar bundle compiles a service grant only while grantable, so a catalog change withdraws it on every pod; `kn_module_grants_withheld_total`), C23 (enable reruns the grantable rule and `SYSTEM_COLLECTION_WRITE`), C11 (`*` discloses future collections; guest grants are the tenant's own change, shown at the next plan); tests `::service_grants_compile_only_while_grantable`, `::star_bindings_disclose_future_collections` |
| M13 module names can squat names a later core release adds | C7 (a module permission's name starts with `<MODULE_ID>__`; no core name holds `__`; module ids have no `_`); module collections are user collections, as a tenant's; tests `::module_permission_names_carry_the_module_prefix`, `::core_permission_names_hold_no_double_underscore`; the cases name permissions in their module's namespace |
| M14 collection or route model unclear; `filter[status]` on a value never stored | C1 (`tenant-modules` a `readOnly` system collection on the generic reads, so slice 09 binds to it; one dedicated `PATCH`; generic writes `403 READ_ONLY_COLLECTION`; `status` a stored generated column), C3 (applies as `config-applies`), §7, Annex D; test `::status_is_one_generated_expression`; black-box `the install resource takes only enabled, and plans and applies are its only writers` |
| M15 no case for the blockers; client-visible codes untested; a sleep; `widened` typed `true` | §6: black-box cases for B1, B2, B3, B4, C1's writes, `MODULE_ID_MISMATCH`, `REFERENCE_UNRESOLVED`, `MODULE_CAPABILITY_UNSUPPORTED`, `PORT_UNAVAILABLE` (blocker and warning), the `setupGrade` and `dataWide` flags; why `QUOTA_EXCEEDED`, `SCHEMA_BUSY` and `MODULE_PORT_IN_USE` stay internal; the sleep removed (a plan writes nothing, C2); `widened` is an array |
| m16 `dataWide` names permissions in code | C5 (`dataWide`: the catalog entry's `dataActions` is non-empty) |
| m17 citation errors; p4/02 X2 contradicts C22 | §6 (`kn_core::routes::tests::route_table`; `kn_edge_core::authz::tests::…` in `crates/kn-edge-core/src/authz.rs`), C3 (C31), C30 (a concurrent duplicate `500`, a sequential one `409`), §8 and spec p4/02 X2 changed in this PR (sent after the commit; the bound at install, enable and every upgrade) |
| m18 shape gaps | Annex A (`tenantModule` and `moduleVersion` relationships with `meta.exists`, `manifestSha256` and `packageSha256` on the apply row, `widened` typed), C13 (warnings and counts out of the digest), C1 and C14 (the install id assigned first, the principal before the install row, `principal_id NOT NULL`) |
| m19 the kill switch takes the full lock set | C23 (enable and disable take only the tenant guard and the install row; binding deletes and version bumps take row locks); test `::enable_and_disable_take_only_the_tenant_guard_and_the_row` |
| m20 the `uninstalled` notice's `removeData` | Annex C (informational: the module acts only on its own copies outside the platform), §4 row (sent after the principal is retired, with no token) |
| m21 withdrawal race; refusal order | C14 (4) (`MODULE_ALREADY_INSTALLED` and `MODULE_VERSION_WITHDRAWN` win over `PLAN_STALE`), C30, D8 (the withdrawal window accepted, with the reason); test `::recompute_refusals_win_over_plan_stale` |

Changes to other slices' contracts, for their owners:

- **p4/02:** X2 changed in this PR (above). The Cedar bundle compiles a `servicePrincipal`
  profile's grant only while slice 03's grantable rule admits it (C15 there).
- **p4/11:** the bindings exist for `active` and `pending` installs; a failing settle deletes them
  (→ Bindings, changed in this PR).
- **Slices 04–08:** each names its package types with `moduleWrite` (C7) and lifts its
  `MODULE_CAPABILITY_UNSUPPORTED` blocker. Slice 04 also adds its packaged permissions under the
  module prefix.

## Build notes

- **B1. Where the code is.** The status line first named `crates/core-api/src/modules/` for the
  routes. The handlers are kn-core `crates/core-modules/src/installs/api.rs`, beside the plan
  (`plan.rs`), the removals (`uninstall.rs`), the grants and the bound (`installs/grants.rs`), the
  notices (`installs/notices.rs`), the status (`status.rs`), the contributors (`contributors.rs`),
  the principal calls (`principals.rs`) and the counters (`metrics.rs`). Every response is the
  generic read of `tenant-modules`, `tenant-module-plans` or `tenant-module-applies`, so slice 09
  binds to the same documents. The p2/31 session of a module package is
  `crates/core-authz/src/package_apply.rs`, and C9's grantable rule and its compile are
  `crates/core-authz/src/service_grants.rs`.
- **B2. Host types.** `core_config::bundle::Installed.host_types` carries C7's `moduleWrite: host`
  types, so the engine writes those rows as `PlatformWriter::MODULE_HOST` and the rest as the
  applying admin, each with the apply's id (C15, C29). The set is the catalog's
  (`core_modules::plan::host_types`), not the version's files: an uninstall has no files, and an
  upgrade may drop a type's last row, and each removal must still run as the writer that created
  the row.
- **B3. Where the integration tests live.** As in spec p4/01 B8, they are kn-core
  `authz_it::module_installs::*`. A module call refuses a loopback or private address
  (`NeverLocal`), so the tests serve the module on the machine's own non-loopback address and
  resolve its name through the explicit seam `Wiring.module_lookup` (`call::egress_with` with a
  `SharedLookup`). Production wires the system resolver.
- **B4. C23's bounded guard.** The tenant guard had no bounded wait: behind a held apply or export, a
  toggle waited the whole statement limit and failed as a `500`. kn-sdk-rust v0.28.2 adds
  `TenantTx::export_write_guard_within` (kelta-io/kn-sdk-rust#77). Enable and disable take the
  guard `ROW EXCLUSIVE` under `config.apply.lock-timeout-ms` through core-authz
  `package_apply::tenant_guard`, and past it they answer `503 SCHEMA_BUSY` with `Retry-After` and
  change nothing. The install row's `FOR UPDATE` is not bounded on its own. Once the guard is held,
  only another toggle or a notice settle can hold the row, and only briefly.
- **B5. C30's `409`.** p2/31 R30 admits an apply only when the tenant's served bundle is at the
  authorization revision read under the locks. The second of two concurrent applies saw the
  first's revision before its `ConfigChanged` had compiled, so it answered `503`. The module apply
  admits through `config_plan::admit_converged`. It rolls the attempt back, waits for the bundle
  (`TenantAuthorization::at_least`, spec p2/14 → Read-your-writes across replicas) and admits
  again, within `config.apply.deadline-seconds`. The loser then recomputes and answers
  `409 MODULE_ALREADY_INSTALLED`, as C30 says. The config apply keeps p2/31's `503`.
- **B6. C27's grant cascade.** `profile-system-permissions.permissionName` restricts by design
  (spec p2/08: an entry a grant names cannot be deleted). A module's removed permission was
  therefore `in-use` by its own principal's grant and stayed. A module package's `Installed` sets
  `grants_follow`. core-config's plan then adds to the removed row's cascade members the grant rows
  (a `grants: true` collection's) that name it by a restricting reference. The apply deletes
  them as it deletes every cascade member, and the access section lists them as `removed`. A
  config bundle (spec p2/36) leaves `grants_follow` off and keeps the refusal.
- **B7.** `set_grants(principal, [])` keeps `API_ACCESS`, spec p4/02's floor, so an uninstalled
  principal holds only that, and then it is retired.
- **B8.** `MODULE_PORT_IN_USE` (C29) has no code and no test. No tenant install provides a port
  until slice 07 builds `provides` (C10).
- **B9. Wasm seams for p4/11.** A version that declares hooks, validators or `wasmComponents` has
  the blocker `MODULE_CAPABILITY_UNSUPPORTED` (`contributors::unsupported`), so C11's checks have
  nothing to check yet. C18's rule that bindings run only for an `active` or `pending` install is
  `Status::runs_bindings` (kn-core `status::tests::bindings_run_for_active_and_pending_only`). The
  binding rows that read it are p4/11's.
- **B10. Test map.** §6's internal names were the extractor's. The table there now lists the
  built tests by rule. Two older kn-core tests follow this slice's changes:
  `authz_it::lifecycle_builds::actual_replica_dispatchers_…` waits for the loader's profile read
  by its text, which now selects `service_principal` (C9). `records_it::retention::each_predicate_uses_its_index`
  plans with `retention.batch-size`'s minimum. With a batch of 1000, above the versions the history
  cap pass estimates in a new tenant, a sort of them costs about the same as the index walk. This
  slice's seed rows tipped the planner to the sort. A sweep's batch is far below a real tenant's
  rows, as the minimum is below a new tenant's.
- **B11. Two black-box cases corrected.**
  - The C7 case's packaged collection definition is now complete. p4/01's structural check
    refuses a definition without `displayName` and `table` (`422 INVALID_PACKAGE`) before any
    plan sees the type.
  - The C25/D9 case's two module spaces are on the fixture's one origin, so `widened` is empty:
    C25 counts only an origin change. The case now checks that the bound still applies to an
    upgrade that widens nothing.
  - p4/02's `the users API shows the principal and refuses to edit it or its profile` first ran
    with this slice. It sent the platform admin's edits of tenant A's principal to the platform
    admin's own tenant, where the principal does not exist (`404`). A token reaches its own tenant
    only, so the platform admin now installs a module in its own tenant and is refused there
    (spec p4/02 C15: "by any caller, a platform admin included").
- **B12. How the cases ran.** The four files of the built Phase 4 slices
  (`install-consent.spec.ts`, `module-versions.spec.ts`, `platform-registry.spec.ts`,
  `service-principals.spec.ts`: 100 cases) ran with `KN_PHASE=4` and `OIDC_ISSUER` set through
  `acceptance/gate/env.sh kn-automation`, on a local all-in-one Phase 4 test stack. Its `kn` was
  built from this slice's kn-core (kelta-io/kn-core#228) and p4/02's `kn` wiring, with the module
  fixture on port 3389 through a forwarder container, because the host firewall drops 8443
  (acceptance/modules README → firewall). `env.sh` unsets `KN_SLICES`, so at `KN_PHASE=4` every
  Phase 4 slice counts as built: the module routes, module UI and wasm cases fail until their
  slices are built, and the run lists the four files. All 100 passed, none skipped, with
  `--retries=0`: p4/03's 37, p4/01's 47 and p4/02's 16.
