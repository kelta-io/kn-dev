# kn-core — agent guide

Shared rules for the whole platform: the root [`CLAUDE.md`](../CLAUDE.md). Read it first. kn-core
is the `kn-core/` directory of the kn-dev monorepo (spec ops/monorepo); git, CI and releases are
the root guide's (`.claude/docs/ci.md`, `.claude/docs/distribution.md`). This file adds what is
specific to kn-core. Paths below are relative to `kn-core/`; run cargo from the kn-dev root.

**Security paths** (`crates/core-authz/`, `crates/core-modules/`, listed in the root
`.github/security-paths.yaml`, which `scripts/codeowners.py` turns into `.github/CODEOWNERS`): human
review: the ruleset blocks the merge until a code owner approves (root `CLAUDE.md` rule 10). Spec p3/14
adds the webhook receiver (`crates/kn-core/src/webhooks.rs`, `crates/kn-core/src/webhooks/`) and the
verify-only capability `flows.webhook` (`crates/core-flows/src/webhooks/signature.rs`,
`crates/core-vault/src/capabilities.rs`, `crates/kn-core/src/vault/webhook.rs`). Spec p4/02 adds the
module signing keys (`crates/kn-core/src/module_signing.rs`, `crates/kn-core/src/module_signing/`,
`crates/kn-core/src/protection/module_keys.rs`) and `crates/core-identity-data/src/signin.rs`,
`users.rs` and `pats.rs` (the `SERVICE` rows, the sign-in lookup, PAT issuance). Spec p4/03 adds
the module installs (`crates/core-modules/src/installs/`, `plan.rs`, `uninstall.rs`,
`contributors.rs`), the package apply and held service grants (`crates/core-authz/src/package_apply.rs`,
`service_grants.rs`) and `PlatformWriter::MODULE_HOST`'s scope in `crates/core-metadata/src/pipeline.rs`.
Spec p4/06 adds the module routes: the routes file's checks and contributor
(`crates/core-modules/src/package.rs`, `contributors/routes.rs`, `routes.rs`), `tenant-modules` as
an authorization input (`crates/core-authz/src/loader.rs`, `tenant_edge.rs`, `runtime.rs`) and the
tenant document's `moduleRoutes` (`crates/kn-core/src/edge/internal.rs`). Its route proxy is
`crates/kn-core/src/module_routes.rs` and `module_routes/` (the checks before a route call, the
streams and the sockets), with the route call (`crates/core-modules/src/call.rs` `RouteCall`) and
the answer rules (`crates/core-modules/src/route_answer.rs`). Spec p4/08 adds a module's catalog
views (its `ui-views`, `ui-routes`, `ui-slot-assignments` and `ui-messages` rows) and the
module namespace admissions (`crates/core-authz/src/routes.rs`, `slots.rs`). Spec p4/09 (the modules
pages, seeded rows: `docs/modules.md` → The modules pages) adds the opt-in `package` member of
`module-versions` (`crates/core-modules/src/api.rs`) and `ownership` on `config-items`
(`crates/core-authz/src/config_api.rs`). Spec p4/07 adds the port broker
(`crates/core-modules/src/ports.rs`, `ports/`: `POST /{slug}/api/port-calls`, the consent check, the
provider's own token and the caller claim). Spec p4/16 retired module UI code (the bundle and
isolated file routes, `moduleBundles`, `isolatedModules`, the `ui` contributor and the
isolated-origin check of p4/08 and p4/14): a manifest `ui` member is `INVALID_MANIFEST`
(`crates/core-modules/src/manifest.rs`), and it adds `responseMode: stream` downloads to the route
proxy (`crates/kn-core/src/module_routes.rs`). Spec p4/12 adds the redirect answer of a module
route and the route claim's `ui` and `settings` (`crates/kn-core/src/module_routes.rs`,
`crates/core-modules/src/route_answer.rs`, `routes.rs`), `writableBy: module`
(`crates/core-metadata/src/writable_by.rs`, the clamp in `crates/core-authz/src/compiler.rs` and
`loader.rs`) and `moduleRoutes` in the UI manifest (`crates/core-api/src/ui_manifest.rs`):
`docs/modules.md` → Redirect answers, `docs/authorization.md` → Collections only their module writes.
Spec p4/13 adds `user-entitlements` and member quotas (`crates/core-metadata/src/quota/member.rs`,
`entitlements.rs`; `.claude/docs/settings.md` → Quotas and tiers → Member quotas) and, in
`crates/core-authz/` (`compiler.rs`, `loader.rs`, `read_scope.rs`), the one named exception to
owner scope: a row with no owner is readable by every reader of a collection whose owner says
`nullOwnerReadable` (core's package only).
Spec p4/13 adds `writableBy: modules` for core-package collections (`core_model::WritableBy`, the
loader's `all_module_writers`, `crates/core-authz/src/{compiler,loader,service_grants,records}.rs`),
the one-writer rule for `user-entitlements` (`crates/core-modules/src/contributors/permissions.rs`)
and the port broker's provider lookup by seed membership (`crates/core-modules/src/ports.rs`,
`MODULE_ID_RESERVED` in `api.rs`): `docs/authorization.md` → Core collections only modules write,
`docs/modules.md` → Where a provider is found.
The writer's rows: `crates/core-modules/src/entitlements.rs` (the `provider` stamp hook bound in
`crates/kn-core/src/wiring.rs`, and the contributor that deletes a module's `user-entitlements` rows
at an uninstall or a narrowing upgrade; `docs/authorization.md` → Core collections only modules write).

## Package map

P2.15 picklists: `core-model::picklists` owns strict option/dependency values and retirement rules;
`core-metadata::picklists` validates config/defaults and final merged record pairs;
`core-catalogs::filter` is the shared scalar/array operator and operand matrix consumed by
query grammar, SQL/memory evaluation and generated schema metadata. Global ConfigChanged
deliveries refresh immutable resolved user-definition options. See `docs/config-types.md`
and `docs/query.md`. Migration0017 adds the field source and shared tenant table.

| Crate | Owns | Spec |
|---|---|---|
| `crates/kn-core` | `service()` (the core `Service` value), `routes` (the core router), `cli` (`serve`/`migrate`), the `kn-core` binary | p1/01 |
| `crates/kn-core` | `schema` (`migrations/`, history `_kn_migrations_core`), `migrate` (the job and its post-migrate `steps()`), the `schema check` startup task | p1/02 |
| `crates/kn-core` | the outbox relay (background task), `outbox partitions` and `stream check` startup tasks, the `provision-streams` migrate step, `lifecycle` (NATS health, shutdown order), `outbox dead`, `streams sync` and `config refresh` commands | p1/05, p2/41 |
| `crates/core-outbox` | `Emitter`: builds, size-checks (slim rule) and enqueues every core event; `emit_record_changed` and the `RecordChanged` payload | p1/05 |
| `crates/core-events` | `emit_config_changed` / `emit_platform_config_changed`, and the `kn_nats::config` re-exports (`ConfigDispatcher`, `ConfigRegistry`, `ConfigDelivery`, `local_echo`) | p1/05 |
| `crates/core-formula` | Pure P2.16 native/WASM formula engine: opaque compiled handles, schema typing, explicit environment, exact decimal boundary, pinned tzdb and resource limits. No collection/query/check-route integration yet. See its README. | p2/16 |
| `crates/core-catalogs` | `document_schema` (shared document validator with local/external `$ref` resources and per-resource-set compiled regex reuse; cheap immutable document sharing, with attached resources isolated from the prepared base); `field_types`: `StorageType` (coerce, normalize, column type per storage type), `FieldTypeEntry`, `FieldTypeCatalog` (resolve a key or alias) | p1/03 |
| `crates/core-modules` | **security path** (CODEOWNERS), the module host's core. Spec p4/01: `manifest` (manifest v2: kn-protocol's schema, the cross-references, the source rules `TIER_NOT_ALLOWED`, `RUNTIME_NOT_ALLOWED`, `MODULE_ID_RESERVED`), `package` (the package document, check 1, no platform content in a tenant tier but a seeded version's `platform/setting-definitions.json`, kn-dev spec p8/21 C3, which `plan::items` leaves out of a tenant's items), `fetch` (the fetch-and-pin of a version through `kn-egress`: per-file timeouts and caps, the version's deadline and byte budget, no redirect, no compression, no ambient credential; `Slots`), `store` (the platform registry `module_version*` in a `PlatformTx`, a tenant's own `tenant_module_*` in its `TenantTx`; content-addressed blobs behind `ModuleBlobs`), `api` (`/{slug}/api/module-versions` and `/{slug}/api/admin/module-versions`: rate, quota, storage, slots, audit and `kn.config.module-versions.changed` through the outbox), `seed` (the embedded `metadata/modules/` and its checks), `settings` (the `modules.*` limits, read live). Spec p4/02: `ring` (`Purpose` `module-call` \| `principal-grant`, `State`, P-256 keys through `kn-jose`, the `kid` is the RFC 7638 thumbprint; `generate`, `seal`, `open` (the vault's platform envelope, slot `kn-core/module-signing-key`, credential = row id, binding `{kid, purpose}`; a public half or `kid` that differs is `KeyError::Mismatch`), `published` (`previous`: public half only)), `keys` (the `module_signing_key` and `module_signing_key_rotation` SQL: the purpose's advisory lock, `fill`, `rotate` (normal and emergency, `TooSoon`), `reseal`, `envelope_kid_counts`), `signing` (`Rings`: both rings in memory, loaded by the startup task `module signing keys` after a fill, changed only in its `ConfigChanged` handler for `module-signing-keys`; only `current`'s private key is kept), `call` (p4/02 C7–C12: `CallClient::send` signs each call with the `module-call` ring's `current` right before it goes, through `kn-egress` with the `net.egress.*` policy, no redirect, never a loopback or link-local address even when allowlisted (`NeverLocal`, the literal check); `target` refuses `MODULE_CALL_INVALID` (a base URL that is not normalized, a `.`/`..` segment, an encoded `/` or `\`, a URL that serializes differently from `htu`); `bind` makes `kn_jose::call::CallClaims`; `CallKind::uses_api` decides `Kn-Access-Token`), `token` (p4/02 C20, C22: `TokenClient`, the per-replica principal-token cache: RFC 7523 on kn-identity's `POST /internal/oauth2/token` with `KN_INTERNAL_TOKEN`, signed by the `principal-grant` ring; reused until half its lifetime, one request per install, deadline `modules.principal-token.timeout-ms`, 8 KiB cap; dropped on `kn.inval.principal.<userId>`, `reloaded`, the install's change and a `401`; nothing is cached until the invalidation consumer is subscribed). Spec p4/02 (C14–C18, C24, C25): `principals` (`Principals`: `create`, `set_grants`, `suspend`, `resume`, `retire` of an install's service principal, a `SERVICE` user on its own service profile; every write through the pipeline as `PlatformWriter::MODULE_HOST` in the install's `TenantTx`, audited `module-principal.*`; `docs/modules.md`, migration `0069_service_principals.sql`). Spec p4/03 (`docs/modules.md` → Installs, runbook `docs/runbooks/modules.md`): `plan` (the pure plan of an install, upgrade or uninstall: the package as a config tree, the module's checks beside the engine's, the consent and widenings, the steps, the digest (kn-protocol `module-plan-vectors.json`); `Assembly::finish` is the plan's and the apply's one computation), `installs` (`store`: the only SQL of `tenant_module`, `tenant_module_apply`, `tenant_module_notice`, `package_install`; `grants`: a version's declared grants, the grantable rule (`serviceGrantable: false`, a system collection's `writePermission`, a write data action) and the consenting admin's bound `CONSENT_EXCEEDS_CALLER`; `api`: `/{slug}/api/tenant-module-plans`, `tenant-module-applies` (`session-only`: `403 MODULE_CONSENT_NEEDS_SESSION` without an `oidc` session) and `PATCH /{slug}/api/tenant-modules/{id}` (`enabled`; an enable needs a session, a disable admits a PAT), every answer through the generic read; `notices`: the queue kind `modules.lifecycle-notice`, `POST {baseUrl}/lifecycle` signed by spec p4/02's `CallClient`, settled under the install's row lock, retried with `modules.notices.*`), `status` (the derived `status`, pinned to migration `0070`'s generated column), `contributors` (the ordered contributor list; `wasm` serves `hooks`, `validators` and `wasmComponents`, spec p4/11), `uninstall` (the removal fixed point: `adopted`, `modified`, `unverifiable`, `has-data`, `in-use`), `metrics` (`kn.module.applies`, `kn.module.lifecycle_notices`, no tenant label); `call::egress_with` and `SharedLookup` (the resolver behind `NeverLocal`, a test seam: `Wiring.module_lookup`). | p4/01, p4/02, p4/03 Spec p4/11: `fetch` runs `core_wasm::check` on each `wasmComponents[]` file right after its digest (`FetchError::Wasm`, `422 INVALID_WASM_COMPONENT` with `meta.file` and `meta.problem`; the default static caps until the `wasm.compile.*` settings exist), and `manifest` refuses a hook on `*` that declares `writes` (`writesOnStar`) Spec p4/07 (part 1, `docs/modules.md` → Ports in the plan): `manifest` checks the ports at fetch (`portNamespace`: a provided port's first segment is the module id, no exception, the seed included; `portSelf`; the port and op patterns; at most 50 operations; `jobs[].timeoutMs` 1–120000 `http`, 1–3600000 `native`); `contributors::provides` lists each provided port in the consent (`kind: port`) and writes nothing; `plan::requires` meets a port only by its namespace's module (an enabled install or a non-withdrawn distribution version) at the version or later, with `provider` and `description` in the consent; `plan::in_use` is `MODULE_PORT_IN_USE` on a provider's uninstall or a dropping or lowering upgrade (`meta.dependants`); `contributors::templates` is `MODULE_TEMPLATE_KEY_NOT_OWN` for a packaged template outside `<module_id>.` Kn-dev spec p6/01 C9: `validation-rules` is `moduleWrite: user`, and `plan::packaged_rules` is `MODULE_COLLECTION_NOT_OWN` (`meta.collection`) for a packaged rule on a collection the package does not create (DB test `authz_it::module_installs::validation_rules`) |
| `crates/core-wasm` | **security path** (CODEOWNERS), the one sandbox in core (spec p4/11, [`.claude/docs/wasm.md`](.claude/docs/wasm.md), runbook [`docs/runbooks/wasm.md`](docs/runbooks/wasm.md)): wasmtime with fuel, a memory cap, an epoch deadline and a fresh pooled instance per call. `check` (validates a component and reads its world without compiling: `WASM_COMPONENT_INVALID`, `WASM_WORLD_UNSUPPORTED`, `WASM_WORLD_MISMATCH`, `WASM_IMPORT_NOT_ALLOWED`; `core_modules::fetch` calls it after each component's digest, `422 INVALID_WASM_COMPONENT`), `caps` (the hard caps: each setting's schema maximum, clamped in code), `Limits::effective`, `Sandbox` (`start`, `compile`, `run`), `linker::LINKED` (the allowed interfaces, linked one by one; frozen clocks, no preopen, no socket), `Cache` (the compiled LRU: single flight, per-tenant compile limits and shares; never persisted). `js` (JavaScript bundles on the vendored engine `engine/kn-js-engine.wasm`, pinned by digest and checked at startup; `Sandbox::compile_bundle`). Wired in `service()` from `KN_WASM_*`. `wit/` is a link to kn-protocol's WIT and check vectors (kn-dev spec ops/monorepo D6); `tests/guest` is the probe guest (`build.sh`, `wasm32-wasip2`). Kn-dev spec p6/12 C18, C21: `render` (`Sandbox::render`, `compile_renderer` through an empty linker, `render::check`; the render and preview slots, the render runtime, `RenderSlots` admission and the per-tenant half, abort on drop, `RenderLimits` clamped by `caps::RENDER_*`; `KN_RENDER_SLOTS`, `KN_PREVIEW_SLOTS`, `KN_RENDER_MEMORY_MIB`), tested on `tests/render-guest` (`build.sh`, `wasm32-unknown-unknown`) |
| `crates/core-documents` | **security path** (CODEOWNERS), documents (spec p6/12, [`docs/documents.md`](docs/documents.md)): `engine` (the vendored renderer `engine/kn-render.wasm`, pinned by digest and checked at startup; `RENDERER_VERSION`), `fonts` (the vendored Noto fonts, `fonts/fonts.json` pins each by digest, OFL-1.1). `engine::startup_check` (digest, shape, no import; the startup task `document renderer check`) and `engine::Renderers` (the compile, once and in the background: task `document renderer warm-up`; `ready()` is `None` until then, `503 DOCUMENT_RENDER_BUSY`), `settings` (the five `wasm.render.*` readers). core-wasm `render` is its entry point (`Sandbox::render`, `.claude/docs/wasm.md` → Renders). `templates` (the `document-templates` save check `Rules`, `fields_used`, the `fields` delete guard `document-template-field`), `assets` (the `document-assets` save check: base64, sniff, pixel cap); migration `0110_document_templates.sql`, `CollectionSpec.listOmit` (core-api's lists and `_history` lists leave those fields out), the settings `documents.*`, the permissions `GENERATE_DOCUMENTS` and `DELETE_DOCUMENTS`, the audit events `document.*`; DB tests `authz_it::document_config`. `prepare` (the theme's light tokens, the default `fileName`, `document_name`, C14's locale and zone sources), `shape` (the snapshot as the renderer's values: `values`, `ShapeError`, `shape::rich` a `rich-text.v1` document mapped onto the renderer's `richBlocks` with `kn-rich-text`) and `templates::plan` (`read_plan`: the include paths, fieldsets and fields used). kn-core `documents` (**security path**, `docs/documents.md` → Generating and reading documents): the routes `POST`/`GET /{slug}/api/documents`, `GET`/`DELETE`/`PATCH …/{id}`, `…/{id}/file`, `…/{id}/pages/{n}`, `GET /{slug}/api/document-template-options`, `POST /{slug}/api/document-previews`; `generate` (Generate steps 1–9 under one deadline; `build` is shared with preview), `preview` (options, preview, the per-user cancellation), `cascade` (C28's record guard on every collection, `HooksBuilder::delete_guard_every`, and the `collections` guard), `retention` (job type `core.documents.retention`), `access` (C24's `decide`, `user_of`), `read`, `store` (the only Rust that names the `document*` tables, migration `0111_documents.sql`); core-api `records::documents_read` (`Origin::Documents`); DB tests `authz_it::documents` | p6/12 |
| `crates/kn-rich-text` | **security path** (CODEOWNERS), rich text as a portable document (kn-dev spec ops/ui-portability R25–R30): the one implementation of `rich-text.v1` (`kn-protocol/schemas/ui/rich-text.v1.schema.json`). `import_html` (HTML into the subset; never fails; 128 open elements at most), `check` (a value as a document or the first `Violation` with its JSON pointer), `canonicalize`, `to_html` (the only producer of HTML from rich text; every `href` checked again), `to_text`; `coerce`/`served`/`value_text` for core-catalogs' `Codec::RichText`. Pure, depends on `serde_json` only; `tests` run the shared `rich-text-vectors.json` (as `@kn/blocks`' `richText.ts` mirror does) | ops/ui-portability |
| `crates/documents-render` | **security path** (CODEOWNERS), the document renderer (spec p6/12 C17-C19): Typst, the block-tree compiler (`compile`: every text and value a `sys.inputs` string, never source), the ICU4X formatter (`format`), conditions and sort (`condition`), the sandboxed `World` (`world`). Its own workspace (root `Cargo.toml` → `exclude`) with its lock file and `deny.toml`; built for `wasm32-unknown-unknown` as a component that imports nothing by `scripts/build-renderer.sh` ([`BUILD.md`](crates/documents-render/BUILD.md)); `host/` is the build tool and the component's tests. Native tests: `cargo test --manifest-path crates/documents-render/Cargo.toml -p documents-render` | p6/12 |
| `crates/kn-core`, `crates/core-metadata`, `crates/core-modules`, `crates/core-storage`, `crates/core-api` | **security path** (CODEOWNERS), module bindings (spec p4/11, [`.claude/docs/wasm.md`](.claude/docs/wasm.md)): kn-core `extensions` (`Runtime`: the pipeline's `Extensions`; `code` (the stored bytes, the digest, the compiled cache, warm-up), `input` (the `write` a capability sees, projected by its principal), `reads` (record reads on the write's transaction), `telemetry`), `record_tools::principal_read` / `principal_writes`; core-metadata `extensions` (`WriteSession`, `Extensions`, `ModuleError`, `runs_bindings`) and the stage calls in `pipeline.rs`; core-modules `contributors::wasm` (the `module_wasm_binding` rows, `WASM_DECLARATION_INVALID`, `WASM_CAPABILITY_LIMIT`, `BundleCheck`) and `wasm_settings` (the 28 `wasm.*` readers); core-storage `definition` (a collection's bindings are read with it); core-api `records` (one session per request, `prepare` before the transaction, the binding version read, `ToolOperation::Get`, `writer_fields`). Migration `0079_module_wasm_binding.sql` | p4/11 |
| `crates/core-model` | `CollectionSpec`/`FieldSpec` (the package format, `schemars` → `schemas/metadata/`), `kernel` (the six kernel collections), `package` (the embedded `metadata/system/` and its parse), `SystemCollectionRegistry` (resolved collections, checks 1–6 and 9), `PlatformResource`, the content hash, `components` (descriptor validation and component/action placement package checks, p2/09); `ui_routes` (the shell's route rows and setup categories, their package checks, run by the registry build, `hub_entries` and its golden; `docs/ui-routes.md`); `registry::setup_grade_permissions` and `no_ordinary_profile_holds_a_setup_grade_permission` (p2/41); `SystemCollectionRegistry::setup_grade`, the one setup-grade set every route, manifest and view-admission check reads: core's and the distribution modules' `setupGrade` permissions (kn-dev spec p5/12 D16) | p1/03, p1/11 |
| `crates/core-metadata` | `Pipeline` (system-collection writes: screen, validate, hooks, store, history, events), `Actor`, `validate`, `store` (generic SQL per definition), `history` (versions, diff, revert), `provenance`, `hooks` + `guards`, `checks` (7, 8), `loader` (the `load-core-metadata-package` step and `Loader::install`) | p1/03 |
| `crates/kn-core` | `wiring` (the registry, declared platform resources, every hook binding), the `package check` startup task | p1/03 |
| `crates/core-settings` | `definitions` (definition checks, the embedded definitions), `schema` (the JSON Schema subset and its validator), `value` (size, schema, `x-kn-check` checks), `oidc_clients` (the `oidc-clients` check of `identity.clients`), `layers` (`DbLayers`, `TenantScopes`, `job_registry`), `service` (`SettingsService`: tenant writes through the pipeline, platform/tier writes in one `PlatformTx`), `hooks` (`tenants`, `users`, `setting-values`), `authz`, `api` (`/{slug}/api/me/settings`, `/{slug}/api/admin/settings` (`effective-settings`), the `setting-values` resource API `/{slug}/api/admin/setting-values` (spec p2/40); the caller from a `PrincipalSource`, core-authz's in `serve`), `internal` (`/internal/settings/layers`, read from the database, not the registry), `resources` (the three platform resources), `timeouts` (`SettingsTimeouts`) | p1/04 |
| `crates/core-tenancy` | `registry` (`TenantRegistry`: every tenant by id and slug, loaded at startup, changed only by a `tenants` `ConfigDelivery`; the `TenantScopes` impl), `provision` (`Provisioner`: tenant row, core package, first admin in one `PlatformTx`), `lifecycle` (status transitions), `reads` (the internal tenant reads, from the table), `resources` (the `platform-admins` platform resource) | p1/06 |
| `crates/core-identity-data` | `users` (the `users` hooks: login names, `ANONYMIZED`, `SERVICE` users (spec p4/02 C14: only `MODULE_HOST` writes one, no email or username, only a service profile, `403 MANAGED_BY_MODULE`; `service_display_name`), no delete, `kn.inval.principal`), `signin` (the login lookup and recording for kn-identity), `me` (`Principal`, the `/api/me` documents), `pats` (personal access tokens: generation, hashing, field rules, the store with its per-user row lock, the revoke marker in the revoking transaction, the `pat-revoke` deactivation effect, the `security` lines; spec p2/01) | p1/06, p2/01 |
| `crates/core-jobs` | jobs and schedules (`docs/runbooks/jobs.md`): `cron` (the 5-field dialect, IANA zones, DST), `catalog` (`job-types`), `hooks` (the `scheduled-jobs` rules and next slot; run now, overlap and read-only runs on `job-runs`), `scheduler` (the `job scheduler` task), `run` (the `core.job-run` handler, `TypeHandler`; a `detached` type's run stays `RUNNING` until its owner calls `run::finish`, spec p3/03), `engine` (the scheduler and the `job workers` task, knobs read live from `jobs.*`; `Engines` also carries the job types and queue kinds of crates above, spec p3/03), `retention` (spec p3/04: the `Log` engine, bounded keyset batches, the shared output; `job_runs`, `flow_runs`, `history`, `audit`, `pats`, `quota`); a `module:<id>` type runs through `ModuleJobs`, core-modules' `jobs::JobCalls` (natively for a distribution module, kn-dev spec p4/07 C21, else in the tenant's install) | p3/01, p3/03, p3/04 |
| `crates/core-authz` | **security path** (CODEOWNERS). `access` (spec p2/04: the access model, `allowed` and `visibility` from the profile's grants, the held permissions, the `permissions` catalog's `dataActions` and each collection's lists; `load` and `permissions`, what `/api/me/permissions` reports, read per request in the caller's `TenantTx`), `profiles` (spec p2/04: the built-in guard, the grantable-permission validator, one grant per pair, `409 REFERENCED_RECORD` for a held profile, the delete steps that remove a profile's, collection's or field's grants through the pipeline; spec p4/02 C15: `ServiceProfiles`, a service profile and its grants are the module host's, `403 MANAGED_BY_MODULE`, platform-owned so the config tree leaves them out and `config_plan` marks a plan's grant of one unwritable), `caller` (`Authenticator`: the `Kn-Assertion` check, the URL's tenant, the principal; the `PrincipalSource` of the settings API), `principal` (the principal read, the grant read), `grant` (`Grants`: grant, revoke, list, `LAST_PLATFORM_ADMIN`; `grant_platform_admin` for slice p1/09a), `users` (the grant-holder access stage), `hooks` (spec p2/31: `SettingAccess`, settings checks 2 and 4 as a stage 1a hook; `PatConsent`, the PAT consent hook and delete guard; spec p2/37: `ManagedByGit`, the `block` hook of every config type), `read_scope` (spec p2/03: `read_scope` and `access`, the only maker of a `ReadScope`; a collection's `readThrough` limits its rows to the collections the caller may read, spec p2/28, and fails closed off Cedar; a test reads every crate's sources for another caller), `records` (`RecordGate`, the record routes' gate; `CollectionPermission`, the permission rule as a stage 1a hook of every collection, spec p1/08), `api` (`/{slug}/api/me` (`principals`, `include=permissions`) and `/{slug}/api/me/permissions`, `/{slug}/api/ui/manifest` (spec p2/09a), the platform tenant API, the `/{slug}/api/tenants` view and its read-only writes), `collections` (`/{slug}/api/collection-definitions` (`POST`, and `GET`: the definitions list, spec p2/10 K5) and `/{slug}/api/collection-definitions/{name}`, spec p1/07, p2/40), `pats` (`/{slug}/api/me/tokens[/{id}]` and `/{slug}/api/admin/users/{userId}/tokens[/{id}]`, spec p2/01), `list_views` (spec p2/28: the `list-views` validator: columns once, filters through the list grammar, sortable sort and `groupBy`, page size, mode field types, one default per collection and owner `409 DEFAULT_VIEW_EXISTS`, the personal limit at `/data/attributes/_record`), `run_as` (spec p3/06 C17 (c): `RunAsCovered`, a row that runs as another user needs the writer's profile to cover that user's in the compiled bundle, `400 runAsNotPermitted`; bound on `flows` and `scheduled-jobs`; spec p3/03 C13: `RetryCovered`, a retry of another user's flow run, `403 RUN_AS_NOT_PERMITTED`), `trigger_permission` (spec p3/09 C3, D3: `TriggerPermission`, a flow whose trigger config names a catalog row with a `readPermission` needs the writer to hold it, `400 eventNotPermitted`), `personal` (`/{slug}/api/me/ui-menus` and `/{slug}/api/me/list-views`: a caller's own `personalField` rows, spec p2/22, p2/28), `internal` (`/internal/tenants/**`, `/internal/principals/**`, `/internal/users/**`, `/internal/pats/{tenantId}/{sha256}` and `/internal/pats/last-used`), `error` (`ApiError`: field errors coded by constraint, `Retry-After` on a `503`; `enveloped`: `meta.requestId` and `meta.path` on every error of a `/{slug}/api` route) | p1/06, p1/07, p1/08, p2/01 |
| `crates/kn-core` | `tenancy` (`CoreSegments`, the reserved path segments from the route table, the edge route registry and the issuer base's path; the `warn-tenants-on-edge-segments` migrate step), `config` (the optional bootstrap value `KELTA_AUTH_ISSUER_URI`, `IssuerBase`) | p1/06, p1/10 |
| `crates/kn-core` | `edge` (the route registry and route policies: the declared routes files, `top_level_segments`, `module_api_prefixes`, the `edge-routes` and `edge-route-policies` migrate steps), `edge::internal` (`GET /internal/edge-routes`, `GET /internal/edge-route-policies`) | p1/10 |
| `crates/core-metadata` | `message_templates` (shared save/dispatch validator, immutable packaged secret roots across locales, bounded candidate reads with committed versions; public errors use the protocol constraint code, safe identifier-only detail, and syntax detail line plus `meta.line`) | p2/07 |
| `crates/kn-core` | `module_seed` (the distribution's module seed `metadata/modules/<id>/`: `register`, the one function a seeder calls per module (checks, platform content, edge routes and policies, then the `origin: distribution` row last), `seed` (register each, withdraw only the seeder's own ids' dropped versions) and `seeder_step` (another service's migrate step, kn-notify's `seed-notify-module`); core's `seed-module-registry` step over its index; serve's startup task `module registry seed` and `version_check` (another service's wait for its own versions); `load_distribution`, each process's one `distribution-modules-read` before the registry is built (serve, `migrate::run_with`, the operator commands through `cli::load_distribution`; kn-identity's bootstrap must call it): the Core/module tenant graph, provenance installs, credential types, edge routes and reserved view prefixes read the distribution set `core_modules::seed::distribution()`, startup only, kn-dev spec p4/07 D7. A seeder outside core's index reads the set without its own id's versions (`read_distribution_without`) and installs it into every tenant (`Loader::run`). Core's index is kn-cli, kn-edge, kn-identity, kn-shell: kn-notify registers itself (C27); the build reads the index's ids in place from kn-protocol through the link `kn-core/modules`, as tests read kn-notify's; tests take kn-notify through `testing::kn_notify`, `with_kn_notify`. Tests: `module_seed::tests`, `wiring::tests::the_seed_names_no_kn_notify`, `distribution_content_comes_from_the_registry`, DB test `authz_it::notify_seed`) | p1/04 Q5, p1/10, p2/07, p4/01, p4/07 |
| `crates/core-storage` | user-collection storage (spec p1/07): `naming` (field name → column), `definition` (definition rows as storage reads them, the definition version), `plan` (definition → `kn_db::DdlOp`s), `engine` (applies a plan in the write's `TenantTx`; errors → `StorageError`), `registry` (`UserCollections`, changed only by `collections`/`fields` deliveries), `reconcile` (the `reconcile-collection-tables` step's diff, apply and report), `codec_columns` (the `rich-text-ast` step: a codec field's `text` column becomes `jsonb` documents, kn-dev spec ops/ui-portability R31) | p1/07 |
| `crates/core-metadata` | `definitions` (binds the user-definition hooks: `collections` and `fields` rules, effects, delete guards and effects; the error codes), `collections`, `fields`, `define` (`POST /api/collection-definitions`), `collection_schema` (the `collection-definitions` attributes; spec p2/10: `schema`, the generator's JSON Schema of any collection, user collections included, and `schemaHash`; `all`, every active collection's definition in three reads; `definitions` reads those rows once and `Definitions::build` makes one definition; `active_collections` reads the names and `ActiveCollections::load` only a page's rows (fields, user definitions, referencing fields), so the list route reads and builds only the page it serves; `related_lists` in two reads (spec ops/request-latency A, D, E)), `resource` (a record as a JSON:API resource, spec p1/08 R7) | p1/07 |
| `crates/kn-core` | `collections` (`Scopes`, the registry's tenants; the `rich-text-ast` and `reconcile-collection-tables` migrate steps) | p1/07 |
| `crates/core-query` | the record engine (spec p1/08): `scope` (`ReadScope`, spec p2/02: private fields, made only by core-authz's `read_scope`; the `testing` feature's constructors for test gates), `include` (spec p2/03: the include paths, their limits, the plan through the access stage, one statement per level, the to-many linkage), `aggregate` (spec p2/03: `_aggregate`'s parameters, its one `GROUP BY` statement, exact averages, the canonical id; kn-dev spec p2/43: `timeBucket` and `timeZone`, `aggregate::buckets` (the calendar in jiff, the bound thresholds `width_bucket` groups by, `auto`, the filled answer), `docs/query.md` → Time buckets), `eval` (the conditions in memory, spec p2/02), `grammar` (the list grammar → `ListQuery`, R12–R18, the operator and type matrix R14a), `operator`, `pagination` (`Page`, `PageLimits`), `sql` (sea-query reads: served columns as one `jsonb_build_object`, bound values only), `get` (id or display-field lookup), `constraint` (computed constraint names → fields, `DbError` kinds), `cascade` (the `MASTER_DETAIL`/`LOOKUP` delete cascade), `engine` (`Engine`: resolve, list, get, create, update, delete, `If-Match`, the definition version check) | p1/08, p2/03 |
| `crates/core-query`, `crates/core-authz`, `crates/kn-core` | metrics (kn-dev spec p8/09, `docs/query.md` → Metrics): the system collection `metrics` (migration `0118_metrics.sql`), core-authz `metrics` (the write check, also run in `config_plan`; **security path**), core-query `metrics` (parameters, ranges, pairing, drivers over the `Reads` trait) and `metrics::range`, core-api `aggregate_read` (the `_aggregate` preparation both routes share), kn-core `metric_definitions` (`GET /{slug}/api/metric-definitions`, `/{name}`, `/{name}/results`, `/{name}/drivers`, one read snapshot, one decision per collection; DB tests `records_it::metrics`), kn-core `collections` `system_names_*` (the `check-system-name-collisions` migrate step and the `system name collisions` startup task, R1a) | p8/09 |
| `crates/core-api` | `ui_manifest`: the shell's manifest document (spec p2/09a, spec p2/22's `menus` and `favorites`; served by core-authz's `GET /{slug}/api/ui/manifest`, built with kn-sdk-rust's `kn-jsonapi`) | p2/09a |
| `crates/core-api` | the record routes (spec p1/08) and spec p1/03's history routes: `routes` (`add`, the reserved collection names, the `404`/`405` fallbacks, the `413` answer), `records` (the request order, the C21 retry, the request deadline; `_history`, `_diff`, `_revert`; the `Gate` trait core-authz implements; `list_with`/`get_with`: a route's query parameters in place of the request's, since a route must never rewrite the URI the edge's `Kn-Assertion` signs), `jsonapi` (documents, links, `record-versions` and `metadata-diffs` resources), `body` (the resource object's `type`/`id` checks, references only as relationships, the revert body), `etag`, `error` (`ApiError`, `Context`, the `WORDING` table, relationship pointers) | p1/08 |
| `crates/kn-core` | the `check-reserved-collection-names` migrate step (`collections`), the `404` fallback of the process | p1/08 |
| `crates/core-settings` | spec p2/06 (`.claude/docs/settings.md` → Quotas and tiers): `quota` (`Quotas`, the catalog changed only in `apply`; check 7; `usage`; `QuotaMeter`), `tiers` (`/{slug}/api/admin/tiers`), `tenant_settings` (`/{slug}/api/admin/tenants/{id}/settings` and `/setting-values`), `internal::quota_usage` (`POST /internal/quota-usage`); core-metadata `quota` (write stage 8b, `409 QUOTA_EXCEEDED`) and seed content (`apply: seed`, provenance `SEEDED`) | p2/06 |
| `crates/core-protection` | spec p2/21: `envelope` (the `KF` envelope, `Slot`, the AAD that binds a value to its slot; `seal`, `open`, `rewrap`), `keys` (`FieldKeys`: the ring, HKDF domains, `KeyId`), `codec` (a value as plaintext bytes, by storage type), `legacy` (the two named readers of today's Kelta formats, which no record read reaches), `vault` (spec p3/05 C5: the vault's key domain and AEAD, `VaultScope`, `FieldKeys::vault_seal` / `vault_open`; the masters stay here). `Plain` has no `Serialize`. Operator commands: `kn_core::protection`, runbook `docs/runbooks/field-keys.md` | p2/21, p3/05 |
| `crates/core-vault` | spec p3/05: `seal` (the `KV` 01 envelope, its AAD, `BindingDigest` over the RFC 8785 form of the C7-normalized binding, codec 1, `seal`/`open`/`claimed_kid`), `types` (`CredentialTypes`: the `credential-types` catalog, binding sets, scopes, `testable`, property and secret validation whose secret errors carry static details only; `binding_set_change`, the loader's C1 refusal). Pure: no database, no HTTP | p3/05 |
| `crates/kn-core`, `crates/core-api`, `crates/core-metadata` | spec p3/05 stage B: kn-core `vault` (the `credential-types` validator `vault-type-rules` (C1: `core_vault::types::entry_findings`, `400 credentialTypeInvalid` at the member's pointer; a stored type that breaks the contract is the credential write's `400 credentialTypeInvalid`, never a `500`), the `credentials` hooks: `vault-consent` (C10 PAT consent), `vault-rules` (C2 properties, `credentialTypeNotAllowed`, the secret's static errors and `vault.secret.max-bytes`), `vault-store` (seal into `credential_secret` in the write's `TenantTx`, clear on a binding change, C19 audits), `vault-deleted`; `vault::store`, the only Rust that names `credential_secret`; `Extension`); core-api `extension` (`RecordExtension`: input-only attributes taken out of the body before the field gate, computed attributes on every answer; registered by name with `RecordsState::with_extension`); core-metadata `input` (`InputOnly`, on a request-local pipeline clone) | p3/05 |
| `crates/kn-core` | spec p3/05 stage C (`docs/vault.md`): `vault::credential_test` (`POST /{slug}/api/credential-tests`: C15–C17, the cooldown and the tenant budget in their own transaction, the `github-token` call through `kn-egress` in `vault::github`, the `smtp-login` call to kn-notify in `vault::notify`; the answer body is never stored), `vault::platform` (C11: `/{slug}/api/admin/platform-credentials` and `…/platform-credential-tests`, platform admin with an `oidc` session only, G2's `409 IN_USE` through `notify.smtp.credential`), `vault::capability` (C13, C14, C19: `POST /internal/vault/capabilities/notify.smtp/reads` and, spec p5/12 C7, `notify.relay` (`vault::relay`, a tenant's relay login, body `{tenantId}`), kn-dev spec p8/02 R52's `notify.apns` (`vault::apns`, the APNs key of one Apple app, body `{appId}`, the one active `apns` platform credential bound to it; tests `vault::apns::tests`), and, kn-dev spec p5/17 C18, `module.platform-credential` (`vault::module_platform`, a distribution module's read of a platform credential of a type `module:<id>` owns, body `{module, credential}`; the module needs a non-withdrawn distribution version; every refusal is the same `404 NOT_FOUND`; tests `authz_it::vault::{module_platform_credential_answers_only_the_modules_own_type, tenant_scope_and_non_distribution_modules_are_404, needs_the_internal_token}`), the only routes that answer a secret, `no-store`; the read windows and their closer, the background task `vault read windows`), `vault::store` (also the only Rust that names `platform_credential_secret`, the test budgets and the read windows); `protection::vault` (C6: the vault rows in `status`, `rewrap` and `clear --credential`); the seeded pages `core.credentials*` and `core.platform-credentials` | p3/05 |
| `crates/kn-core` | kn-dev spec p4/02 (runbook `docs/runbooks/module-signing.md`, **security path**): `module_signing` (`GET /api/modules/.well-known/jwks.json`, route `core.modules.jwks`, tenantless and public, response-header profile `cacheable`, RFC 7517 from memory with a strong `ETag`; `GET /internal/modules/principal-grant-jwks` behind `KN_INTERNAL_TOKEN`, for kn-identity; `/{slug}/api/admin/module-signing-keys[/{id}]` and `…/module-signing-key-rotations[/{id}]`, platform admin with an `oidc` session only; `rotate_in`/`rotate`, which enqueue `ConfigChanged` and `module-signing-key.rotated` in the rotation's transaction; the background task `module signing rotation`; the metrics `kn_module_signing_rotations_total`, `kn_module_signing_key_age_seconds`), `module_signing::cli` (`modules keys rotate [--purpose] [--emergency] [--reason]`, exit `0`, `1`, `2`, `78`), `protection::module_keys` (the keys in `protection status` and `rewrap`, and `clear --module-signing-key`, which fills the ring in the same transaction); migration `0068_module_signing_keys.sql` (both tables platform-only, rotation rows append-only); the settings `modules.signing.*`, `modules.assertion.lifetime-seconds`, `modules.jwks.max-age-seconds`, `modules.principal-token.timeout-ms` (platform guards; `platform.public-base-url` is a guard too); `module_signing::calls` (the process's `CallClient`, kept in `ModuleSigningState` for slices p4/03–p4/05, and the critical background task `module token invalidations` on `KN_INVAL`). `serve` requires `KN_IDENTITY_INTERNAL_URL` and `KELTA_AUTH_ISSUER_URI` (`config::PrincipalTokens`; missing exits `78`); the all-in-one `kn` passes its loopback listener in `Outbound::principal_tokens`. DB tests: `authz_it::module_signing`, `authz_it::module_calls` (a recording HTTPS module), `authz_it::module_tokens` (a stand-in of kn-identity's grant route), `protection::it` | p4/02 |
| `crates/core-authz`, `crates/core-config`, `crates/core-metadata`, `crates/kn-core` | kn-dev spec p4/03 (**security paths**): core-authz `package_apply` (`PackageTree`, `PlanSession`, `ApplySession`: a module's package run through spec p2/31's plan and apply programs, admission, locks, evidence and convergence; `moduleWrite: user` types as the consenting admin, `host` types as `PlatformWriter::MODULE_HOST`, both with the apply's id), `service_grants` (`Grantable`: a service profile's held grant compiles only while grantable, `kn.module.grants_withheld`); core-config `Installed.host_types` (the engine's writable check admits a host type for its module; the set is the catalog's `moduleWrite: host` types, `core_modules::plan::host_types`, so an uninstall removes host rows as the host) and `Installed.grants_follow` (a module package's removed row takes the grant rows that name it by a restricting reference as cascade members, so a removed permission takes its grants, C27; a config bundle keeps the refusal); core-metadata `provenance` (the `module:<id>` package key); kn-core migration `0070_tenant_modules.sql` (`tenant_module`, `tenant_module_apply`, `tenant_module_notice`, `package_install` by module; `status` generated), the system collections `tenant-modules` and `tenant-module-applies`, the settings `modules.notices.*` and the quota `quota.module-installs`, the event types `tenant-module.*`. The module apply admits through `config_plan::admit_converged`: an authorization behind the revision read under the locks rolls the attempt back, waits for the bundle (`TenantAuthorization::at_least`) and admits again within the deadline, so the second of two concurrent applies answers `409` (C30); the config apply keeps p2/31's `503`. Enable and disable take the tenant guard through `package_apply::tenant_guard` (kn-db `export_write_guard_within`, `config.apply.lock-timeout-ms`, `503 SCHEMA_BUSY` past it; C23). DB tests: `authz_it::module_installs` (a recording HTTPS module bound to a non-loopback local address, reached through `Running::start_with_lookup`) | p4/03 |
| `crates/core-modules`, `crates/kn-core` | kn-dev spec p4/04, first part (`docs/modules.md` → Invocation, runbook `docs/runbooks/modules.md` → A degraded install; **security path**): `module_settings` (a package's `module-settings.json`: `parse`, `defaults`, `resolve`, `check_values`, the plan's `section`; `tenant_module.settings` and `setting_defaults`, `PATCH /api/tenant-modules/{id}` `settings`), `admission` (`load`: the install, its breaker, its version and resolved settings in the call's transaction; `admit`: active, breaker closed, the consented base URL; C27), `health` (the breaker's SQL on `tenant_module_health`, `count` (C29), `judge`, `Monitor` (`record`, `probe`, `settle`), `ProbeHandler`, the queue kind `modules.health-probe`), `health_api` (`POST /{slug}/api/tenant-module-health-checks`; `InstallAttributes`, the record extension that serves `health` and `resolvedSettings`), `contributors::actions` and `contributors::jobs` (C2, C15, C16 plan checks, not yet in the contributor list: `actions` and `jobs` stay unsupported until the calls land), `installs::store::take_budget` (`tenant_module_budget`), `api::Invocation` (the call client and the tenants on `ModulesState`); kn-core migration `0074_module_invocation.sql` (also `module_task`, written by the second part), the system collection `module-tasks`, `moduleWrite` on `flow-tools`, `job-types` (`host`) and `scheduled-jobs` (`user`), the settings `modules.calls.*`, `modules.actions.*`, `modules.tasks.*`, `modules.settings.*`, `modules.credential-reads.*`, `modules.health.*`, `modules.breaker.*`, the event types `tenant-module.degraded`, `.recovered`, `.settings-changed`. DB tests: `authz_it::module_installs::invocation` | p4/04 |
| `crates/core-modules`, `crates/core-flow-runs`, `crates/core-jobs`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p4/04, second part (`docs/modules.md` → Invocation; **security paths**: `crates/core-modules/`, `crates/kn-core/src/vault/module_read.rs`, `core_authz::api::AuthzState::profile_holds`): core-modules `actions` (`ActionCalls`, the flow engine's `ModuleTool`: `answer`, `deadline`, `task_duration`, `body`), `tasks_api` (`GET`/`PATCH /{slug}/api/module-tasks/{id}`, `POST /{slug}/api/module-task-heartbeats`), `jobs` (`JobCalls`, core-jobs' `ModuleJobs`: `POST {baseUrl}/jobs/{key}`), `contributors::credentials` (C22, C23, C25: `plan`, `host_bindings`, `bound_to`), `installs::store::by_principal` and `consent`, `TokenClient::token_expiring`; core-flow-runs `module_tasks` (the `module_task` SQL, `attempt_call_id`, `complete` under the root run's lock, `heartbeat`, `cancel_install`), `tools::{ModuleTool, ModuleEntry, ModuleAnswer, ModuleSlot}`, the engine's `module` dispatch, `park_task`, `task_ended`, `Wake::Task` and `settle_call`; core-flows `AVAILABLE_TOOL_KINDS` gains `module`, `errors::MODULE_UNAVAILABLE` and `MODULE_FORBIDDEN`; core-jobs `ModuleJobs`, `TypeRun.attempt`, `TypeFailure::Skipped`, `Engines.module_jobs`; kn-core `vault::module_read` (`POST /{slug}/api/module-credential-reads`, the `modules.credential` capability), the edge routes `core.module-tasks`, `core.module-task-heartbeats`, `core.module-credential-reads`, `moduleWrite: host` on `credential-types`. Not built: spec C16's removal of a tenant's own schedules of a module's job type at uninstall. DB tests: `authz_it::module_installs::{action_calls, job_calls, credential_reads}` | p4/04 |
| `crates/core-modules`, `crates/kn-core` | kn-dev spec p4/07, the port broker (`docs/modules.md` → Ports and the broker, runbook `docs/runbooks/modules.md` → A port call that fails; **security path** `crates/core-modules/src/ports.rs`, `ports/`): `ports::add` is `POST /{slug}/api/port-calls` (route `core.port-calls`: C8's checks in order, then `ports::call`); `ports::parse`/`checked` (the body, `input` kept as raw bytes in `ports::Sensitive<Bytes>`, never logged), `declared` (the consent: `installs::store::Consent.requires` from `tenant_module_apply.requires`), `call_id` (C11's UUIDv5), `find`/`choose` (C10: an install's provider through `admission`, a `kn-` namespace only through `store::distribution_of`), `deadline`, `body` (`port-call.v1`), `answer`/`parse_answer` (C12), `Outcome::result`; the dispatch seam `ports::Transport::{Http, Native}` and `ports::dispatch` (`Native` a native call, `native`, C15–C17). `installs::store::Budget::PortCall`, `metrics::port_call` (`kn.module.port_calls{caller_kind,outcome}`), the settings `modules.ports.max-calls-per-minute` and `modules.ports.max-payload-bytes`; migration `0080_module_port_calls.sql`. Tests: `core_modules::ports::tests`, `kn_core::tests::module_port_settings_definitions`, DB tests `authz_it::module_installs::port_calls`. Spec p4/07 C14–C18: `core_modules::native` (**security path**: `NativeAddresses` from `KN_NATIVE_MODULE_URLS`, `NativeClient` (no kn-egress, no access token, `kn-native://<id>` audience), `admit`, `distribution`), its callers in `actions` (a native action), `jobs` (a native job, transient `MODULE_UNAVAILABLE`), `ports::dispatch` and kn-core `vault::native` (a module-owned type's credential test); kn-core `internal` (**security path**: `POST /internal/port-calls`, C9) and `module_signing`'s `GET /internal/modules/module-call-jwks` (C18). Tests: `core_modules::native::tests`, `kn_core::internal::tests`, DB tests `authz_it::system_calls`, `authz_it::native_jobs`, `authz_it::vault::a_native_owner_tests_its_type`, `authz_it::module_signing::module_call_jwks_is_internal_and_the_module_call_ring` | p4/07 |
| `crates/core-modules`, `crates/core-authz`, `crates/core-flow-runs`, `crates/kn-core` | kn-dev spec p5/16, direct module action calls (`docs/modules.md` → Direct action calls, `docs/authorization.md` → Delegated requests; **security paths** `crates/core-modules/src/direct.rs`, `direct/`, `core-authz/src/delegated.rs`): `direct::add` is `GET /{slug}/api/module-actions` and `…/{id}` (`direct::callable`, C3) and `POST /{slug}/api/module-action-calls` (`call_route`: C4's checks in order, then `send`, C5's mapping `actions::direct_answer`, the audit `module-action.called`, `metrics::action_call`); `direct::parse`, `call_id`, `caller_claim`, `max_calls_per_minute{,_per_install}`; `actions::direct_body`; `call::CallClient::send_native` (a native install); `installs::store::{Budget::DirectCall, take_caller_budget}`; `manifest::{direct_problems, direct_package_problems}` (C1); `contributors::actions::direct_disclosure`, `plan::direct_actions_widening`, `installs::grants` `directActions` (C6); core-authz `delegated::{may_call_direct, direct_action_grants}`, `AuthzState::may_call_direct`, `ProfileInput::direct_actions` (loader: `profile.delegated_direct_actions`); core-flow-runs `hooks::delegated_launch` (C8, `WriteError::Denied`). Migration `0104_module_direct_actions.sql`. Tests: `core_modules::direct::tests`, `core_modules::actions::tests::{direct_body_matches_action_call_v1, direct_answer_mapping}`, `core_modules::manifest::tests::direct_*`, `core_modules::plan::tests::{direct_widens, direct_permission_change_widens, direct_actions_widens, delegated_consent_discloses_approvals}`, `core_authz::delegated::tests::direct_*`, `kn_core::tests::module_action_settings_definitions`, DB tests `modules_it::direct_actions` (bodies `authz_it::module_installs::direct_actions`, `authz_it::native_installs::direct_action_is_called_natively`) and `authz_it::delegated::a_delegated_*` | p5/16 |
| `crates/kn-core/src/module_routes.rs`, `module_routes/`, `crates/core-modules/src/route_answer.rs` | kn-dev spec p4/06 C13–C21, the route proxy (**security path**). `module_routes::ModuleRoutes` is core's route `/{slug}/modules/{*rest}` (one handler for `GET`, `POST`, `PUT`, `PATCH`, `DELETE`; `HEAD` arrives on `GET`): `admit` runs C13's checks in order (the assertion and no `amr` `service` via `Identity::is_service`; no `%2F`/`%5C`; the in-flight caps; one read transaction with `routes::served_of` and `kn_routes::module::find`; `API_ACCESS` and the route's permission through the record gate, or the public cap; `Content-Encoding`; the body cap, the buffered-bytes reservation and the read under the route's timeout; p4/04's `admission::admit`, with the call's outcome counted for the breaker by `count_of`), then `call` sends `core_modules::call::RouteCall` (`CallClient::send_route` on kn-egress `send_streaming`, `upgrade_route` on `upgrade`; `CallKind::Route` carries the principal token, `RouteSocket` none; M14 is checked before signing). `headers` holds the request allowlist and denylist (C14); `core_modules::route_answer::head` decides the answer (status, the five headers, the media-type allowlist, forced `attachment`, encoding, size); `caps` the limiters and the buffered-bytes budget (C17, `modules.routes.*` read per call from the platform view); `streams::Streams` the registry of open `sse` and `ws` streams, checked again in its `ConfigChanged` handler (registered last by `streams::follow`), on `kn.inval.principal.>` and by the revocation sweep (the background task `module route streams`), and ended at shutdown; `socket` the module handshake (RFC 6455 §4.1 checked here) and the relay; `metrics` the three instruments, labels `outcome`, `kind`, `auth` only (their values: `modules_it::route_calls::metrics_record_each_calls_values`, which installs the global meter provider before core is wired and so needs nextest's process per test). Tests: `modules_it::route_calls`, `modules_it::streams` (bodies in `authz_it/module_installs/route_calls.rs`). | p4/06 |
| `crates/core-modules`, `crates/core-authz`, `crates/core-events`, `crates/kn-core` | kn-dev spec p4/06, part A (**security paths**; the route proxy, `kn_core::module_routes`, is the row above). core-modules `package` (`check` takes the version's `Source`: the edge's `routes.json` and `route-policies.cedar` are `PLATFORM_CONTENT_NOT_ALLOWED` in any fetched or registered version, `module-routes.json` is checked with `kn_routes::module::check` and kept aside in `Checked::routes`, `ROUTES` with `meta.entry`, `meta.pointer` and `meta.constraint`; a seeded version holds none; the fetch adds "Routes need a base URL"), `contributors` (the package hooks `PackageInput`, `Contributor::plan_package` and `apply_package`; `contributors::routes::Routes`: `PERMISSION_UNKNOWN` at `meta.file`, the `route` consent capabilities and disclosures, the rows, `check_set` in the apply), `plan::route_widening` (C6), `routes` (the table `tenant_module_route`, migration 0076: `replace`, `delete`, `all`, `check_set`, `served`, `served_of`). core-events `authz::advance` and `TENANT_MODULES`; core-authz `Input::module_routes`, the loader's `SERVED_MODULE_ROUTES`, `PolicyDocument`'s `moduleRoutes` (in `inputHash`), `tenant-modules` in `TenantAuthorization::INPUT_NAMES`. kn-core: `core.modules.routes` in `metadata/system/routes.json` (handler `module-routes`), the migrate steps `warn-ui-routes-on-reserved-segments` and `warn-response-headers-without-module-profile`, the `modules.routes.*` settings and the value check `passive-media-types`. Details: `docs/modules.md` → Module routes. | p4/06 |
| `crates/core-modules`, `crates/core-api`, `crates/kn-core` | kn-dev spec p4/05, module events (`docs/modules.md` → Module events, runbooks `docs/runbooks/modules.md` → Module event deliveries and `outbox.md`; **security paths**: `crates/core-modules/`, `crates/kn-core/src/record_tools.rs`). core-modules `contributors::subscriptions` and `contributors::event_types` (C3–C5, C20, C24; table `tenant_module_subscription`, `event_type.owner`, `tenant_module.deliveries_from`, migration 0077), `deliveries` (C11–C13: `Deliveries::admit` and `send`, `verdict`, `settle`, `backoff`, the `event-delivery.v1` body), `dead` (`find`, `replay` through core's outbox, `discard`; C16–C19), `dead_api` (`POST /{slug}/api/tenant-module-dead-letter-replays`, `GET`/`DELETE /{slug}/api/tenant-module-dead-letters/{id}`), `publish` (`POST /{slug}/api/module-events`, C22, C23; `installs::store::Budget::EventPublish`, migration 0078). core-api `records::reader_projection` and `ToolProjection::admits`; kn-core `record_tools::principal_projection`, `module_fanout` (durables `kn-core-module-records`, `kn-core-module-events`, critical tasks `module record events`, `module catalog events`), `module_deliveries` (`Supervisor`: one `kn-module-<installId>` per install on `KN_MODULE_DELIVERIES`, changed only in its `ConfigChanged` handler; `DeliveryHandler`; critical task `module deliveries`, startup task `module delivery consumers`), `startup::delivery_stream_check`, migrate's `KN_MODULE_DELIVERIES` and the fan-out durables, `audit_writer::dead` replaying module rows through `core_modules::dead`, the edge routes `core.module-events`, `core.tenant-module-dead-letter-replays`, `core.tenant-module-dead-letters`, the settings `modules.events.*`. DB tests: `authz_it::module_installs::{subscriptions, deliveries, publish}` | p4/05 |
| `crates/core-modules`, `crates/core-api`, `crates/core-settings`, `crates/core-views`, `crates/kn-core` | kn-dev spec p4/16, module code UI retired (`docs/modules.md` → Module UI; **security paths**: `crates/core-modules/`, `crates/core-api/src/ui_manifest.rs`, `module_routes.rs`). A module's UI is its catalog views. core-modules `manifest::check` refuses a `ui` member before the schema (C1: `INVALID_MANIFEST` at `/ui`, constraint `uiCodeRetired`), so the fetch, an operator's registration and the distribution seed all refuse it (C2); `seed::check_with_files` refuses any file the manifest does not name, and `seed::read_distribution_without` skips a stored version that `seed::retired` (it has `ui`). `plan::retired_ui` blocks an install, upgrade or enable of a retired stored version (C6: `MODULE_UI_RETIRED` at `/ui`, from `installs/api.rs::assemble`). `components` has no `moduleWrite` (C5: `records/components.json` in a package is `PACKAGE_TYPE_NOT_ALLOWED`, and the seed refuses it). `fetch::Kind::UiManifest`/`UiAsset` stay only so stored rows parse; `uiSha256` is non-null only on a retired version. kn-core `settings::remove_module_ui_settings_step` (C4: deletes the stored `modules.ui.*` values) and `edge::retire_isolated_ui_step` (C13: deletes `edge.isolated-ui.origin`, drops the `isolated-ui` profile and turns `{isolatedUiOrigin}` into `'none'` in a stored `edge.response-headers`); core-settings no longer admits the `{isolatedUiOrigin}` placeholder. core-realtime keeps `tenant-modules` as a `manifest.changed` input, since `moduleRoutes` reads active installs. core-views: a `module-route` source's query keys are `name` or `name[name]`, never `page` (the runtime pages). Route proxy: `responseMode: stream` (`core_modules::routes::streams_answer`: an `http` derived route with `timeouts.idleMs`) passes a `2xx` through unbuffered (`module_routes::download_of`), installed or platform (`native::NativeClient::send_streaming`); its `Content-Length` is required (`CONTENT_LENGTH`) and at most `modules.routes.max-stream-bytes` (`TOO_LARGE`, `meta.limit`) before the status line; a short body, an idle gap or the stream's max life aborts it; it holds its in-flight slots to the end. Every `TOO_LARGE` carries `meta.limit`. DB tests: `modules_it::route_calls::a_stream_*`, `migrate::tests::module_ui_settings_are_removed`, `isolated_ui_settings_are_retired`, `authz_it::module_versions::registering_a_ui_version_is_ui_code_retired`, `ui_manifest_it::platform_module_ships_no_ui_code` | p4/16 |
| `crates/kn-core` | spec p3/03: `flow_runs` (the static `GET`/`POST /{slug}/api/flow-runs`, which lists test runs only with `filter[test]`, and the related links `GET /{slug}/api/flow-runs/{id}/steps` and, spec p3/08, `…/signals`); `main()` gives the `job workers` the flow engine and `flow.run` on one shared queue; migrations `0053_flow_runs.sql` and `0056_wait_resume.sql` (`flow.signals`, `flow_run.waiting`, step statuses `WAITING` and `CANCELLED`, table `flow_signal`) | p3/03, p3/08 |
| `crates/kn-core` | spec p3/03: `flow_runs` (the static `GET`/`POST /{slug}/api/flow-runs`, which lists test runs only with `filter[test]`, and the related link `GET /{slug}/api/flow-runs/{id}/steps`); `main()` gives the `job workers` the flow engine and `flow.run` on one shared queue; migration `0053_flow_runs.sql` | p3/03 |
| `crates/kn-core`, `crates/core-flows`, `crates/core-vault`, `crates/core-flow-runs` | spec p3/14 (`docs/flows.md` → Webhook flows, `docs/runbooks/flows.md` → Webhook deliveries), **security paths**: kn-core `webhooks` (`POST /{slug}/hooks/{*flow}`, the receiver: the tenant from the assertion's `tid` only, `Authenticator::asserted_tenant`; the checks of C7–C9 in order; RFC 9457 answers; `WebhookRegistry`, changed only by `ConfigChanged` on `flows`; `UrlExtension`, the computed `webhookUrl`; the counter `kn.flow.webhook.deliveries`), kn-core `vault::webhook` (the `webhook-flow-secret`, `webhook-secret-rules` and `webhook-secret-in-use` hooks of C3, C4; `Capability`, the verify-only `flows.webhook`; `WindowCloser`, the `core.vault-read-window` job of the tenant read windows), core-flows `webhooks` (`body_cap`, `media_type`, the I-JSON `input`, `trigger`, `webhook_url`) and `webhooks::signature` (Standard Webhooks v1, the key only borrowed), core-vault `capabilities` (`flows_webhook`: opens, compares and zeroizes; the key never leaves), core-flow-runs `webhook` (`WebhookStart`); migration `0060_flow_webhooks.sql` | p3/14 |
| `crates/kn-core` | spec p3/06 (**security path**; `docs/flows.md` → Record tools): `record_tools` (the five record tools as `core_flow_runs::StepTool`s over the record routes' state: `prepare` builds `RecordGate::run_identity` and calls `tool_ready`, `Prepared::call` runs `tool_call` in the step's savepoint; `refusal` names each answer's flow error; `references` in and out, never `relationships`; `literals`, the `record-tool-literals` validator on `flows`, C12, and kn-dev spec p6/12's literal template check; `documents`, the flow tool `document.generate`, C29, through `run_identity_for_documents`), wired into the engine's tool table by `service()`; `admission::ledger::spend` (D5: a call's admission debit, no edge context) | p3/06 |
| `crates/core-catalogs` | spec p2/05: `json_schema` (the JSON Schema subset, moved from core-settings, which re-exports it as `schema`; an entry's `schema`), `Companion` and the entry's `companions`, `unique`, `schema`; type rules (`FieldTypeEntry::type_rules`, checked beside a field's own rules), `FieldTypeCatalog::with_tenant_entries`; `decimal` as `rust_decimal` rounded half away from zero to `numeric(p,s)` | p2/05 |
| `crates/core-metadata` | spec p2/05: `field_types` (tenant `CUSTOM_` field types: packaged rows read-only, storage attributes immutable, a type a field has: G2's `409 IN_USE`, spec p2/08), `unique_constraints` (`collections.uniqueConstraints`: checks, the `uc_` indexes in the write's DDL session, each `fields[]` name a `within: self` reference, `unique-constraints.v1`); a companion is a synthetic `Field` (`companion_of`) of the resolved collection, so reads, filters, sorts, sparse fieldsets and writes treat it as an attribute | p2/05 |
| `crates/core-realtime` | the realtime socket (spec p2/02): `protocol` (messages, codes, texts, close codes), `registry` (the replica's sockets, the connection limits, the routing index by tenant and collection), `check` (the per-event check of a read scope over the event's images), `socket` (`SendQueue`: a full queue becomes one `resync`; liveness; the message rate), `settings` (the `realtime.*` keys), `Realtime` (`hub`: the handshake, each socket's task, the record and principal consumers, the scope recompute, expiry and revocation, `1012` at shutdown, metrics) | p2/02 |
| `crates/kn-core` | event triggers (spec p3/09): `streams` (`STREAMS`: kn-sdk-rust's `CORE_STREAMS` and `KELTA_EVENTS`, which `migrate` provisions and `serve` checks), `flow_events` (the `kn-core-flow-events` work consumer, the critical task `flow event triggers`, `kn.flow_events.ignored`), the audit writer's outbox copy of triggerable events, the consumer's durable in `migrate`'s `provision`; migration `0058_event_triggers.sql`; core-authz `trigger_permission` (`eventNotPermitted`, a security path) | p3/09 |
| `crates/kn-core` | record triggers (spec p3/07, `docs/flows.md` → Record flows): `flow_records` (the `kn-core-flow-records` work consumer on `KELTA_RECORDS`, the critical task `flow record triggers`, `kn.flow_record_events` by `outcome`), its durable in `migrate`'s `provision`, `record_tools::projection` (the run's `$.record` and `$.trigger` as the actor reads them), `flow_runs` (`launch_record`: the C9 launch reads the named record through the record entry and hands it to the write as the input-only `launchRecord`; `filter[collection]` with `filter[record]`, now checked by core-api `record_scope::unpaired` after the access stage); core-metadata `record_triggers` (`RecordTrigger`, `Condition`, the C2 save checks); core-api `ToolProjection`, `tool_resource`, `RecordsState::with_input_only`, polymorphic LOOKUPs (`reference.typeField`, shared with p3/11: the relationship's type names the sibling field, which a body never sets, `INVALID_PAYLOAD.relationship_type`); core-flow-runs `records` (`RecordRuns`: the actor, the record state, `Flow.RunAsRequired`); migration `0062_record_triggers.sql` | p3/07 |
| `crates/core-api`, `crates/core-authz`, `crates/core-query`, `crates/core-flow-runs`, `crates/kn-core` | run status for a record's readers (kn-dev spec p3/12 C6–C8, `docs/flows.md` → The record scope of runs), **security paths**: core-api `record_scope` (`RecordPair`, `Through`, the request's two `eq` filters; `Gate::record_scope_of` and `Gate::record_scope`, asked by `admit` after the access stage refuses an HTTP list or aggregate; the record's read gate), core-authz `read_scope::run_record_scope` (the scope's one maker) and `run_scope` (rows, fields, the pinned versions' triggers, fail closed), core-query `ReadScope::with_reduced` (`trigger` served as `{"type"}`, `403` to name) and `view` (a polymorphic reference's type field stays selected), core-api `formulas::reduce`; `flowDisplayName` (C7: the store's three inserts and the launch hook take the pinned version's `displayName`, a retry copies it), migration `0065_flow_run_display_name.sql`; the `manual` trigger's optional `collection` (C8: `x-kn-ref`, `record_triggers::manual_checks`'s `noFlowAccess`). DB tests: `kn_core::authz_it::run_record_scope`, `realtime::it::run_realtime_stays_admin_only` | p3/12 |
| `crates/core-authz`, `crates/core-api`, `crates/core-metadata`, `crates/kn-core` | kn-dev spec p8/19, member flow launches (`docs/flows.md` → Member launches, `docs/authorization.md` → Member flow launches; **security paths**): core-authz `flow_launch` (`launchers`, `reach`, `launchable` (R7's one rule), `decide` (R6–R12: no retry or test, the delegation side, the flow row `FOR SHARE`, `inputNotAllowed`, the record, `recordAccess`, the per-user cap under an advisory lock, `429 FLOW_LAUNCH_LIMIT`), the routes `GET /{slug}/api/launchable-flows` and `…/{id}`), `read_scope::cedar_access` (a signed-in user's create of `flow-runs` reaches the member launch) and `own_run_scope` (R18, R19: the launcher's own runs, projected), `records::CedarPermission` (its deny branch asks `flow_launch::decide`; it now holds the settings), `run_scope::own_rows`; core-api `Gate::own_scope` (asked after a refused read by id or a create's answer); core-metadata `WriteError::Capped` (`429` with `meta`, no `Retry-After`), `record_triggers::{LAUNCHERS, sort_launchers}` and `launchers` needing a `collection`, the normalize hook `flows` `launchers-sorted`; kn-core `flow_runs` (the input-only `launchRecordEditable`), `record_tools::identity_record_access`; the `manual` trigger type's `launchers` config, the setting `flows.launch.max-active-per-user`, migration `0123_flow_launch_active_runs.sql`. Tests: `core_authz::flow_launch::tests`, `core_metadata::record_triggers::tests::{launchers_need_a_collection, launchers_profiles_are_sorted}`, DB tests `authz_it::flow_launch`, `authz_it::launchable_flows`, `authz_it::run_record_scope`, `authz_it::delegated` | p8/19 |
| `crates/core-search` | search (spec p2/32, `docs/query.md` → Search, `docs/runbooks/search.md`): `tokenize` (NFC, lowercase, the query's terms and prefix), `backend` (`SearchBackend`, `PgBackend`: the UPSERT, one statement per admitted branch, rank), `indexer` (`Indexer`: the indexable columns, a record's rows under the collection's `FOR SHARE`), `consumer` (`SearchIndexer`, the `kn-core-search-indexer` work handler), `jobs` (`Jobs`: retries, reindex jobs, coverage walks; the `search reindex` task), `api` (`_search` and the admin routes), `database` (the startup check), `settings`, `metrics` | p2/32 |
| `crates/kn-core` | search wiring (spec p2/32): `SearchState` in `CoreState`, the critical `search indexer` consumer and the restartable `search reindex` task, the `search database settings` startup task, the consumer's durable in `migrate`'s `provision`, the `enqueue-search-reindex` migrate step (`collections`); core-metadata `search_index` (the collection lock before DDL, the definition-change purge and enqueue) | p2/32 |
| `crates/kn-core` | `realtime` (`CoreRealtime`: core's gate and engine behind the socket, its `ConfigChanged` handlers on every config name, its tasks) | p2/02 |
| `crates/core-metadata` | spec p2/08 (`docs/config-types.md`): `config` (`ConfigTypes`, the item form, the walk, `load`: a tenant's `Snapshot`, `KeyCache`), `graph` (`Graph`: edges, `order`, `deferred`, `cycles`, `impact`, `cascade_set`), `guards::references` (`ReferenceGuard`: G1–G5, K1), `schema` (the generated config type schemas, the walker), `checks::config_type_problems` (P10–P15); the pipeline refuses an API caller's unknown attribute (C16) | p2/08 |
| `crates/core-views` | Pure P2/29 definition validator: `catalog` (the compiled view-safe catalog; a descriptor's `stateInit`, kn-dev spec p2/43 R31, from the `components` column `state_init`, migration `0116`), `value`, `state`, `binding`, `graph` (source and enablement cycles), `definition` (budgets, exact pointers; kn-dev spec p2/43's component rules: one date range per entry `VIEW_STATE_ASSIGNMENT`, `defaultPreset` in `presets`, `kn.chart` `seriesBy` with one measure; kn-dev spec p8/11: `binding::result_shape` (a `$source` path follows its `record`, `query`, `aggregate` or `metric` source's JSON:API result, `VIEW_SOURCE_PATH_INVALID`; a record or query attribute is a field, `VIEW_SOURCE_UNRESOLVED`), `record::placement` (`kn.record-field`, `kn.record-header`, `kn.related-list` need a `kn.record-detail` ancestor, `VIEW_COMPONENT_PLACEMENT`), `definition::bounded_range` (a `timeBucket` needs both bounds on the first `groupBy` field); `record_collections` also names record and query sources' collections); `chrome` (the `kn.outlet` rules, p2/41), `is_reserved_view_name` (p2/41), `portability` (kn-dev spec ops/ui-portability R6–R9: `is_authoring`, `renderers_of`, `refusal`, the one rule of views, routes, slots and the manifest's setup keys; core-authz `portability::required` reads `ui.portability.required-renderers` in the write's transaction, **security path**; kn-dev spec p8/02 W1, W3: the renderer id `watch` is never a required renderer (`required_renderers` refuses it), and `required_for` checks a `ui-views` row of `formFactor: watch`, migration `0117`, against `watch` alone); the corpus `schemas/ui/view-corpus.v1.json` is kn-protocol's, read in place. Kn-dev spec p4/16 G1: the `module-route` source (`definition::check_module_route`; `Catalog::module_route` and `catalog::ModuleRoute`: an unserved route, or one that is not a required `http` `GET`, is `VIEW_SOURCE_UNRESOLVED`, a `params` count that differs from the path's `*` segments `VIEW_SOURCE_INVALID`; `module_route_sources`) and `x-kn-source` props (`VIEW_SOURCE_UNRESOLVED` for an undeclared source). core-authz `views` loads the routes only for a caller who may learn module facts (VIEW_SETUP): an active install's `tenant_module_route` rows, or, during its own package apply, the version's readable routes (`ApplyContext::readable_routes`, from core-modules `routes::readable`); any other caller gets "readable, any params". Kn-dev spec p8/15 (the line grid): `record::grid`, beside `related`, checks `kn.related-list` 1.2.0's literal props against the child collection (R1: `orderField` a stored numeric field, not `field` or `parentField`, and `sortField` absent or equal to it; `parentField` the collection's lookup to itself; `maxDepth` and `totalsOf` only with `parentField`; a `totals` entry's `field` one `_aggregate` takes for its measure, never a formula, none for `count`, one entry per pair: `VIEW_PROP_INVALID` at the prop, or at `totals/<i>` and `totals/<i>/field`; an unknown name `VIEW_FIELD_UNKNOWN`), and, with `create` and `columns`, each `must_supply` field but `field`, `parentField` and `orderField` among the columns (R2: `VIEW_FORM_REQUIRED_FIELD_MISSING` at the node, a form's severity). `CollectionField` carries the facts: `numeric`, `ordered` (admits `gt`), `stored` (not a formula, rollup, auto-number or system-maintained field) and `formula`, filled by core-authz `views::collection_fields` from the served definition (its JSON Schema `type` and `readOnly`, the field's `operators` and `computed`), by `views::end_fields` for a config plan's end state (the field's type entry: storage type, `many`, codec, `computed`; kn-dev spec p8/17 R10) and by kn-mcp `ViewCatalog`. `definition::check_include` (R28: a query source's `include`, 1–5 distinct names, `VIEW_SOURCE_INVALID` at `/include`; a name not selected or not a reference `VIEW_SOURCE_INVALID`, not a field `VIEW_SOURCE_UNRESOLVED`, at `/include/<i>`) and `definition::table_columns` (R31, R32: a `kn.data-table` column of a record or query source that reads a relationship's label, a `reference` column `["relationships", <f>]` or the path `["relationships", <f>, "meta", "label"]`, needs `<f>` in the source's `include`, `VIEW_SOURCE_PATH_INVALID` at `…/path/1`; a `reference` column with another path at `…/path`; a `$source` binding never reaches `relationships`, p2/29). `@kn/blocks` `check.ts` mirrors the structural half (`includeProblems`, `tableColumnProblems`). Tests: `tests::{related_list_edit_props_are_checked, grid_create_needs_required_columns, grid_props_take_no_binding, query_source_include_is_checked, label_path_needs_include}`, `core_authz::views::tests::grid_facts_come_from_the_served_definition`, the corpus's `line-grid*`, `query-source-include*` and `*-needs-include` cases | p2/29, p4/16, p8/15 |
| `crates/core-flows` | Pure P3/02 flow definition checker and P3/03 interpreter (no I/O): `interpret` (one state's action on the run state: `execute`, `complete`, the size limits), `state` (the one run-state shape per trigger, `resumed`), `errors` (`FlowError`, retry and catch routing, `States.ALL`), `log` (step-log levels and capped snapshots), `validate` (the walk: graph, reachability, states, tools and parameters, limits; every problem a `FLOW_*` code at its pointer), `not_runnable` (C7), `tool_keys`, `paths` (the RFC 9535 subset without filters or functions, CTS-tested), `templates` (kn-dev spec p3/10 C7, C8: a literal `template-key` member checked against its `message-templates` variants, which `core_metadata::flows` reads in the save's transaction). Spec p3/08: `interpret::wait` (a wait's `Action`: continue now, `Wait::Until` or `Wait::Signal`, or `States.WaitInvalid` / `States.PathNotFound`), `interpret::resumed` (a signal's payload at `resultPath`), declared signal names (`FLOW_SIGNAL_UNDECLARED`); its unit tests are `wait`. The `flows` and `flow-tools` save rules are `core_metadata::flows` (`docs/flows.md`; spec p3/10 adds `flow-tools.owner`, `toolOwnerInvalid`; spec p3/13 adds `layout` against `flow-layout.v1` and `inputSchemaNotAllowed` from the trigger type's `inputSchemaAllowed`, migration `0057_trigger_input_schema.sql`, and the designer's seeded setup routes and views, `docs/flows.md` → Setup screens); the corpus `schemas/flows/flow-corpus.v1.json` is kn-protocol's, read in place | p3/02, p3/08, p3/10, p3/13 |
| `crates/core-flow-runs` | The P3/03 flow engine (`docs/flows.md` → Runs, `docs/runbooks/flows.md`): `engine` (`Engine`, the `core.flow-step` queue handler: one state per job, the run state on the run row, tasks, subflows, parallel and map as child runs, retry backoff as the next job's due time, deadlines, cancel), `job` (`FlowRunJob`, the `flow.run` job type: a detached run as the job's `runAs`), `hooks` (launch and retry defaults, cancel only, start and stop, the `flows` delete guard `FLOW_HAS_ACTIVE_RUNS`, `flow.run` scheduled-job parameters), `signals` (spec p3/08: the `flow-signals` hooks: `signal-writes` (create only), the `send` defaults (checks under the root lock, `DELIVERED` to the oldest matching wait or `PENDING`, `FLOW_SIGNAL_BUFFER_FULL`) and the `deliver` effect (marks the wait and enqueues its resume in the send's transaction)), `store` (the `flow_run`, `flow_run_step` and `flow_signal` SQL; every transaction locks the tree root first; waits park the run `WAITING` and enqueue `{runId, wait, resume|signal|timeout}` jobs), `tools` (`Tool`, `Tools`: the in-step tool engines), `events` (spec p3/09: `EventRuns::start`, an event's runs in its tenant's transaction, `Flow.RunAsInactive`, `Flow.ChainDepthExceeded`), `records` (spec p3/07: `RecordRuns`, a record event's runs as the writer or `runAs`, `Flow.RunAsRequired`, the kept `recordState` applied to `$.record` and `$.trigger` at start and on a retry), `RunLimits` (the `flows.run.*`, `flows.map.*`, `flows.step-log.*`, `flows.wait.max-seconds` and `flows.trigger.max-chain-depth` settings; a tenant value only lowers the platform's or tier's; `flows.signal.*` are read by `signals`). The interpreter itself is pure in `core_flows::interpret`, `state`, `errors`, `log`. DB tests: `kn_core::records_it::flow_runs` and its `waits` module | p3/03, p3/08, p3/09, p3/10, p3/07 |
| `crates/core-approvals` | **security path**, kn-dev spec p3/11 (`docs/flows.md` → Record tools for `approval.submit`): `submit` (the `approval-requests` hooks: submit, the process choice, the pin, recall and cancel), `decide` (the `approval-assignments` hooks: a decision, the next step, the outcome), `steps` (a step's approvers: user by email, record field, submitter's manager; availability, `requireAll`), `process` (the `approval-processes` save check C12 and delete guard; `PinGuards` on `fields` and `collections`), `lock` (`Lock`, the pipeline's `RecordLock`: the pending probe and the delete cancel), `meta` (a record read's `meta.approval`, spec p3/12 C1), `pinned` (the pinned process), `store` (its raw SQL). Every write goes through the pipeline; `Approvals::bind` binds the hooks only with authorization (`wiring::bind_authorization`) | p3/11 |
| `crates/core-flows` | Pure P3/02 flow definition checker (no I/O): `validate` (the walk: graph, reachability, states, tools and parameters, limits; every problem a `FLOW_*` code at its pointer), `not_runnable` (C7), `tool_keys`, `paths` (the RFC 9535 subset without filters or functions, CTS-tested). The `flows` and `flow-tools` save rules are `core_metadata::flows` (`docs/flows.md`); the corpus `schemas/flows/flow-corpus.v1.json` is kn-protocol's, read in place | p3/02 |
| `crates/core-api`, `crates/core-authz`, `crates/core-metadata` | spec p3/06 (record tools, **security path**; `docs/flows.md` → Record tools): core-api `records` splits the record entry at the transaction (`attempt` = own transaction + `within` + commit; `tool_ready` before a step's transaction, `tool_call` in a nested savepoint of it, nothing committed, no wait, one stale-definition retry; `Origin::Tool` reads without field keys, refuses `403 FLOW_ACCESS_DENIED` by `collections.flowAccess` and `401` without `API_ACCESS`); core-authz `RecordGate::run_identity` (the one run identity constructor, scan `run_identity`; `Gate::ready`, `Gate::borrows`); core-metadata `Request::workflow` (`WORKFLOW` source, the literal system-maintained lift, `flow_run` on versions and the record event); core-model `FlowAccess` | p3/06 |
| `crates/core-metadata` | spec p2/26: `rules` (`validation-rules`' save hooks; `Stage`, write stage 8a, compiled once per definition version; `reads`, what a rule closes on a hidden field; `broken`, what a field change would break) | p2/26 |
| `crates/core-metadata`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p8/13, conditional fields (`docs/errors.md` → Conditional fields; **security path** core-authz `field_access.rs`, `runtime.rs`, `config_plan.rs`): the kernel field `fields.applicableWhen` (a BOOLEAN formula, `core_model::kernel`; migration column `applicable_when`); core-metadata `conditions` (`Plan`, compiled once per definition version beside the rules; `problem` (R1–R3 at save: `FORMULA_INVALID`, `SELF_REFERENCE`, `PROTECTED_FIELD`, the cycle through conditions and formula sources), `standing` (R5), `reads`/`expression_reads` (what a condition reads, transitively), `judge` (write stage 8a′, `ApplicabilityHook`, after stage 8a and before 8b quota: `notApplicable` and `nullable` on the merged record, encrypted fields by `filled` only, a create's non-applying default dropped), `violations` (the plan's count, `store::page_with_filled`)); `formulas::reference_edges` (the condition's reads restrict deletes, R4); `define` (`applicableWhen` in a definition, sources written first); `collection_schema` (served unless it reads a hidden field, R16); core-authz `field_access::condition_refused` (R13 both ways: a hidden source closes the field, a hidden conditional field closes its sources) and `config_plan::condition_violations` (`meta.conditionViolations`, setting `config.plan.condition-check-max-records`). Tests: `core_metadata::conditions::tests`, `pipeline::tests::applicability_*`, `formulas::reference_tests::a_condition_restricts_the_deletes_of_what_it_reads`, `core_authz::field_access::tests::condition_source_hidden_refuses_write`, `core_authz::views::tests::required_conditional_field_must_be_placed`, DB tests `records_it::conditional_fields`, `authz_it::config_items::plan_reports_condition_violations` | p8/13 |
| `crates/core-metadata`, `crates/core-api`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p8/16, derived values (`docs/errors.md` → Derived values; **security paths** core-api `records.rs`, core-authz `runtime.rs`): the kernel field `fields.derive` (`derive.v1`, migration `0124_field_derive.sql`; `core_model::Field.derive`, `FieldSpec` unchanged); core-metadata `derive` (`Rules`: the `fields` validator, R1–R5 at save (`FORMULA_INVALID` with `RETURN_TYPE`, `SELF_REFERENCE`, `PROTECTED_FIELD`; `VALIDATION_FAILED` at `derive/lookups/<name>` and for a cycle), and the `fields` delete guard and deactivation check, `409 IN_USE` for a field a derivation reads here or as a lookup's target (R6); `Stage`, write stage 6c (`hooks::DeriveHook`, bound by `derive_every`, after 6b and before 7): the plan compiled once per definition version of the collection and its lookups' targets, R8's running set in dependency order, one read per (reference, id) with the writer's read decision (`LookupScope`, carried by `Request::with_lookups`), `403 FORBIDDEN` `derivedSourceHidden` (R14), `422 DERIVED_VALUE_ERROR` (R13, R15), R10's `computed` refusal in stage 1–5; `runs_for` (R16: the writers stage 8a judges)); `formulas::{with_inputs, with_typed_roots, logical_type}`, `reference_edges` (`/derive/expression`, `/derive/lookups/<name>/reference`); `schema` (a non-editable derived field is `readOnly`, a derived one never `required`); `collection_schema` (serves `derive`, `project` reduces it to `{editable}` when a source is hidden, `DefinitionView.elsewhere`); `define` (`derive`, sources first); `rollups::FORMULA_FIELD` (C6); core-api `records` (`CallerReader` as `LookupScope` on the HTTP, bulk, tool and seed writes), `formula_checks` (`lookups`); core-authz `runtime::definition_view` (`elsewhere`). Tests: `core_metadata::derive::tests`, `pipeline::tests::derivation_skips_import_and_migration_only`, `formulas::reference_tests::a_derivation_restricts_the_deletes_of_what_it_reads`, `collection_schema::tests::non_editable_derived_is_read_only`, DB tests `records_it::derived_values` | p8/16 |
| `crates/core-metadata` | spec p2/27: `rollups` (stage 10c `Pipeline::maintain_rollups`: lock the parents, aggregate in a later statement, write only a change; the `fields` hooks: checks, the backfill under `DdlOp::LockTableShare`, delete and deactivate guards answering `409 IN_USE`), `auto_number` (stage 9 `assign`, the `auto_number_counter` row of a field) | p2/27 |
| `crates/core-authz` | **security path**, spec p2/34: `slots` (the save hooks of `ui-slot-assignments` and the guard on assigned views) | p2/34 |
| `crates/core-metadata`, `crates/core-authz` | spec p2/41 → Copy: core-metadata `ui_messages` (the `ui-messages` save hook `ui-message-rules`: text shape, `messageKeyReserved`, `messagePlaceholders`; the pure catalog: locale chain, merge, `version`, the label key); core-authz `ui_messages` (**security path**: `GET /{slug}/api/ui/messages`, `read`, the catalog the manifest hashes into `messagesVersion`), `views::caller_facts` (the setup bit, one SQL definition with admission); core-api `ui_manifest::overlay_labels`, `with_messages_version`; the seed is generated by `core_model::package::tests::ui_messages_seed_is_generated` from `metadata/ui-messages.en.json`, a link to kn-shell's `mfe/setup/messages/en.json` (`docs/ui-routes.md` → Messages) | p2/41 |
| `crates/core-authz` | **security path**, spec p2/29: `views` (`GET /api/ui-views/{name}/render`, `POST /api/ui-view-validations`, the save hooks of `ui-views` and `ui.views.*` tenant requests, the manifest's static view filter; the annex read sequence) | p2/29 |
| `crates/core-authz`, `crates/core-api`, `crates/core-views`, `crates/kn-core` | **security path**, kn-dev spec p8/10 (agent views; kn-protocol `openapi/core/agent-views.yaml`): `ui-views.offeredToAgents` (migration `0120_ui_view_offered_to_agents.sql`; `views::offer_problem`, `422 VIEW_NOT_OFFERABLE` for a `setup` or `watch` view), `views::Views::admit_for_agent` and `AgentSession` (the render's fences, observation, proof and ticket in one session; `PROOF`'s `$8` adds every offered view, false on every other path; `Proof::visible_for_agent`: `offeredToAgents` for `AgentRule::Offered`, area `app` or `portal` (`portal` only for a `PORTAL` caller), `formFactor` `standard`; a delegated request's grant is `false` and the setup bit never opens a view, its `requiredPermission` is the caller's own profile's, the one exception `delegated::tests::no_raw_profile_read_for_delegated` names), `agent_views` (`GET /{slug}/api/agent-views` (cursor pages, `page[size]` 1–200), `…/agent-views/{name}`, `…/agent-record-pages/{collection}`; `routes` from the manifest's filter, view targets admitted as pages; the default record page from `core.app.record`'s row and the tenant's component versions, `default_definition`); a delegated caller's record page and the definition's `relatedLists` read on the compiled bundle (`runtime::Authorization::allows`, `read_fields`: the record gate's decision on the meet, field visibility included), `access::load` only before a bundle is compiled; core-api `ui_manifest::{record_page_candidates, record_page_winner, opened_routes}` (the manifest's `applicable` and `resolve`); core-views `route_params`. `renderUiView` keeps refusing a delegated request. Tests: `core_authz::agent_views::tests`, `core_api::ui_manifest::tests::record_page_and_manifest_share_resolution`, DB tests `authz_it::agent_views` | p8/10 |
| `crates/core-authz` | **security path**, spec p2/41 (`docs/authorization.md` → Setup grade and author limits): `author` (`VIEW_AUTHOR_NOT_PERMITTED`: placements on `ui-views`, `ui-routes`, `ui-slot-assignments` the author could not do), `views` (setup grade from the embedded catalog, reserved view names `viewNameReserved`, `VIEW_CHROME_OUTLET`), `routes` (setup rows list only setup-grade permissions; setup-category rules) | p2/41 |
| `crates/core-authz` | **security path**, spec p2/25 (`docs/authorization.md` → Owner scope and the guest principal): `compiler` (`OwnerRule`, `Subject`, `decide`; `allowed_all`, every collection's four answers for `/api/me/permissions` with the request entities validated once, spec ops/request-latency F), `runtime` (`guest_preflight`, `target_decision`), `records` (`RecordCaller::Guest`, `BundleCascadeAuthority`), `profiles` (`GuestRules`); core-metadata `owner_rules` and the pipeline's owner stage; core-api's guest preflight and `field_gate::guest_names`; core-query `grammar::guest_names`, `scope::in_scope` | p2/25 |
| `crates/core-config-tree` | spec p2/20: the portable tree codec: paths, sidecars, env overlays, manifest, digest, `verify`; no database or HTTP, `kn config export` shares it | p2/20 |
| `crates/core-config-git` | spec p3/15, pure (no database, no network: every call through `transport::Transport`, which kn-core implements over kn-egress): `client` (the GitHub client bound to one repository and one token: the only URL builder, C13 headers, limits, rate limits first, checked answers, the derived pull request link), `compare` (git blob ids, the listing walk, the comparison under `core_config_tree::path::managed`), `push` (one attempt through the `PushHost` port), `drift` (one run, `DriftExport`, `DriftOutput`), `code` (C11), `testing` (feature: `FakeGitHub`, `Scripted`, `MemoryHost`) | p3/15 |
| `crates/kn-core`, `crates/core-settings`, `crates/core-authz`, `crates/core-jobs` | spec p3/15 (`docs/config-git.md`): kn-core `config_git` (`request`: `POST /{slug}/api/config-git-pushes`, the copy of the connection, the queue job, the audit, the pruning; `push`: the queue kind `core.config-git.push`, the re-admission and the `PushHost` over `store`; `drift`: the job type `core.config-git.drift`; `store`: the only Rust that names `config_git_push` and `config_git_save_branch`; `transport`: `EgressTransport`, **security path**), `vault::config_git` (**security path**: the `config.git` capability, the tenant read windows and their closer, the task `vault tenant read windows`); core-settings (the `local` definition flag, the `git-ref-name` check, the tenant credential reference read `FOR SHARE`); core-authz `config_export::export_for_drift` (only a `DriftExport` reaches it) and `hooks::ManagedByGit` (a local setting passes `block`); core-jobs `engine::workers_with` (`Extra`: a host's queue kinds and job types) | p3/15 |
| `crates/core-config` | spec p2/31: `tree` (a request's files as items, overlays and sidecars, with limits), `plan` (the comparison, the digest, step order, access and destructive flags); spec p2/36: `bundle` (manifest, seed records, bundle digest, seed ids, provenance decisions); kn-dev spec p5/20: `tree::items` (the items form: `derive` places each `{configType, content}` at spec p2/20's path for its natural key and turns an `x-kn-env` literal into a placeholder and an overlay entry, so the result is an authored `merge` tree; `deletes` checks named deletes, `Desired.deletes`, which `plan::compute` joins to the delete set; problems at `/data/attributes/items/<n>…` and `…/deletes/<n>`, `PlanError::Items`); no database. The coordinator is `core_authz::config_plan` (`Source::Items`: always `merge`, never with `files` or a bundle; the same parse serves plans, applies and approvals); `docs/config-types.md` → Plan and apply. DB tests: `authz_it::config_items` | p2/31, p5/20 |
| `crates/core-authz` | spec p2/20: `config_export` (`POST /{slug}/api/admin/config/exports`, docs/config-types.md); spec p2/08: `config_api` (`/{slug}/api/admin/config/**`: types, items, graph, dependants and dependencies); spec p2/19: `config_audit` (`GET /{slug}/api/admin/config/audit` and `…/audit/{id}`, the setup audit trail and its entries, docs/config-types.md) and the VIEW_SETUP gate on config history (`RecordGate::setup_history`) | p2/08, p2/19 |
| `crates/core-metadata` | spec p2/41: `packaged` (a row's embedded content by natural key; every packaged row of a collection, for safe mode), `reset` (the one reset engine: one row or the admin set, collisions and `disableColliding`, the tenant fence; `PlatformWriter::UI_RESET`; writes dependencies first and judges guard G5 once per batch, `Pipeline::with_judged_cycles`), `provenance::{record_reset, record_recreated, package_update}` | p2/41 |
| `crates/core-authz` | spec p2/41: `config_reset` (`POST /{slug}/api/admin/config/item-resets` and the cross-tenant `…/admin/tenants/{id}/config/item-resets`; past the `Views::begin_write` session's deadline, `views::WRITE_BUDGET`, a reset answers `503 DATABASE_BUSY`), `config_api::packaged` (`…/items/{key}/packaged`, `packageUpdate`); **security path**: `safe_mode` (`/{slug}/api/ui/safe/**`, eligibility, the packaged manifest, views and copy, `ui.safe-mode.entered`), `views::render_packaged` | p2/41 |
| `crates/kn-core` | spec p2/41: `ui_reset` (`kn-core ui reset`, `cli::UiCommand`, `cli::ui`/`ui_with`; runbook `docs/runbooks/admin-recovery.md`) | p2/41 |
| `crates/kn-core` | `tests` (kn-protocol's `schemas/config/types/*.v1.schema.json`, which each generated config type schema must equal; `KN_UPDATE_DOCS=1` writes the generated ones into kn-protocol); `schemas/` is a link to kn-protocol's `schemas/` (kn-dev spec ops/monorepo D6): the schemas `core_model::protocol` embeds and the published generated ones, `schemas/metadata/package.v1` and `field-type.v1` included | p2/08 |
| `crates/kn-core` | `settings` (the explicit settings wiring: the pool's timeouts, the `settings load` startup task, the `settings events` background task, every `Live` knob, the body limit, stream values) | p1/04 |
| `crates/core-metadata`, `crates/core-config`, `crates/core-api`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p5/02 (`docs/config-types.md` → Sign-in methods; **security paths**: core-authz `internal/sign_in.rs`, `internal/template_variants.rs`, `identity_copy.rs`, `config_plan.rs`, `package_apply.rs`, `records.rs`): core-metadata `auth_methods` (hook `auth-method-rules`: the JSON schemas, `AUTH_METHOD_NOT_SERVED`, `AUTH_METHOD_PROVIDER_UNEXPECTED`, `AUTH_METHOD_DUPLICATE`; the lockout guard `lockout`/`lockout_in` and `locks_out`), run before commit by core-api's record routes and seed batch, core-authz's config apply and module package apply, core-metadata's `loader` install (package load, provisioning) and `reset`, under the tenant metadata fence (`store::Tx::security_fence`, core-authz `records::guards_metadata`); core-config `plan::lockout` (a plan's end state: `blocked`, `blockedBy`); core-metadata `ui_messages` (area `identity`: `messageAreaReserved`, a locale variant takes the packaged area, never in the catalog); core-authz `identity_copy` (access hook `identity-copy-permission`: `MANAGE_USERS` for identity and `label.auth-methods.*` rows), `internal::sign_in` (`GET /internal/identity/sign-in/{tenantId}`), `internal::template_variants` (the tenant-scope theme, logo origins, the variants' `brand`); kn-core migration `0091_auth_methods.sql`, `authz_it::auth_methods`, `authz_it::sign_in` | p5/02 |
| `crates/core-metadata`, `kn-core/metadata` | kn-dev spec p5/05, MFA (`docs/config-types.md` → Sign-in methods; **security path** core-metadata `auth_methods.rs`): `auth_methods` serves `mfa.required` `never`, `always`, `profiles` (`SERVED_MFA`); rule 4a, each `mfa.profiles` name a tenant profile (`AUTH_METHOD_PROFILE_UNKNOWN` at `mfa/profiles/<i>`, `meta.profile`, one query with `profiles`); rule 4b, `mfa.acceptAmr` only on `ACCEPT_AMR_KINDS` (`oidc`; else `AUTH_METHOD_NOT_SERVED` at `mfa/acceptAmr`); `sort_sets` sorts `mfa.profiles`, `mfa.acceptAmr` and `profiles` on write. A named profile is a restricting reference by data: `x-kn-ref` on `auth-method-mfa.v1`'s `profiles.items`, so G2 answers `409 IN_USE` (dependants `auth-methods`), and a config plan that deletes it answers the same `409` unless the same plan drops the name. Sign-in data passes `mfa` whole (`acceptAmr` included). Seeded metadata: the components `core.users.mfa` and `core.auth-methods.mfa-rule` (kn-shell's catalog), `core.users.detail`'s action, `kn.config-editor` 1.2.0 `fieldEditors` on `core.auth-methods.new`/`.edit`, the `core.mfa.*` and `core.mfaRule.*` `ui-messages`, the `event-types` rows `mfa.enrolled`, `mfa.locked`, `mfa.reset` (the last two triggerable, `MANAGE_USERS`). Tests: `core_metadata::auth_methods::tests`, DB tests `authz_it::auth_methods::{an_unknown_mfa_profile_is_refused, accept_amr_is_refused_on_a_password_method, a_profile_an_mfa_rule_names_cannot_be_deleted, a_profile_delete_with_the_rule_change_in_one_apply_passes}` | p5/05 |
| `crates/core-authz`, `crates/core-identity-data`, `crates/core-metadata`, `crates/core-flow-runs`, `crates/kn-core` | kn-dev spec p5/01 C11, C12, C17, C21 (`docs/authorization.md` → Delegated requests; **security paths**: core-authz `delegated.rs`, `principal.rs`, `caller.rs`, `compiler.rs`, `records.rs`, `access.rs`, `config_plan.rs`, `config_export.rs`; kn-core `module_routes.rs`, `record_tools.rs`): core-identity-data `me::Delegation` (`Principal.delegation`, `via()`); core-authz `principal::delegate`/`read_caller`/`intersect`, `delegated` (`side`, `conjoin`, `held`, `holds`, `fields`, the normalize hook `delegated-draft`), the two-sided `Compiled::decide`, `FieldAccess::meet`/`ProfileFields::meet`, the loader's delegation profiles (`service_grants::Grantable::delegation`: `delegationGrantable`), `access::load`'s meet; core-metadata `Actor::User.via`, `NewDataVersion.changed_via`, `RecordWrite.via`; core-api `changedVia`; core-flow-runs `flow_run.actor_via`; kn-core migration `0093_delegated_runs.sql`, `audit_writer` `actor_via_id`, `authz_it::delegated`, `audit_writer::it::a_delegated_event_stores_actor_via` | p5/01 |
| `crates/kn-core`, `crates/core-modules`, `crates/core-api`, `crates/core-search`, `crates/core-realtime`, `crates/core-flow-runs`, `crates/core-authz` | kn-dev spec p5/17 C5 and C20–C23 (**security paths**: `core-modules/`, `module_routes.rs`, `module_seed.rs`, core-authz `internal.rs`). **C5 stamping points** (`kn_telemetry::tenant::record`, never the attribute's literal: a CI guard): kn-jobs' run span `kn_jobs::RUN_SPAN` (the claim stays platform work) and its outcome `tenant_event!` `job run ended`; one root span per consumer delivery, stamped once the message names one existing tenant (`core_search::consumer::DELIVERY_SPAN`, `flow_records::DELIVERY_SPAN`, `flow_events::DELIVERY_SPAN`, `module_deliveries::DELIVERY_SPAN`); a flow step (`core_flow_runs::engine::STEP_SPAN`) and the run's outcome `tenant_event!` `flow run ended`; the outbox relay's per-row `kn_outbox::PUBLISH_SPAN` (never the batch) and the dead-letter `tenant_event!`; the realtime hub's socket, record delivery, scope recompute and `manifest.changed` spans; the `/internal/**` handlers that name a tenant, on the request span after their own check (core-authz `internal::named`/`stamp`, `internal::UNIT_SPAN` per tenant of `pats/last-used`, `vault::relay`, `internal` port calls, `edge::internal` tenant policies). Long-lived loops start with `kn_telemetry::spawn_detached`. Tests `telemetry_it` (`kn_telemetry::testing::Traced`). **C20**: `core_modules::seed::check_with_files` lets a native platform-tier distribution version (`serves_every_tenant`, `version_serves_every_tenant`) hold `module-routes.json` (each route `required`, `http`, no `actsFor` or `answer`, else `MODULE_ROUTE_NOT_ALLOWED`), and no UI code (kn-dev spec p4/16); `module_seed::register_with` writes its routes into `edge_route` (owner `module:<id>`, `edge::replace_routes_in`) in the version's transaction and a withdrawal deletes them; `module_routes` falls back to `core_modules::routes::platform_served` (read per call) and calls the module natively (`call_native`: `{native address}/routes{rest}?{query}`, `htu` `kn-native://<id>/routes{rest}`, the route claim; no address is `503 MODULE_UNAVAILABLE` `not-deployed`). **C21**: the package content reaches every tenant through the seeder's `Loader::run`. **C22** (amended by kn-dev spec p4/16 C12): a platform module's UI is its packaged catalog views; the manifest lists no module bundle. **C23**: the seed wait is the distribution set's, data-driven. No kn-core source names kn-observability; tests use the generic fixture `testing::platform_module`. Tests: `core_modules::seed::tests`, `module_seed::tests::register_writes_and_withdraw_deletes_platform_edge_routes`, `modules_it::routes::platform_module_*`, `modules_it::platform_content`, `ui_manifest_it` | p5/17 |
| `crates/core-identity-data`, `crates/core-modules`, `crates/core-authz`, `crates/core-metadata`, `crates/kn-core` | kn-dev spec p5/08, connected apps (`docs/config-types.md` → Connected apps; **security paths**: core-modules `connected_apps.rs`, `principals.rs`, core-authz `hooks.rs`, `profiles.rs`, core-identity-data `users.rs`, `connected_apps.rs`, kn-core `connected_apps.rs`): core-identity-data `connected_apps` (the `connected-apps` config type's defaults hook `connected-app-client-id` (`kca_` + 26 Crockford characters, C2) and validator `connected-app-rules` (the four kn-protocol schemas, the C3 combinations, `API_ACCESS_IMPLIED`; the redirect URI vectors `connected-app-redirect-uri-vectors.json`), `users::PrincipalOwner` (a service profile named `connected-app-<id>` is `CONNECTED_APPS`'s, every other one `MODULE_HOST`'s; `403 MANAGED_BY_CONNECTED_APP`); core-metadata `PlatformWriter::CONNECTED_APPS` (scope: `connected-apps` and the principal collections) and the pipeline's stage 9a `PreStoreHook` (a create's or update's system-maintained values written with the transaction after every check, so the answer carries them); core-authz `hooks::ConnectedAppSession` (C3a: a create or a widening update needs `amr` `oidc`, `403 CONNECTED_APP_NEEDS_SESSION`, whatever `config.apply.destructive-by-pat` says), `on_service_token` covers `Amr::App`, `profiles::ServiceProfiles` owner-aware; core-modules `principals::Owner` (`Install`, `App`; `rename`), `connected_apps` (the validator `connected-app-grants`: spec p4/03 C9's rules and `CONSENT_EXCEEDS_CALLER` on added grants only, against `catalog` read in the write's transaction; the pre-store hook and delete guard `connected-app-principal`: create on the first `client_credentials`, `set_grants`, `rename`, `suspend`/`resume`, retire at delete; the delete guards `connected-app-grant-prune` on `collections` and `fields`; `page`, `one`, `covers`); kn-core `connected_apps` (`GET /internal/connected-apps`, `GET /internal/connected-apps/{tenantId}/{appId}?caller=`, kn-protocol `openapi/internal/connected-apps.yaml`, `schemas/internal/connected-app.v1`); migration `0095_connected_apps.sql`; kn-dev spec p5/09 adds `requireConsent` (`0102_connected_app_consent.sql`, default true; `hooks::ConnectedAppSession` counts turning it off as a widening, by PAT or by a config apply), the internal row's `requireConsent` and `description`, the `consent.*` audit types and the account route `core.account.apps` with its menu item. DB tests: `authz_it::connected_apps` | p5/08, p5/09 |
| `crates/core-metadata`, `crates/core-authz`, `crates/core-api`, `crates/kn-core` | kn-dev spec p5/06, OIDC federation (`docs/config-types.md` → OIDC providers; **security paths**: core-metadata `oidc_providers.rs`, `oidc_providers/`, `auth_methods.rs`, kn-core `federation.rs`, `federation/`, `vault/oidc_client.rs`, core-authz `internal/sign_in.rs`): core-metadata `oidc_providers` (the `oidc-providers` config type's hook `oidc-provider-rules`: issuer, client id, scopes, credential type, `409 OIDC_PROVIDER_DUPLICATE_ISSUER`; an issuer change clears the discovered fields), `PlatformWriter::OIDC_DISCOVERY` (scope: the discovered fields), `auth_methods` (`profiles`, `AUTH_METHOD_PROVIDER_REQUIRED`, `AUTH_METHOD_PROFILE_UNKNOWN`; a named profile is a `by: key` reference of `auth-method-profiles.v1`, so G2 keeps it; the lockout guard `guard`/`guard_in` over every written guarded collection: a usable method has a ready provider with an active credential holding a secret and a `profiles` list a `MANAGE_USERS` holder can use); kn-core `federation` (the effect `oidc-discovery`, the queue kind `core.oidc-discovery` and `DiscoveryHandler` in `federation/job.rs`, the document checks in `federation/discovery.rs`, `POST /{slug}/api/oidc-provider-discoveries` with the cooldown `federation.discovery.min-interval-seconds`, the computed `redirectUri`), `vault::oidc_client` (the capability `identity.oidc-client`, `POST /internal/vault/capabilities/identity.oidc-client/reads`); core-authz `internal::sign_in` (sign-in data v1.1: `profiles` and `oidc` on each method); migration `0097_oidc_providers.sql` (`oidc_provider`, `oidc_provider_state`, `auth_method.profiles`, `kn_auth_methods_usable`, the deferred lockout triggers); the settings `federation.discovery.*`; the seeded pages `core.oidc-providers*`. DB tests: `authz_it::oidc_providers`, `authz_it::oidc_discovery`, `authz_it::vault::oidc_client_*`, `authz_it::auth_methods`, `authz_it::sign_in`. Kn-dev spec p5/07 (JIT provisioning, `docs/config-types.md` → Provisioning): `oidc-providers.provisioning` (`oidc_providers::provisioning_profiles`, `OIDC_PROVIDER_PROVISIONING_DOMAINS`, `OIDC_PROVIDER_PROFILE_NOT_ASSIGNABLE`); kn-core `federation::provision` (`POST /internal/tenants/{tenantId}/federated-users` behind `KN_INTERNAL_TOKEN`, kn-protocol `openapi/internal/federated-users.yaml`: create and reapply in one `TenantTx`, the receipt, audited `federated-user.provisioned`/`.remapped`, counter `kn.core.federated_users`); `PlatformWriter::FEDERATION` (scope: `users`); core-identity-data `signin::by_id` and the anonymization's receipt delete; sign-in data v1.2 (`provisioning`); migration `0098_jit_provisioning.sql` (`oidc_provider.provisioning`, `federated_user_receipt`); setting `federation.provisioning.max-request-bytes`. DB tests: `authz_it::federated_users` | p5/06, p5/07 |
| `crates/core-modules`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p5/14, the generic module-host pieces kn-mcp needs (`docs/modules.md` → Native installs, Module routes → Request headers, Acting routes → Every user collection; `docs/authorization.md` → Delegated requests; **security paths**): core-modules `seed::installs_natively` / `version_installs_natively` (a `tenant`-tier distribution version whose capabilities are all native: seeded, installable, its routes per install, `ws` refused), `call::send_route_native` and `NativeInstall` (the installed native route call: `aud` `kn-native://<id>`, `sub` the install id, a token and `ath`), `native::NativeClient::http`, `routes::ServedRoute::request_headers` (migration `0100_module_route_request_headers.sql`), `installs::grants` and `principals` (`userCollections`, migration `0099_delegated_user_collections.sql`), `plan::route_widening` and `user_collections_widening`; core-authz `delegated` and the compiler's delegation profile (`delegatedUserCollections`: every non-system collection, now and later); kn-core `module_routes` (`send_route`: the native branch, `502 MODULE_UNREACHABLE` `NOT_DEPLOYED`; `deadline_of`: the signed `route.deadline`), `module_routes::headers` (`forwarded` with the route's `requestHeaders`). No kn-core source names kn-mcp: tests use `testing::tenant_native_module`. Tests: `core_modules::seed::tests`, `core_modules::native::tests::installed_route_call_claims`, `module_routes::tests::assertion_carries_route_deadline`, `module_routes::headers::tests`, DB tests `modules_it::native_installs` (bodies in `authz_it/native_installs.rs`) | p5/14 |
| `crates/core-modules`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p8/07, OAuth resources (`docs/modules.md` → Acting routes → OAuth resources; **security paths**): core-modules `contributors::routes` (`OAUTH_RESOURCE_DISCLOSURE`, the capability's `oauthResource`), `plan::route_widening` (a route that gains `oauthResource` widens), `routes::oauth_resource` (the resource route a resource URI names: an `active` install's flagged served route, `kn_routes::module::route_resource_uri`), `call::Delegation.resource` and `token::DelegatedFor.resource` (the delegation grant request's `claims.resource`); core-authz `records::Identity::assertion_resource` (the assertion's `rsrc`); kn-core `module_routes` (an `amr` `app` caller on an acting route only with `rsrc` equal to the row's resource URI and the row's flag, else `403`; `metadata_url` and `Refusal::on_resource`: core's `401` on a resource route names the protected-resource metadata), `oauth_resources` (`GET /internal/oauth-resources/{tenantId}?resource=&caller=` behind `KN_INTERNAL_TOKEN`, kn-protocol `schemas/internal/oauth-resource.v1`). Tests: `core_modules::plan::tests::{route_widening_table, oauth_resource_widens}`, `core_modules::contributors::routes::tests::a_resource_route_discloses_oauth`, `core_modules::routes::tests::resource_module_reads_the_builders_prefix`, `module_routes::tests::core_401_on_a_resource_route_names_metadata`, `oauth_resources::tests`, `tests::consent_event_types_take_a_url_client` (C15), `core_settings::seed::tests::{client_metadata_settings_are_guards, tenant_allowed_hosts_narrow, oauth_resource_tenant_values_only_lower}` (kn-identity's definitions through the `modules` link), DB tests `modules_it::route_calls::{an_app_source_with_rsrc_mints_a_delegated_token, an_app_source_without_rsrc_is_403, rsrc_of_another_route_is_403, an_app_source_on_an_unflagged_route_is_403, the_grant_request_carries_the_resource}`, `internal_it::oauth_resources::{answers_an_active_flagged_route, unflagged_or_disabled_is_404, caller_holds_follows_the_route_permission}` | p8/07 |
| `crates/core-authz`, `crates/core-modules`, `crates/kn-core`, `kn/` | kn-dev spec p5/15 C6–C11, the config engine for a delegated caller (kn-mcp's config tools; `docs/authorization.md` → Config reads, plans and applies of a delegated caller; `docs/config-types.md` → Plan and apply, The read API; **security paths**): core-authz `config_api::Reach` (the type read on the meet, `readable`/`writable`, the narrowed graph), `delegated::{REFUSED_TYPES, PROFILE_PROOF_TYPES, DRAFT_TYPES, record_route_refuses}`, `config_plan`'s `Reason`/`Unwritable`/`not_writable` (`unwritable[].reason`, writability before consent), `for_caller` (activation needs a session, a delegated deactivation is destructive), `consent` (a delegated apply uses only its own user's approval; `destructive-by-pat` never covers it), `compared_kinds` (a merge plan compares the types it names and cascades), `config_apply.actor_via_id` (migration `0103_config_apply_actor_via.sql`, the `actorVia` relationship), `author::held` (the pinned meet); `kn config plan` prints each unwritable reason. Tests: `core_authz::config_plan::tests`, `core_authz::delegated::tests::{one_refused_types_constant, draft_types_are_one_list}`, `field_access::scans::apply_hooks_on_opened_types_read_the_pinned_principal`, `core_modules::plan::tests::delegated_setup_grants_are_setup_grade_and_bound`, `kn_core::tests::config_types_opened_by_kn_mcps_grants`, DB tests `authz_it::{config_api, config_items, delegated}` | p5/15 |
| `crates/core-model`, `crates/core-metadata`, `crates/core-identity-data`, `crates/core-authz`, `crates/kn-core` | kn-dev spec p5/03, email verification (`.claude/docs/tenancy.md` → Sign-in reads; **security paths**: core-identity-data `signin.rs`, core-authz `principal.rs`, `internal.rs`, kn-core `internal/email_verifications.rs`, `federation/provision.rs`): `users.emailVerifiedAt` (kernel field, system-maintained; `PlatformWriter::FEDERATION` holds it), migration `0101_email_verification.sql` (`email_verified_at` and the trigger `platform_user_email_verification_cleared`, which clears it on every email change); core-identity-data `signin::verify_email` (the narrow stamp: no history, no event, `updated_at` kept), `signin::by_email` (the lookup's `anyStatus`), `LoginMatch.email_verified`; `me::Principal.email_verified_at` (the internal principal's `emailVerified`, `/api/me` `emailVerifiedAt`); kn-core `internal::email_verifications` (`POST /internal/users/{userId}/email-verifications`: `KN_INTERNAL_TOKEN` plus a `Kn-System-Call` with `sub` `kn-identity` through `InternalCalls::system_call`, the call's `tenant_id` the body's `tenantId`; `204`, `404`, `409 EMAIL_CHANGED`); `federation::provision`'s create sets `emailVerifiedAt` only for `emailVerified: true`. DB tests: `authz_it::internal`, `authz_it::users`, `authz_it::federated_users::a_jit_user_is_verified_only_on_the_id_tokens_claim` | p5/03 |
| `crates/core-model`, `crates/core-metadata`, `crates/core-settings`, `crates/core-identity-data`, `crates/core-authz`, `crates/core-modules`, `crates/kn-core` | kn-dev spec p5/11, the headless portal's core half (`docs/config-types.md` → Portal fields; **security paths**: core-identity-data `connected_apps.rs`, `users.rs`, core-authz `hooks.rs`, `profiles.rs`, `users.rs`, core-modules `connected_apps.rs`, kn-core `internal/portal_signups.rs`): `users.signupPendingUntil` (kernel field, system-maintained) and migration `0105_portal_signup.sql` (`signup_pending_until`, the trigger `platform_user_signup_pending_cleared` that clears it on `ACTIVE`, the `connected_app` portal columns); `PlatformWriter::PORTAL_SIGNUP` (scope `users`, holds `emailVerifiedAt` and `signupPendingUntil`, `runs_quota`); the quota member `expires` (`core_metadata::store::count_unexpired`, `core_settings::quota`; `quota.max-portal-users` names `signupPendingUntil`); core-identity-data `connected_apps` (`signInLinks`, `selfSignup`, `signupProfile`, `initiateLoginUri`: `portal_problems`, `initiate_login_problem`, `signup_profile_eligible`), `users::ServiceUsers` (an `ANONYMIZED` row may have no email); core-authz `hooks::ConnectedAppSession` (the portal fields widen), `profiles::SignupProfiles` (`409 PROFILE_USED_BY_SIGNUP`, `409 PROFILE_IN_USE`); core-modules `connected_apps` (internal row v1.1); kn-core `internal::portal_signups` (`POST /internal/tenants/{tenantId}/portal-signups`, `…/{userId}/activation`, `…/expired`: `KN_INTERNAL_TOKEN` plus kn-identity's `Kn-System-Call` for the path's tenant; kn-protocol `openapi/internal/portal-signups.yaml`, `schemas/internal/portal-signup.v1`). Tests: `core_identity_data::connected_apps::tests::{portal_field_refusals, initiate_login_uri_rules}`, `core_metadata::quota::tests::an_expired_row_does_not_count`, DB tests `authz_it::portal_signups` | p5/11 |
| `crates/core-authz`, `crates/core-tenancy`, `crates/core-config`, `crates/core-metadata`, `crates/kn-core`, kn-sdk-rust `kn-service` | kn-dev spec p6/03, sandboxes (**security paths**: core-authz `sandboxes.rs`, core-tenancy `sandboxes.rs` and `provision.rs`, core-config `copy.rs`, kn-sdk-rust `kn-service/src/tenancy.rs`): core-authz `sandboxes` (`/{slug}/api/admin/sandboxes[/{id}]`, `…/{id}/refresh-plans`, `…/refreshes`, `…/archives`, every answer `no-store`; admission `MANAGE_SANDBOXES` with `ACTIVE` `INTERNAL`, writes need an `oidc` session, `403 SANDBOX_NEEDS_SESSION`; list and get are the generic read of `sandboxes`; `SandboxRuns`, the queue kinds `core.sandboxes.provision` and `core.sandboxes.archive`, wired in `service()`'s `Engines.handlers`; `owner_caller`, the owner evidence; `apply_limits` as `SANDBOX_LIMITS`, `decommission` as `SANDBOX_LIFECYCLE` under the sandbox's export guard), `config_plan::{sandbox_plan, sandbox_apply}` (a scoped `full` plan as the owner's sandbox user, `config_apply.origin` `sandbox-owner`, the create copy's consent only on a pristine sandbox, `409 SANDBOX_CHANGED_BEFORE_COPY`), `config_export::export_scoped`, `api::sandboxes_changed` (a parent's status change emits one `ConfigChanged` per sandbox), `grant` (`400 SANDBOX_USER`); core-tenancy `sandboxes` (`SandboxRow`, `SandboxRequest`, `SandboxTarget`, `SandboxOwner`, `RunToken`, `InheritKeys`, `Inherited`), `provision::provision_sandbox` (one `PlatformTx` labelled `sandbox-provision`; a plain tenant's slug holding `--` is `400 reserved`), the registry's `parent_tenant_id` and routability through `kn_service::tenancy::routable`; core-config `scope` and `copy` (the excluded types and settings, the owner rebinding); core-metadata's writers `SANDBOXES`, `SANDBOX_PROVISION`, `SANDBOX_LIMITS`, `SANDBOX_LIFECYCLE` and their closed scopes (`pipeline::sandbox_scope`); migration `0106_sandboxes.sql`; the settings `quota.max-sandboxes`, `sandboxes.excluded-types`, `sandboxes.excluded-settings`, the definition flag `sandboxInherit`; the seeded page `core.sandboxes` (kn-shell's block `kn.sandboxes`). DB tests: `authz_it::sandboxes` | p6/03 |
| `crates/kn-core`, `crates/core-modules` | kn-dev spec p6/04 C6 (**security path** `internal/`): `internal::record_access`, `POST /internal/modules/record-access` behind `KN_INTERNAL_TOKEN`: a native platform module forwards the assertion core signed for its call, and core answers whether that call's principal may `read` or `update` named records of one collection, or (a job) whether they `exist`. The caller and tenant come from the assertion, never the body; the principal follows the `htu` path (`/routes/…` the user, `/ports/…` the install's `SERVICE` principal, `/jobs/…` `exists` only); only a distribution module whose manifest declares `recordAccess` may ask (`core_modules::manifest`). The decision is `record_tools::principal_record_access` (the `GET` or empty-`PATCH` decision in a rolled-back `TenantTx`) or `record_tools::records_exist`. Errors: `docs/errors.md` → Record access. Tests: `internal::record_access::tests`, DB tests `authz_it::record_access` | p6/04 |
| `crates/kn-core`, `crates/core-metadata`, `crates/core-vault`, `crates/core-flow-runs`, `crates/core-config`, `crates/core-authz` | kn-dev spec p6/10, API calls from flows (**security paths**: kn-core `api_calls.rs`, `api_calls/`, `vault/api_operation.rs`; core-metadata `apis.rs`, `egress_hosts.rs`; core-vault `capabilities.rs`, `headers.rs`; the package files of `.github/security-paths.yaml`): core-metadata `apis` (the `apis` config type: `baseUrl` normalized and on an approved host, `egressHostNotApproved`; the operations of Annex A; the effect that writes each operation's derived `flow-tools` row `api.<api>.<operation>` of kind `api-operation` as `PlatformWriter::API_TOOLS`, refused to every other writer `derivedRow`, `DerivedTools` keeps them out of every tree) and `egress_hosts` (`egress-hosts`: the host grammar, `net.egress.allowed-ports`, the audit hook `egress-host.approved`/`.removed`); core-authz `hooks::EgressHostConsent` (an add or a `host`/`port` change on a PAT needs R49's consent); core-config `plan::opens_egress` (that step is destructive) and `derive_api_tools` (a plan derives the rows of its planned APIs in memory); core-vault `headers` (the deny list), the types `api-key`, `basic-auth`, `bearer-token` and `capabilities::flows_api_operation`; core-flows `AVAILABLE_TOOL_KINDS` gains `api-operation`; core-flow-runs `tools::{ApiTool, ApiCall, ApiEntry, ApiAnswer, ApiSlot}` and the engine's `api` dispatch (the outer timer, `Deferred`, `flow_run.deferrals`, `key_attempt`); kn-core `api_calls` (the pure rules: error names and causes, the default retry, the timeout chain, the `Idempotency-Key`; `request` builds the call, `response` reads it, `redact` takes every injected value out), `api_calls::caller` (`Caller`, the engine's `ApiTool`: the item, the operation, the approval read in the step's `TenantTx`, the budget `api_call_budget`, the policy from `apis.call.private-hosts` only, the credential through `vault::api_operation::Reader`, `kn-egress`; span `api.call`, metrics `kn.api.calls`, `kn.api.call.duration`), the settings `apis.*`, the quotas `quota.apis` and `quota.egress-hosts`, migration `0107_api_operations.sql`, the seeded page `core.apis` and its routes. The api tools resolve through `Wiring.module_lookup` without `NeverLocal`. Tests: `api_calls::tests` (the `process` module runs `authz_it::apis::bodies` against a local HTTPS API), `api_calls::request::tests`, `api_calls::response::tests`, `vault::api_operation::tests`, `core_metadata::apis::tests`, `core_metadata::egress_hosts::tests`, `core_vault::capabilities::tests`, DB tests `authz_it::apis` | p6/10 |
| `crates/core-modules`, `crates/kn-core` | kn-dev spec p6/08 C16, module quotas (`docs/modules.md` → Module quotas; **security path** `crates/core-modules/`): `manifest` (`quotas[]` is a keyed list; `QUOTAS_NEED_REGISTRY`, `quotasNeedRegistry` at `/quotas` for a fetched or seeded version), `quotas` (`declared`, `setting_key` `<moduleId>.quota.<key>`, `definition` (the derived platform `period` quota: category `quota`, protected, `exposure: admin`, scopes platform, tier, tenant, owner `module:<id>`), `problems` (the derived definitions through `core_settings` definition and quota checks, at `/quotas/<n>/key`), `derive` (the registration's upsert in its `PlatformTx`, a `ConfigChanged` of `setting-definitions` per changed row, `DeriveError::Owned` is `409 CONFLICT`), `consent` (the plan's `consent.quotas`), `add`: `POST /{slug}/api/module-quota-consumptions` (route `core.module-quota-consumptions`: an active install's `SERVICE` principal `403`, the body `400`, a declared quota `404`, then `QuotaMeter::consume` in the tenant's `TenantTx`; `409 QUOTA_EXCEEDED` consumes nothing; `503` before the catalog has the definition)); `api::ModulesState::with_quota_meter`. Tests: `core_modules::quotas::tests`, DB tests `authz_it::module_quotas` | p6/08 |
| `crates/kn-core`, `crates/core-api`, `crates/core-metadata`, `crates/core-authz` | kn-dev spec p6/09, bulk record jobs (`docs/query.md` → Bulk record jobs; **security paths**: kn-core `bulk_jobs.rs`, `bulk_jobs/`): `bulk_jobs::create` (`POST /{slug}/api/bulk-jobs`: the shape, the caller (a user, no delegation), the grants per operation, the match field, the active limits, the parse slot, the decode and `parse`, the column checks; the job through the record entry with an `InputOnly` the routed write keeps), `parse` (CSV, JSON, xlsx under `bulk.*` limits), `hooks` (`bind`: create-only access, results read-only, the cancel lock, the create stamp and active recount under an advisory lock, cancel-only, the start effect that stores the rows and enqueues the first batch, the delete guard), `batch` (`BatchHandler`, queue kind `core.records.bulk`: the owner's run identity, the creating credential's check (`store::credential_live`), the batch's own timeout (`BATCH_TIMED_OUT`, retried), each row in a savepoint through `core_api::records::bulk_call`, `give_up`), `progress` (the job's counters as `PlatformWriter::BULK_JOBS`), `pace`, `store` (the only Rust that names `bulk_job_row` and `bulk_job_result`), `results` (`GET …/{id}/results`, JSON:API or a CSV streamed page by page), `extension` (the per-reader `fileName`, `columns`, `recordId`, `errors`; `served_inputs`: the write-only `file`), `retention` (`core.bulk-jobs.retention`: orphans, then the sweep); `settings::RouteBodyCap.derive` and `bulk_body_cap`; migration `0109_bulk_jobs.sql`; the settings `bulk.*`, the permission `BULK_RECORD_JOBS`, the audit events `bulk-job.*`, the seeded pages `core.bulk-jobs*`. Tests: `bulk_jobs::*::tests`, `settings::it::route_body_cap_derives_from_the_file_limit`, DB tests `authz_it::bulk_jobs` | p6/09 |
| `crates/core-query`, `crates/core-metadata`, `crates/core-api`, `crates/core-model`, `crates/core-catalogs` | kn-dev spec p2/42 part 1, trees (`docs/query.md` → Trees, `docs/config-types.md` → Trees; **security paths**: `core-metadata/src/pipeline.rs`, `core-api/src/records.rs`, the setting definitions): `FieldSpec.hierarchical` (kernel field `fields.hierarchical`, migration `0114_hierarchical_fields.sql`; `core_metadata::fields` and the package check allow it only on a self lookup), core-catalogs `Operator::{AncestorsOf, DescendantOf}` in `Family::Hierarchy` (no storage type), core-query `hierarchy` (`Walk`, `bind`, the recursive CTE with `CYCLE`, `truncated`; `grammar::hierarchical`, `Condition::Hierarchy`, `sql::walk_order`, `Engine::truncated`), core-api `records` (`query.hierarchy.max-depth`, `meta.truncated`, the walk bound on lists and `_aggregate`), core-metadata `hierarchy` (stage 7's `422 HIERARCHY_CYCLE`) and `hierarchies` (the `ui-hierarchies` validator `ui-hierarchy-rules`; migration `0115_ui_hierarchies.sql`). DB tests: `records_it::hierarchy`, `core_query::hierarchy::tests` | p2/42 |
| `crates/core-authz`, `crates/core-identity-data`, `crates/core-modules`, `crates/kn-core` | kn-dev spec p8/06 R3–R5, read-only delegated grants (`docs/authorization.md` → Read-only delegated grants; **security paths**): the catalog flag `delegationReadable`, the manifest's `permissions.delegated.readOnlySystem` (core-modules `installs::grants`: check `delegated-read`, the bound `CONSENT_EXCEEDS_CALLER`, consent and widening `plan::read_only_system_widening`), stored as the delegation profile's attribute `delegatedReadOnlySystem` (`principals`, migration `0119`); core-identity-data `Principal.read_only_system`, `read_intent`, `has` (a read-only name passes a read only) and `has_write`; core-authz `delegated::{COMPUTE_ONLY, read_intent, holds_for_read}`, `principal::read_only`, `ProfileInput.read_only` (read on `Action::Read` only), `access::Grants.read_only`, the internal principal read's `?via=`. Tests: `core_authz::delegated::tests`, `core_modules::plan::tests::{read_only_system_needs_delegation_readable, read_only_system_is_consented_and_widens, delegated_setup_grants_are_setup_grade_and_bound}`, DB tests `authz_it::read_only` | p8/06 |
| `crates/kn-core`, `crates/core-authz` | kn-dev spec p8/06 R8–R14, operation plans (`docs/errors.md` → Operation plans, runbook `docs/runbooks/jobs.md` → Operation plans that do not settle; **security paths**: `crates/kn-core/src/operation_plans.rs`, `operation_plans/`, core-authz `agent_tier.rs`): core-authz `agent_tier` (`PLAN_ROUTES`, checked against kn-protocol's `generated/agent-tools.json` by `routes::tests::agent_tier_matches_the_contract`; `operation_needs_approval`, `collection_needs_approval`); kn-core `operation_plans` (`catalog`: the plan-tier operations and their schemas from `agent-tools.json`; `api`: `POST`/`GET /{slug}/api/operation-plans`, `GET`/`PATCH …/{id}` (withdraw only), every answer `no-store`; `gate`: drafting counts a delegated caller's read-only grants; `consume::layer`, the route layer in `routes::routes()`: a delegated request to a refusable plan route is `403 OPERATION_NEEDS_APPROVAL`, a request with `Kn-Operation-Plan` is reserved before the handler and its outcome recorded by status after it (D10); `internal`: `POST /internal/operation-plans/{id}/reservations` and `…/outcomes` behind `KN_INTERNAL_TOKEN`, for kn-identity and kn-notify; `sweep`: the job type `core.operation-plans.sweep`; `store`: the only Rust that names `operation_plan`, migration `0119_operation_plans.sql`; `audit`: the `operation-plan.*` events); the settings `operations.plans.*`. Tests: `operation_plans::tests`, `routes::tests::agent_tier_matches_the_contract`, DB tests `plans_it` (bodies `authz_it::operation_plans`), `authz_it::delegated::{a_plan_tier_route_is_operation_needs_approval, a_plan_collection_write_is_operation_needs_approval, config_routes_keep_p5_15}`, `authz_it::sandboxes::a_delegated_refresh_plan_stays_refused` | p8/06 |
| `crates/core-views`, `crates/core-model`, `crates/core-metadata`, `crates/core-authz`, `crates/core-api`, `crates/kn-core` | kn-dev spec p8/14 PR 1, icons (`docs/config-types.md` → Icon names; **security paths**: core-authz `config_plan.rs`, `collections.rs`, core-api `ui_manifest.rs`): core-views `icons` (`is_well_formed`, `is_valid`, `MAX_LENGTH`; `build.rs` embeds kn-protocol `ui/icons/icon-names.json` one name per line, so kn-ui-core and the WASM share it) and `value`'s `x-kn-icon` prop check (`VIEW_PROP_INVALID`, corpus case `icon-prop-unknown`); core-model `FieldSpec.icon` (emits `x-kn-icon`), `CollectionSpec.icon`, the kernel field `collections.icon` (migration `0122_collection_icon.sql`), `OptionValue.icon`; core-metadata `schema::Annotation::Icon` and `schema::icon_attributes`, `icons` (`IconCheck`, the validator `icon-check` of every config type whose schema marks a member, `400 iconUnknown` at the member's pointer, a stored name not judged again; `problems`, `item_problems`), `collection_schema` serves `icon`, `define` takes it; core-authz `config_plan::icon_problems` (`422 ICON_UNKNOWN`), `collections::ATTRIBUTES`; core-api `ui_manifest` (a link without an icon takes its route's, then its bound collection's; a collection link its collection's); kn-core `migrate::unknown_icons` (the step `clear-unknown-icons`), the setting `ui.icons.recent`. Tests: `core_metadata::icons::tests::{grammar, alias_resolves, unknown_flag_refused, unknown_icons_are_refused_at_their_pointers, built_in_metadata_uses_set_names}`, `core_authz::config_plan::tests::plan_refuses_unknown_icon`, `core_api::ui_manifest::tests::a_link_takes_its_route_icon_then_its_collection_icon`, `migrate::unknown_icons::tests::{cleaned_removes_only_unknown_names, clear_unknown_icons}` (DB) | p8/14 |
| `crates/core-views`, `crates/core-model`, `crates/core-metadata`, `crates/core-authz`, `crates/core-api`, `crates/core-settings`, `crates/kn-core` | kn-dev spec p8/14 PR 2, value formats and field display (`docs/config-types.md` → Field display; **security paths**: core-authz `api.rs`, core-api `ui_manifest.rs`): core-views `value_format` (`problems`, `is_unit`, `FORMAT_MISMATCH`: R16's member-fits-kind, shared with kn-ui-core; `build.rs` embeds kn-protocol `ui/units.json`) and `value`'s `x-kn-value-format` prop check; core-model `fields.display` (`FIELD_DISPLAY_SCHEMA_ID`, migration `0126_field_display.sql`, also `list_view.column_display`) and the embedded `field-display.v1`, `column-display.v1`; core-metadata `value_display` (the `fields` validator `value-display`: R18's `format_kinds`, `takes_flag`, rules as BOOLEAN formulas with no encrypted read, `FORMULA_INVALID`), `collection_schema` serves `display` and leaves out a rule reading a hidden field, `define` writes ruled displays after every field, `plan_checks` runs the same judge; core-authz `list_views` (`columnDisplay`, `columnUnknown`), `metrics` (a metric `format`'s members), `api` (`/api/me`'s `locale`); core-api `ui_manifest::principal_locale` (R29); core-settings `formats.currency.default` (R30). Tests: `core_metadata::value_display::tests::{rule_reads_no_encrypted_field, format_kind_fits_the_type}`, `core_metadata::value_format::tests::member_fits_kind`, `core_api::ui_manifest::tests::principal_locale_falls_back_to_tenant_default` | p8/14 |
| `crates/core-metadata`, `crates/core-authz`, `crates/core-model`, `crates/kn-core` | kn-dev spec p8/17, the view language readable and view and field checks at plan (`docs/config-types.md` → Plan and apply; **security path** core-authz `config_plan.rs`, `views.rs`, `slots.rs`): core-model `protocol` embeds `ui/view.v1`, so `ui-views.definition` names it (`schema`) and the generated `ui-views.v1` holds it under `$defs`; core-metadata `plan_checks` (`CLASSIFIED`, every bound `ui-views`/`fields` validator as `plan` or apply-only with a reason; `EndState`, the snapshot with the desired items over it and the removed out; `FieldInputs`, `field_problems`: the one judge per rule the hook and the plan share: `fields::row_problems`, `formulas::rules::judge`, `conditions::save_problems`, `picklists::field_problem`, `rollups::row_problem`, `auto_number::problem`, `owner_rules::field_problem`); core-authz `config_plan::{checked_steps, save_problems, removed_nodes, write_problems, refused}` (the setting `config.plan.max-problems`, `meta.truncated`), `views::{PlanEnd, PlanViews, plan_problems, name_problem, judge_view}` (`TenantCatalog::load` over the end state), `slots::assigned_problems`, `error::ApiError::many`, `AuthzState::with_view_modules` (kn-core `distribution_module_ids`). Tests: `core_metadata::plan_checks::tests`, `core_authz::config_plan::tests::{end_state_overlays_desired_and_drops_deletes, a_plan_without_views_or_fields_checks_nothing}`, `kn_core::tests::plan_problem_settings_definition`, DB tests `authz_it::plan_checks`, `authz_it::delegated::a_delegated_plan_checks_views_on_the_meet` | p8/17 |
| `crates/core-org-tree`, `crates/core-tenancy`, `crates/kn-core` | **security path** (CODEOWNERS), kn-dev spec p9/01, the org tree model (`docs/schema.md` → Org tree, `docs/config-types.md` → Org node types): core-org-tree `bind` (the `org-nodes` hooks `org-tree-lock` (pre-lock, and the first defaults hook on a create: the tenant's tree lock before any row lock, `org-tree.lock-timeout-ms`), `org-node-root` (normalize and delete guard: `409 ORG_NODE_ROOT`), `org-node-tree` (validator: `required`, `rootTypeReserved`, `parentTypeNotAllowed`, `childTypeNotAllowed`, `HIERARCHY_CYCLE` from the closure, `quota.max-tree-depth`), `org-node-closure` (effect and delete prepare: the closure rows and the six `org-node.*` audits); the `org-node-types` hooks `org-node-type-parents` and `org-node-type-in-use`), `closure` (the closure SQL, the one move, `effectively_suspended`), `root` (`create_root`, the only Rust that inserts a root, and `has_root`); core-tenancy `provision` (the root in the provisioning transaction, sandboxes too); kn-core `migrate::org_tree` (the steps `create-org-tree-roots` and `rewrite-tenant-isolation`), `settings::org_tree_lock_timeout`. Migrations `0128_org_tree.sql`, `0129_tenant_isolation_init_plan.sql`. Tests `org_tree_it::*` | p9/01 |
| `crates/core-org-tree`, `crates/core-identity-data`, `crates/core-authz`, `crates/core-realtime`, `crates/kn-core` | **security path** (CODEOWNERS), kn-dev spec p9/02, assignments and tokens (`docs/authorization.md` → Assignments and bound credentials, `docs/schema.md` → Org assignments): core-org-tree `assignments` (the `org-assignments` hooks `org-assignment-rules` (R1's `409 UNIQUE_VIOLATION`, references, `delegationProfileNotAssignable`, `servicePrincipalAssignment`, a principal's rows its owner's), `org-assignment-events` (the `org-assignment.*` audits, `kn.inval.principal`, the PAT revocations of a suspend or delete), `root-assignment` (the `users` pre-store hook of R3: `profileId` is withheld from the store and written as the root assignment), the `org-nodes` delete guard `org-node-assignments` (`409 IN_USE`); `write_root`, the one writer of a root row outside the pipeline), `node_events` (`kn.inval.org-node.<id>` on a node's status change or move, the cutoff stamp of a move under a suspended node, the queue kind `org-node-pat-revoke` and `PatRevoke`); core-identity-data `assignments` (the live-assignment reads), `pats` (`MintBinding`, `revoke_bound`, `revoke_under_node`, `bind_to_roots`), `me` (`Principal.assignment`); core-authz `caller` (the bound live assignment), `principal`, `internal` (`?orgAssignment=`, the uses and subtree routes), `records`, `views`, `config_plan` (the caller's profile from the bound assignment), `users::RootAssignmentHolders` (C23 on a root row), `api` (`/api/me` relationships, `GET /api/me/org-assignments`), `pats` (the `orgAssignment` relationship); core-realtime (`kn.inval.org-node.>`); kn-core migration `0130_org_assignments.sql`, `migrate::org_tree` (the step `create-root-assignments`), `scans` (the classified `profile_id` readers), the test fixtures `src/testing/assignments.sql`. Tests: `authz_it::org_assignments`, `org_tree_it::assignments`, `realtime::it::a_*`, `schema::tests::{profile_id_has_one_writer, another_trigger_cannot_write_profile_id}` | p9/02 |
| `crates/core-model`, `crates/core-metadata`, `crates/core-storage`, `crates/core-query`, `crates/core-api`, `crates/core-authz`, `crates/core-org-tree`, `crates/core-wasm`, `crates/kn-core` | **security path** (CODEOWNERS), kn-dev spec p9/03, data-plane enforcement (`docs/schema.md` → Reach, `docs/query.md`): every `TenantTx` binds a node (`kn_db::NodeBinding`; the gate's `RecordGate::binding(identity)` from the assertion's `nid`, `root("…")` only on a path with no verified caller, each listed in `scans::root_bindings`; `scans::request_handlers_bind_the_caller`; p9/04 deleted `signed_in_at_node` and its scan). core-model `tree` (`ORG_NODE_FIELD`, the system relationship `orgNode`, `TreeScope`/`TreeReads`; migration `0131_tree_scope.sql`), core-metadata `tree_scope` (R13, R14 save rules, R17's change under the collection's lock: `409 TREE_SCOPE_IN_USE`, `meta.references` of a change that breaks a reference), `placement` (R24–R29: the create's stamp, moves, the reference rule per tree settings, master-detail children, `derive` lookups), core-storage `plan`/`reconcile` (the column, its index, the policy set; existing tables at the root, C10) and `engine::broken_references`, core-query `grammar::Reach` (`Condition::Reach`: an array to `org-tree.reach-array-max` (K, 2048), the closure subquery above it, C6–C9; the point probe for a by-id read), `constraint::unique_key` (R31's scoped name), `cascade` (R30: never clears `orgNode`); core-authz `read_scope` (the reach intersected with every other condition, R20; the root adds none), `caller` (R35, now p9/04 R15: `Authenticator::tenant` refuses a non-root binding outside the tree gate's admission), `records::RecordGate::bound_run_identity`; core-api `records::refused_off_root` (R36: `_aggregate`, `_search`, `_history`, `_diff`, `_revert`, exports, list-view queries); core-org-tree's node guard (R30: assignments, then records); kn-core `record_tools::principal_record_access` (R39: a native module's user route call carries `org_node`/`org_assignment` in its `caller` claim, set by `module_routes::check_caller`, and `internal::record_access` answers within that binding). Tests: DB `records_it::{reach, placement, unique, cascade, hooks, org_node, tree_scope, rollups}`, `collections::it::{existing_tables_get_the_root_node, reconcile_is_rerunnable}`, `authz_it::record_access::answers_within_the_users_reach`, `authz_it::module_installs::wasm::records_get_is_scoped`, `core_authz::read_scope::tests`, `core_api::records::tests::non_root_refused_on_subresources`; the spec's §6 maps every rule | p9/03 |
| `crates/core-authz`, `crates/kn-core` | **security path** (CODEOWNERS), kn-dev spec p9/04, the tree gate (`docs/authorization.md` → Assignments and bound credentials): core-authz `tree_gate` (`table()`: kn-protocol's `generated/tree-operations.json`, embedded through the crate's link `tree-operations.json` and parsed by kn-sdk-rust `kn_routes::tree`; `layer` with `TreeGate`: on a route whose template starts `/{slug}/`, a verified assertion bound below the tenant's root passes only where `scope_of(owner, Base::Root, method, rest)` answers `reach`, `self` or `subtree-admin` for the concrete, percent-decoded path, the owner `core` or `module:<id>` under `/{slug}/modules/<id>/…`, else `403 ORG_NODE_NOT_ENFORCED` before any other layer; it runs the rest inside a private task-local `Admitted`), `caller` (R15: `Authenticator::tenant` and `asserted_tenant` refuse a non-root binding outside that admission, so a route mounted without the gate refuses it; `signed_in_at_node`, `identify_at_node` and `authenticated_at_node` are gone: the tag decides); kn-core `routes::routes` (the plan layer, the concurrency limit, then the tree gate, outermost; a security path) and `service()` refuses to start without the table. A new tenant route needs its contract operation and its `x-kn-tree` tag (`routes::tests::routes_and_table_agree`, R16). Tests: `core_authz::tree_gate::tests`, `core_authz::caller::tests::{tenant_needs_the_gate_for_a_non_root_binding, asserted_tenant_needs_the_gate_for_a_non_root_binding}`, `routes::tests::routes_and_table_agree` | p9/04 |

The database contract (roles, conventions, policy form, tables, CNPG shape) is
[`docs/schema.md`](docs/schema.md). Change it in the PR that changes the schema. Events (families,
subjects, streams, headers, guarantees) are [`docs/events.md`](docs/events.md); its stream table
is generated (`tests/events_doc.rs`). Operating the outbox: [`docs/runbooks/outbox.md`](docs/runbooks/outbox.md). Recovering a tenant's admin
screens (revert, reset, safe mode, `kn ui reset`): [`docs/runbooks/admin-recovery.md`](docs/runbooks/admin-recovery.md).
The metadata package (format, checks, loader, apply rules) is
[`docs/metadata-package.md`](docs/metadata-package.md); [`docs/system-collections.md`](docs/system-collections.md)
and [`docs/field-types.md`](docs/field-types.md) are generated (`tests/metadata_docs.rs`,
`KN_UPDATE_DOCS=1 cargo test -p kn-core --test metadata_docs`). The shell's routes as data
(`ui-routes`, `ui-setup-categories`, the seeded rows, the package checks, the renderer keys):
[`docs/ui-routes.md`](docs/ui-routes.md).

The realtime socket: [`.claude/docs/realtime.md`](.claude/docs/realtime.md).

Record routes: [`docs/query.md`](docs/query.md) (routes, request order, list grammar, clamps,
`ETag`, cascade) and [`docs/errors.md`](docs/errors.md) (the envelope, the code table, how to add
a code).

The ROADMAP's crate list (`core-model`, `core-storage`, `core-api`, …) arrives slice by slice;
each new crate stays small (Gate 0 build budget).

## Binaries and wiring

- `main()` (`src/main.rs`) → `cli::main()`: parse arguments (exit `2`), read the bootstrap config
  (`kn_config::Bootstrap`) and the optional issuer base (`config::issuer_from_env()`), every
  problem of both at once (exit `78`), then `serve` or `migrate`.
- **`KELTA_AUTH_ISSUER_URI`** (optional; spec p1/10 Q7) is kn-core's one bootstrap value outside
  `kn_config::Bootstrap`, which ignores a non-`KN_*` variable it does not list. `config::IssuerBase`
  checks spec p1/09a's rules (kn-identity's `IssuerBase`, copied: absolute; `https`, or `http`
  on a loopback host only; no userinfo, query, fragment or trailing slash). Core reads it only
  for `CoreSegments`: the first segment of its path is reserved as a slug. Unset, blank or
  without a path: nothing is added. Malformed: exit `78`, naming the variable, never the value.
  `serve` logs once which segment it reserves.
- `serve` runs `kn_service::serve(BUILD, &bootstrap, |b| Ok(vec![service(b, segments, BUILD.name, MIGRATE_COMMAND)?]))`
  with `segments = CoreSegments::new(issuer.map(IssuerBase::path))`.
  kn-dev's all-in-one `kn` calls the same `kn_core::service` with the `CoreSegments` of its
  issuer base (kn-identity's `IssuerBase::path`), `"kn"` and `"kn migrate"`, so nothing differs
  between topologies but the list, the NATS connection name and the command the startup checks
  name. `service()` builds the lazy pool and the NATS client (both connect in the
  background); its `schema check`, `outbox partitions` and `stream check` startup tasks keep the
  process not ready until the schema is at head, the partitions are loaded and the streams exist.
  Then the `outbox relay` critical background task runs. Shutdown drains NATS (`Messaging`),
  then closes the pool (`Storage`). The `settings load` startup task subscribes to `KN_CONFIG`,
  then loads the tenant registry and the settings registry; the `settings events` critical
  background task applies config events (the `tenants` handler first) and the backstop reload. `/internal/**` answers callers that
  present `KN_INTERNAL_TOKEN` (bootstrap). Every `/{slug}/…` route verifies the edge's
  `Kn-Assertion` against `KN_ASSERTION_PUBLIC_KEYS` (bootstrap, audience `kn-core`) before it
  reads anything (spec p1/06 C22). `service_on` builds the write pipeline with core's hooks, the
  `Provisioner`, the `Grants` and the `Authenticator` once, and hands them to the routes.
- kn-core's own `KN_*` names are `config::VARS` (kn-config `ServiceVars`, spec p3/05 C17, C22):
  `KN_TLS_EXTRA_CA_FILE` (`kn_egress::EXTRA_CA_VAR`) and the optional `KN_NATIVE_MODULE_URLS`
  (kn-dev spec p4/07 C16: comma-separated `<module id>=<url>`, where core reaches each native
  module; `core_modules::native::NativeAddresses`). `serve` reads them once into
  `config::Outbound { egress_roots, native_modules, principal_tokens }`
  (`config::egress_roots_from_env`: a file that cannot be read or holds no CA certificate exits
  `78` naming the variable; `config::native_modules_from_env`: a bad entry exits `78` naming its
  position, never the URL) and passes it to `service(…, field_keys, outbound, binary,
  migrate_command)`; every operator command of the `kn-core` binary accepts `VARS`. kn-dev's `kn`
  adds `kn_core::config::VARS` to its `DECLARED_VARS` and passes `Outbound` with one loopback
  entry per native module it composes. No kn-core code names a module: a native module's
  actions, jobs, port operations and credential tests are signed native calls
  (`core_modules::native`, `docs/modules.md` → Native calls). Without its address a native
  call is not deployed: `Module.Unavailable`, a transient `MODULE_UNAVAILABLE` run,
  `503 PORT_PROVIDER_UNAVAILABLE` (`not-deployed`) or a `503` credential test with no row.
- `POST /internal/port-calls` (`internal`, kn-dev spec p4/07 C9, a security path) is the port
  broker's route for system modules: `KN_INTERNAL_TOKEN` opens it and names no one; the caller and
  the tenant come from the `Kn-System-Call` header (`kn_jose::system_call`, signed with
  kn-identity's ring, `aud` `kn-internal://kn-core/internal/port-calls`), verified with
  kn-identity's JWKS, which core reads from `GET {KN_IDENTITY_INTERNAL_URL}/internal/jwks`
  itself (5 s, 64 KiB, again on an unknown `kid` at most every 10 s after a read that ended; a read cancelled with
  its request counts for nothing), with a per-process replay
  map. `GET /internal/modules/module-call-jwks` (`module_signing`, C18) serves the `module-call`
  ring to native modules behind the token, `no-store`.
- `migrate` (`migrate::main()`) is the only schema, stream and KV-bucket writer and reads only `DATABASE_*`
  and `NATS_*`, plus the optional `KELTA_AUTH_ISSUER_URI` for `warn-tenants-on-edge-segments`
  (it reads the settings tables, when they exist, for its lock timeout and the
  stream values); `serve` never migrates, creates no stream and writes nothing at start (spec
  p1/01, C19; p1/02, C15, C22; p1/05, C15; tested). `migrate::run()` is the job itself: kn-dev's
  `kn migrate` calls `migrate::run_with()` with every service's migrations, `kn::steps` (a
  `FnOnce(Nats, CoreSegments)`: the `CoreSegments` of the issuer base the job read) and the
  other services' `ServiceVars` (spec p1/09a §9 item 1: their `KN_*` names are accepted, every
  other unknown one is still refused).
- Operator commands: `kn-core outbox dead list|replay <id>|discard <id>` (`DATABASE_*` only) and
  `kn-core streams sync` (`NATS_*`, and `DATABASE_*` for the stream settings). Exit `0` done, `1` failed or nothing found, `78`
  config. The clap types (`cli::OutboxCommand`, `DeadCommand`, `StreamsCommand`) and the runners
  (`cli::outbox(command)`, `cli::streams(binary, command)`; `cli::dead`, `cli::sync_streams`
  below them) are public: kn-dev's `kn` embeds the types in its own command line and calls the
  `_with` runners (`cli::outbox_with(command, declared, modules)`,
  `cli::streams_with(binary, command, declared)`) with `"kn"`, the other services'
  `ServiceVars` and their outbox schemas, so `kn outbox dead …` and `kn streams sync` are these
  commands, not copies. `outbox dead` covers kn-core's queues and each module outbox passed
  (`list` adds a `schema` column; `replay` and `discard` find the id in any of them). A change to
  them is a change to `kn`'s command line too.
- `kn-core config refresh <tenant-slug> --type <config-type>` / `--platform --type <config-type>`
  (`DATABASE_*` only; spec p2/41 R13; runbook `docs/runbooks/outbox.md` → Cached config after a
  SQL change): enqueues one `kn.config.reload` (kn-sdk-rust `enqueue_reload` /
  `enqueue_platform_reload`) and, in the same transaction, moves the heads the type feeds
  (`authz_revision` through `core_events::authz::changed` for a compiler input, C for
  `components`, L for `setting-values`, G for platform setting values and definitions). The tenant
  form is one `TenantTx`; `--platform` with a platform resource one `PlatformTx`
  `config-refresh`; `--platform` with a tenant type loops tenants (one `TenantTx` each, for the
  heads), then one platform event. Public like the others: `cli::ConfigCommand`, `RefreshArgs`,
  `cli::config` / `cli::config_with(command, declared)`, `cli::config_refresh`. Every pod rebuilds
  that type's whole registry, so it warns on stderr.

## Database

- **No statement outside a `TenantTx` or `PlatformTx`.** Request paths use
  `db.begin_tenant(&scope)`; cross-tenant work loops tenants or uses
  `db.begin_platform("label")`. Never `SET`, `set_config` or `SET ROLE` here: CI's sql guard
  fails the build (they live in kn-db).
- **Static SQL in a `TenantTx` carries the predicate**: `tx.tenant_predicate(TableTenancy::Tenant)`
  for a tenant table (`tenant_id = $n`), `TableTenancy::SelfScoped` for `tenant` (`id = $n`).
  Platform tables are read only in a `PlatformTx`. Every repository test runs twice: normally
  and under `kn_db::testing::predicate_only_tx` (RLS off, so only the predicate isolates).
- **Add a migration**: `crates/kn-core/migrations/<head + 1, 4 digits>_<description>.sql`. It runs
  in its own transaction as `kn_platform`. Never edit an applied file (its checksum fails the
  job); fix forward with a new one. Follow `docs/schema.md` → Schema conventions: a tenant table
  gets `tenant_id`, the `tenant_isolation` policy, RLS enabled and forced; a platform table gets
  RLS enabled and forced and no policy (revoke the app role's default grant on a platform table
  the app role must not read). Then accept the `core_tables_are_exactly` snapshot and update
  `docs/schema.md` → Tables. `catalog_follows_conventions` names anything you missed. A
  deliberate exception to a convention is a `kn_db::testing::Exception` (table, convention,
  reason) in that test, with the spec that decided it.
- **Add a post-migrate step**: append a `kn_db::migrate::Step` to `migrate::database_steps()`
  (`migrate::steps()` runs `provision-streams` first, then these). It gets
  the `Db` and opens its own `PlatformTx`s (one per tenant for per-tenant work, each labelled
  and committed as it finishes). It runs on every `migrate` run, and a failed run leaves what
  it committed, so it must be idempotent. A step that checks many items pushes each failure
  into `Failures` and fails once.
  Seed rows and package installs go here or in a migration, never in `serve` (C22).

## Events

- **Publish only through the outbox**, in the write's transaction: `core_outbox::Emitter` (or
  `core_events::emit_config_changed`), then `Outbox::commit`. Never publish to NATS directly.
  The emitter takes the tenant from the transaction; an event over the limit fails the write
  (map `EmitError` to `500 INTERNAL_ERROR`).
- **Every tenant event names its node** (kn-dev spec p9/06 R36–R40, `docs/events.md` → Event
  nodes): set `Event.org_node` (a record event takes `RecordWrite.org_node`, which the pipeline
  fills from a placed record) and the emitter probes it against the transaction's reach
  (`EmitError::OutOfReach`); an event that names none is the root's. The outbox row's
  `org_node_id` (migration `0134`) is the relay's `X-Org-Node-Id`. A builder of an
  `OutboxMessage` outside the emitter calls `with_org_node` with the envelope's `orgNodeId`.
  Tests: `records_it::outbox_it`, `schema::tests::outbox_backfills_root`,
  `authz_it::record_triggers::{moved_record_triggers_at_its_new_node,
  writer_assignment_and_bound_at_are_carried, null_assignment_routes_to_run_as,
  deleted_node_is_acked_and_counted}`, `authz_it::module_installs::deliveries::event_names_the_node`.
- **Record events come only from the write pipeline** (`core_metadata::Pipeline`; slice p1/08
  runs it behind the HTTP API), after the row write, for every write that changed a row. Nothing
  else builds a `RecordChanged`. The package loader writes versions and `ConfigChanged` only.
- **Config registries mutate only through a `ConfigDelivery`**: `ConfigRegistry::apply` in a
  handler registered on a `ConfigDispatcher` in `service()`; after commit the writer calls
  `dispatcher.echo(&receipt)` (agent guide rule 3). A `reloaded` delivery rebuilds from the
  database.
- **Add a core stream**: declare it in `kn_nats::streams` (`CORE_STREAMS`,
  `kn-sdk-rust/crates/kn-nats/`) in the same PR; `provision-streams` creates it and
  `docs/events.md` regenerates
  (`KN_UPDATE_DOCS=1 cargo test -p kn-core --test events_doc`).
- `events.*` knobs are live settings (`settings::relay`, `settings::broadcast`,
  `settings::max_payload`); stream ages and windows come from `events.stream.<slug>.*` when
  `provision-streams` or `streams sync` runs.

## Security audit (spec p2/11)

- `audit/` holds the source side (`capacity`, `pending`, `receipts`, `intake`) and `audit_writer/` the
  `KN_AUDIT` consumer and `kn events dead`. `core-metadata::audit` builds events for write hooks; the
  queue reaches them through `Emitter::audit()`. Runbooks: `docs/runbooks/audit-capacity.md`,
  `docs/runbooks/outbox.md`; streams and guarantees: `docs/events.md`.
- An audited action enqueues in its own transaction and maps `AuditError` with
  `core_metadata::audit::refused`: 503 for a closed lane, `429 AUDIT_LIMIT_EXCEEDED` with
  `Retry-After` for the member limit. Never swallow it: the event and the action commit together.
- A new event is an entry in kn-protocol's catalog first, then `kn_audit`, then the package records.
- `Emitter`s that run audited paths need `.with_audit(queue)`, the bootstrap's too.
- Tests share `audit::it::Fixture`; `messages()` gives what the relay would deliver.
- Retention (spec p3/04 C10, `core-jobs` `retention::audit`): `audit_event.payload_bytes` records
  what the writer charged `audit_storage_usage` for the entry, so each sweep batch lowers the
  usage by exactly that in its own transaction; receipts stay. Tests: `audit::retention_it`.

## Adding to the core service

Everything goes through `service()` in `src/lib.rs`, explicitly:

- **Route:** add it in `routes::table()` with `Routes::get/post/…` (a module's `add<S>` whose
  state is a part of `routes::CoreState`, reached with `FromRef`), then accept the new
  `route_table` snapshot (`cargo insta review`). No catch-all under `/api`. A tenant's route sits
  under `/{slug}/…` and verifies its caller first (`core_authz::Authenticator`); an internal
  route checks `KN_INTERNAL_TOKEN` first.
- **Startup task** (must succeed before ready; retried with backoff):
  `.startup_task(StartupTask::new("name", || async { … }))`.
- **Background task** (starts once ready, gets a `CancellationToken`):
  `.background_task(BackgroundTask::critical(…))` or `::restartable(…)`.
- **Health check** (aggregate `/actuator/health` only, 2 s timeout):
  `.health_check(HealthCheck::new("name", || async { … }))`.
- **Shutdown step:** `.shutdown_step(ShutdownStep::new("name", ShutdownPhase::Storage, …))`.

## Edge routes and the module seed

Spec p1/10 (X1), spec p4/01 C21–C23. kn-edge, kn-identity, kn-notify and kn-shell have no
registry writer of their own, so `kn-core migrate` (and `kn migrate`, which runs these steps) is
the one writer of their package data.

- **Where the data lives.** Core's own routes: `metadata/system/routes.json` (owner `core`; a
  package's edge files are `core_model::package::EDGE_FILES`, not metadata documents). The
  distribution's module seed: `metadata/modules/index.json` lists the seeded ids, read in place
  from kn-protocol's `modules/` through the link `kn-core/modules`: each `<id>/` holds that module's `kn-module.json`
  (manifest v2, tier `system`) and `kn-package.json` (the package document, whose files
  are the package tree: `package.json`, `platform/setting-definitions.json`, `routes.json`,
  `route-policies.cedar`, records). kn-shell's `routes.json` holds `shell.root` `/`,
  `shell.assets` `/ui/shell/**` and `shell.pages` `/{slug}/**`; `ui` is therefore an edge
  segment. kn-cli's (kn-dev spec p5/19 C25) holds `cli.files` `/cli/**` (`GET`, `HEAD`, public,
  service `kn-cli`, header profile `static`), so `cli` is one too. There is no copy: change kn-protocol's files.
  `crates/core-modules/build.rs` embeds every listed directory, and `core_modules::seed`'s tests
  check the index is the directory and each manifest pins its package document's bytes.
- **Migrate steps** (after `load-core-metadata-package`): `seed-module-registry` calls
  `module_seed::register` for each module of core's index: its checks, its package's platform
  content (owner `module:<id>`: the `edge`, `identity` and `notify` setting definitions), its
  routes and route policies, then its version in the platform registry (`origin: distribution`,
  `kn.config.module-versions.changed`; the same id and version with other digests fails before
  anything is written: bump the version). A version of the index's ids the seed dropped is
  withdrawn, never deleted; another seeder's module ids are never touched (kn-dev spec p4/07 C27).
  Then
  `edge-routes` replaces each owner's routes in `edge_route` and validates the whole table with
  `kn_routes::validate` in one `PlatformTx` (a refused table commits nothing), and
  `edge-route-policies` compiles the Cedar set strictly and stores it. Each bumps its version and
  emits `kn.config.edge-routes.changed` / `kn.config.edge-route-policies.changed` only when
  something changed.
- **Feeds**: `edge::internal` serves both tables to `KN_INTERNAL_TOKEN` callers (401, no body
  otherwise), read in one statement of a `PlatformTx`; `503` until `migrate` first wrote a table.
- **Reserved segments**: `CoreSegments` adds `edge::top_level_segments(issuer_path)` (kn-routes'
  rule, the edge's: the tenantless `root` routes' first segments, `actuator`, `api`, `internal`,
  `robots.txt`, `ui`, plus the first segment of the issuer base's path when it has one) from the
  declared files, the same data `edge-routes` writes. Never list a segment by hand, in code or
  in `tenancy.reserved-slugs` (operator additions only). When the module host writes routes
  (Phase 3), read the table.
- **Reserved collection names**: `edge::module_api_prefixes()` (the `<segment>` of each tenant
  `root` route under `/api/<segment>` whose target is not kn-core; empty in Phase 1) joins
  `wiring::reserved_segments()`, the union of spec p1/08 finding 22.
- Pitfall: `kn-routes` pulls in `cedar-policy`, which turns on serde_json's `preserve_order` for
  the whole workspace build (not for `cargo test -p <lower crate>`). Never depend on a JSON
  object's key order: sort keys in generated files and test assertions (`core_model::canonical`
  for hashes).

## Settings

Deep dive: [`.claude/docs/settings.md`](.claude/docs/settings.md). Spec p1/04.

- **Read a setting** through `kn_settings::Settings`: `settings.platform()` for a platform knob,
  `settings.tenant(id).await` on a request path (a cached snapshot after the first read). A
  knob a component reads at every use is a `Live<T>` closure in `src/settings.rs`; never copy a
  value into a struct at startup.
- **Add a setting**: append a definition to `metadata/system/platform/setting-definitions.json`
  (namespace in `package.json` `settingNamespaces`; a duration or size key ends in a unit), add
  its row to `core_settings::seed`'s Appendix A table, then regenerate the docs. A definition
  marked `local` (spec p3/15 C2) holds this environment's own value: no tree, export or plan
  carries it, and it allows the scope tenant alone. `secret` and
  `restartRequired` are refused: secrets are credentials, and every setting is live.
- **A check beyond JSON Schema** is data: the schema's `x-kn-check` names one of
  `core_settings::value::CHECKS`. Add a new check there (and to kn-protocol's
  `definition-schema.v1` first), never a per-key branch. A module's rule is a named check too
  (`response-header-profiles` for kn-edge, `oidc-clients` for kn-identity, in
  `core_settings::oidc_clients`); `at-most-inherited` reads the write's scope, so every caller
  of `value::check` passes it.
- **Writes**: tenant and profile values go through `SettingsService::put` (the pipeline on
  `setting-values`: a version and a `ConfigChanged`); a user's own value is a personal row
  (`create_own`, `update_own`, `delete_own`; `/api/me/setting-values`, spec p2/23); platform and tier values are one `PlatformTx` with a
  platform `ConfigChanged`. The writer echoes its receipts; other processes apply the event.
- Pitfalls: a transaction reads only a *cached* tenant snapshot for its timeouts, so read
  `settings.tenant(id)` before `begin_tenant` on a request path; `serve` never writes a setting.

## Metadata (system collections)

- **Add a system collection**: write `metadata/system/collections/<name>.json` (spec p1/03 →
  Package format; `docs/metadata-package.md`), add a migration for its table with the column
  of every field (snake_case, the storage type's column type) and the audit columns, add the
  path to `core_model::package::CORE_FILES`, then accept the snapshots and regenerate the docs
  (`KN_UPDATE_DOCS=1 cargo test -p kn-core --test metadata_docs`). It needs `agent` (kn-dev spec
  p8/04 R7, R8: `read`, `write` `direct`/`plan`/`never`, a `reason` from the closed list when it is
  not read or never written, a `detail` naming the writer of a `readOnly` one; a collection of a
  kn-protocol `schemas/agent/security-areas.json` area is never `direct`): core-model's package check
  refuses one without it, and `KN_UPDATE_DOCS=1 cargo nextest run -p core-model` rewrites kn-protocol's
  `generated/system-collection-agents.json`, then `node kn-protocol/scripts/agent-surface.mjs`. Its hooks bind by name in
  `wiring::bind`, explicitly. Kernel collections (the six the metamodel needs to describe
  itself) are `core_model::kernel` values; nothing else goes there.
- **Pick its `kind`**: `config` when a change must reach other pods or needs history (it
  writes a version and a `ConfigChanged`); `data` for business rows (users); `log` for
  append-only rows. Every kind emits the record event.
- **Seed rows** are a `records/<collection>.json` file keyed by natural key, never SQL: the
  loader applies them per tenant by the provenance rule and never overwrites a tenant's edit.
  Every seeded record of core's and the seeded modules' packages must validate against the schema
  its collection serves (`wiring::tests::every_seeded_record_validates_against_its_served_schema`):
  a JSON Schema value of a field whose `schema` is `settings/definition-schema.v1` (a trigger
  type's `runState`, a `configSchema`) uses only that subset, so no `format` beyond `uri`,
  `email`, `hostname`, `ipv4`, `ipv6`, `cidr` (spec p1/04 Q11).
  Platform rows are a `platform/<resource>.json` of a resource declared in
  `wiring::platform_resources()`.
- **Every system-collection write goes through `core_metadata::Pipeline`** with an explicit
  `Actor` (spec p1/03; p1/06 review): only `Actor::User` of the transaction's tenant is
  stamped; platform actors write `NULL`. Never write a definition row with ad-hoc SQL.
- **Registry rule**: the system-collection registry is built once from the kernel and the
  embedded package; a cache built from definition rows mutates only through
  `ConfigRegistry::apply` in a `ConfigDelivery` handler (agent guide rule 3).
- **`migrate` report**: the loader prints JSON lines on stdout; logs go to stderr (kn-sdk-rust
  `v0.5.0`). Never log to stdout in a migrate step.
- Pitfalls: a hook bound to a misspelled collection name refuses startup (`wiring::hooks`), so
  never "fix" it by dropping the check; a same-pod refresh of a registry without the broadcast
  leaves the other pods stale; a package record never holds an id: a reference value is the
  target's natural key (a composite key's parts joined), resolved per tenant by the
  loader, and record files install in reference order (spec p1/06, the profile grants).

## Tenancy and users

Deep dive: [`.claude/docs/tenancy.md`](.claude/docs/tenancy.md). Spec p1/06.

- **Look up a tenant** through `core_tenancy::TenantRegistry` (`get`, `by_slug`, `snapshot`);
  a transaction's scope comes from its `TenantScopes` impl. Never cache tenant rows elsewhere.
- **Create a tenant** only with `Provisioner::provision` in one `PlatformTx` labelled
  `tenant-provision`, then `Outbox::commit_platform` with its `pending`. Nothing else writes a
  `tenant` row.
- **A `users` rule** is a hook in `core_identity_data::users`, bound in `users::bind`, so every
  write path keeps it. Who may write `users` is data: its `writePermission`, checked by
  core-authz's `collection-permission` stage like every collection's. The grant-holder stage is
  core-authz's (security path). Both run as pipeline stage 1a (`AccessHook`), right after the
  read-only stage.
- **PAT consent** (spec p2/31 R49): core-authz's `hooks::PatConsent` holds a PAT
  (`UserAuthorization::amr`, a missing `amr` is a PAT; a service principal's `Amr::Service`, spec
  p4/02 C18, binds every PAT rule, and the opt-in below never extends to it) away from every
  delete of a config item, a write of a `grants` type and a change of an `access` attribute unless the tenant sets
  `config.apply.destructive-by-pat`, each `403 DESTRUCTIVE_NEEDS_SESSION`. `hooks::bind` runs in
  production wiring only, beside `CedarPermission`: they read the gate's evidence. Under
  `Pipeline::with_apply` the coordinator decided consent, and every hook decides on the principal
  pinned in the apply's evidence, never on a read in the transaction.
- **Who calls:** only from the verified assertion (`Authenticator::signed_in`); never from a
  header. The platform-admin flag is re-read from `platform_admin` per request.
- **A trusted write** (`Actor::PlatformAdmin`, `Actor::Platform`) skips the read-only stage;
  every other stage runs. Only a `PlatformWriter` that holds a field may supply a
  system-maintained value (spec p2/24 Q3). Build `Actor::User` and
  `Actor::PlatformAdmin` only from a verified assertion.

## Personal access tokens

Deep dive: [`.claude/docs/pats.md`](.claude/docs/pats.md). Spec p2/01.

- **Every token rule is in `core_identity_data::pats`**; core-authz's `pats` routes only check
  the caller and render. Never store, log or answer a token after its mint: the row holds the
  SHA-256, the `security` lines hold the token's id.
- **A revoke writes its marker in the same transaction** (`pats::revoke` / `revoke_all` with a
  `MarkerTx` and the outbox): the edge drops the token from its cache on the marker alone.
- **Deactivation revokes in the write**: the `users` effect `pat-revoke`
  (`pats::RevokeOnDeactivation`), on the write's own `Tx`. A new path that moves a user out of
  `ACTIVE` goes through the pipeline and gets it for free.
- **The edge reads tokens per tenant** (`GET /internal/pats/{tenantId}/{sha256}`): a lookup runs
  in that tenant's `TenantTx`, never across tenants. `POST /internal/pats/last-used` loops the
  tenants, one `TenantTx` each.

## User collections

Deep dive: [`.claude/docs/collections.md`](.claude/docs/collections.md). Spec p1/07.

- **A definition write is a pipeline write.** `collections` and `fields` rows of a tenant's own
  collections go through `core_metadata::Pipeline` like any system collection; the hooks bound by
  `core_metadata::definitions::bind` add the rules and run the DDL in the effect stage (10b), in
  the same `TenantTx`, so the row and its table commit or roll back together (C1).
- **DDL only through `core_storage::engine`** (one kn-db DDL session, bounded by
  `metadata.ddl.lock-timeout-ms`), and only on the pod that writes the definition. Other pods
  learn of it from the `ConfigChanged`: `UserCollections::apply` rereads definitions and never
  runs DDL (C2, rule 3).
- **Rows a definition write implies** (a new collection's four audit fields, a deleted
  collection's fields) are written through the nested pipeline as
  `core_metadata::definitions::DEFINITIONS`, so each gets its version and its event.
- **A delete that removes rows of another collection** does it in `DeleteGuard::prepare`, after
  every guard passed and before the row's own delete: a foreign key cascade would remove them
  without events.
- Pitfalls: never `ALTER` a user table by hand to fix a definition (reconcile reports it as
  `FAILED` and refuses the tenant); never add a column to a user table outside a field row; a
  reference target needs `UNIQUE (tenant_id, id)` on its table (`tk_`), or the field is refused.
- **System index `co_<t>`** (kn-dev spec ops/db-query-load B1, B2): every user table has
  `(tenant_id, created_at, id)`, created in `CreateTable`'s session. Reconcile's diff adds a missing
  one with `DdlOp::CreateCreationOrderIndex` and reports one that is unique or on other columns as
  `FAILED` ("differs from the template"). The default list order, `±createdAt` and cursor pages
  (`core_query::cursor`, `docs/query.md` → Cursor pages) read it.

## Records (spec p1/08)

Deep dive: [`docs/query.md`](docs/query.md), [`docs/errors.md`](docs/errors.md).

- **One route shape serves every collection.** `core_api::routes::add` registers
  `/{slug}/api/{collection}`, `/{slug}/api/{collection}/{id}` and the history routes under it
  (`_history`, `_history/{version}`, `_diff`, `_revert`, and `/{collection}/_history`, spec
  p2/30); never add a per-collection
  route. A static route (`/api/me/…`, `/api/collection-definitions`) wins over the parameter; its
  first segment becomes a reserved collection name (`wiring::reserved_segments`), unless it is a
  kernel collection's own name. To add a static `/api/` route, add it to the router; the
  reserved names and `migrate`'s collision step follow from the route table.
- **The request order is fixed** (`core_api::records::attempt`): gate identity, settings view,
  transaction and caller, collection, read-only, access, content type, body or query,
  operation, definition check, commit and echo. Nothing in the request is parsed before the
  access stage.
- **The access stage is the gate's** (`core_api::Gate`, implemented in core-authz, a security
  path): it reads the collection's `readPermission` / `writePermission` (`CollectionSpec`;
  package JSON for system collections, the `collections` row for user collections). To give a
  collection permissions, set them in its definition; never special-case a collection in code.
  `serve` mounts the record routes with `core_authz::RecordGate`; `records_it` drives them
  through a test gate. The same rule runs again as the stage 1a hook `collection-permission`
  (`HooksBuilder::access_every`), so every write path checks it, not only the record routes.
- **The read decision and its scope** (spec p2/02). Steps 4 to 7 of a read are one function,
  `core_api::records::read_decisions` (the list path runs the same `admit` inside its request):
  the realtime subscribe calls it, never a copy. The access stage answers a
  `core_query::ReadScope` (its row conditions, none when nothing narrows, and its field set;
  only `core_authz::read_scope` makes one, spec p2/03 D5); the list
  adds its conditions to the query's filters, a `GET` and `Engine::readable` (the realtime
  re-read) add them to the id lookup, and `core_query::eval` evaluates them in memory with the
  SQL form's semantics (`eval::tests::sql_and_memory_agree` runs the operator matrix through
  both; a `JSON` condition is undecidable in memory). A new read path applies the scope, and a
  new operator joins both evaluators and the corpus.
- **A new read path's authorization also covers the realtime check** (spec p2/02 → Every read
  path). A hook that narrows what a caller may read (row rules, sharing, Cedar residuals, field
  security) answers it in the access stage's `ReadScope`, which the list, the `GET`, the realtime
  subscribe and the per-event check all read; never a check only one of them runs. A condition
  `core_query::eval` cannot decide makes the event undecidable (re-read, or for a `DELETED` not
  delivered), so it stays correct, only slower.
- **Every include level and the aggregate read through the access stage too** (spec p2/03):
  `core_api::records`' `RequestTargets` calls the gate's `access` for each include level's
  collection (denied drops the level, never the request), and `_aggregate` builds its `WHERE`
  from the request's scope. Never fetch related rows outside `core_query::include::run`, and
  never filter them after the query: the predicate is in each level's SQL (C8).
- **To-many relationships come from `inverseName`** (spec p2/03): `Collection::to_many` is
  derived by the registries (the package registry for system collections, `Engine::resolve`
  from the `UserCollections` snapshot for user collections, which only the `ConfigChanged`
  handler replaces). Never compute one from a child collection's name.
- **A user collection may have no field of its own** (spec p1/07): its four audit fields are its
  fields, and every record route serves it. `SystemCollectionRegistry::resolve_user` never
  requires a field; "a collection needs at least one field" is a package-file rule (spec p1/03).
  `records_it::collection_without_fields_serves_crud` covers each operation.
- **Body limit** (spec p1/10 X13). Core bounds every request body at
  `edge.request.max-body-bytes`, the edge's own setting (`settings::body_limit`: the tenant's
  effective value on a `/{slug}/api` path, else the platform's), through kn-service's
  `Service::body_limit`; over it, `core_api::routes::payload_too_large` answers `413
  PAYLOAD_TOO_LARGE`. Never set axum's `DefaultBodyLimit` on a route: kn-service turns it off.
  A route with its own cap (spec p2/31 R44) adds a `settings::RouteBodyCap` to
  `settings::ROUTE_BODY_CAPS`: its path after the slug and the setting that holds the cap, read
  before the body. Its edge route declares the same `maxBodyBytes`.
- **`/{slug}/api/tenants`** is a static view in core-authz (the URL's tenant, `name` and `slug`,
  anonymous callers with a `tid`-only assertion too), not a record collection. Its writes
  (`POST`, and `PUT`/`PATCH`/`DELETE` on `{id}`) answer `403 READ_ONLY_COLLECTION` to every
  signed-in caller before the body is read (spec p1/06 C2, X5), never `405`.
- **Reads** are sea-query `SELECT`s of the served columns (`core_query::sql`) in a
  `REPEATABLE READ READ ONLY` `TenantTx`; writes go through `core_metadata::Pipeline` (`update_if`
  / `delete_if` take the `If-Match` precondition after the row lock). No raw SQL text from a
  request: `clippy.toml` disallows `Expr::cust*`.
- **Goldens:** `records_it::golden::router_golden` replays today's router goldens, and
  `include_golden` the include and aggregate requests of spec p2/03; each records its answers in `src/records_it/snapshots/` (`cargo insta review`); a snapshot change is a
  contract change.

## Realtime (spec p2/02)

Deep dive: [`.claude/docs/realtime.md`](.claude/docs/realtime.md).

- **One route**, `GET /{slug}/ws/realtime` (`core_realtime::ROUTE_PATH`), behind the edge's `ws`
  route `realtime.socket` (`metadata/system/routes.json`, the one `ws` route:
  `edge::tests::realtime_socket_is_the_only_ws_route`). The handshake needs the assertion's
  credential claims (`cexp`, `cjti`: only a `ws` route sets them), an `ACTIVE` user with
  `API_ACCESS`, and the subprotocol `kn.realtime.v1` (`400` without it); limits apply after the
  `101` (`1013`).
- **Authorization is the record API's**: a subscribe runs `core_api::records::read_decisions`,
  the per-event check evaluates the subscription's `ReadScope`. Never add a realtime-only rule.
- **Rule 3**: a subscription's scope changes only in `Realtime::on_config` (registered last on
  every config name by `realtime::follow`, so it runs after the registries applied the change)
  and in the `kn.inval.principal` consumer. A new config collection needs nothing: the names are
  the package's config-kind collections plus the dispatcher's.
- **Order**: one ordered broadcast consumer per replica on `KELTA_RECORDS`; an event's
  deliveries (re-reads included) finish before the next event's start.
- `kn-core migrate` provisions `KN_REVOCATIONS`; `serve` stays not ready without it (the
  `realtime revocation view` startup task). Tests' `testing::nats()` provisions it too.

## Record pages and slots (spec p2/34)

A record page is a view of `kn.record-detail` or `kn.record-form`; `ui-slot-assignments` places it.
`core-views::record` checks placed fields against the collection; `core_authz::slots` checks rows;
`core_api::ui_manifest` resolves them for the caller (`docs/ui-routes.md`). A write of the type takes
the tenant fence, like `ui-views`.

## Routes (spec p2/33)

`ui-routes` rows are writable through the record API and take the tenant fence. `core_authz::routes`
holds the API write's rules, `ui_routes::check` the package's. `core_api::ui_manifest` stamps the
caller's document and drops rows `visible_routes` refuses; `core-realtime`'s `manifest_input` names
what sends `manifest.changed`, so a new manifest input joins that list. See `docs/ui-routes.md`.

## Views (spec p2/29, p2/41)

`ui-views` is a config collection (table `ui_view`). Render and validation run the annex's read
sequence in one read-only transaction: UI-input SHARED, the tenant's metadata SHARED, the fixed
observation, one proof statement (permissions and the setup bit), R equals the installed
generation, then the definition, the ticket recheck and the commit. Every admission refusal is
the same `404 VIEW_NOT_FOUND`. `area` other than exactly `app` reads as setup.

- **Guard order:** export, UI input, metadata, for every writer; kn-db refuses the UI-input fence
  after a metadata guard. A writer of `ui-views`, `components`, `ui-routes` or `setting-values` gets it from
  `Tx::security_fence`; package installs and tenant provisioning take it themselves, and provisioning takes no export
  guard;
  a `ui.views.*` definition or platform value takes it exclusive.
- **Heads:** triggers of migration 0023 advance `ui_input_head` (G) and `ui_input_tenant_head`
  (C, L) once per transaction. There is no view-input cache: C, L and G are read fresh under
  the fences (spec p2/29 §8).
- **Limits:** the effective limit is `min(tenant request, platform ceiling)`, read per request.
  A stored definition over the current limit answers `503`, never a truncated view.
- **Watches** (`core-realtime` `watches`): the server does not re-admit. A relevant event ends
  the watch with `view.invalidated`, and the client subscribes again under a new id. A setup
  watch (spec p2/41 R28) closes only on its own inputs: this view, the principal (a `users`
  event of another user leaves it open), profile and grants, the permission catalog, tenant
  status, `ui-routes`, C, L and G; app watches keep annex §5. A `kn.config.reload`
  (`Watches::on_reload`, from `Realtime::on_config`'s reload branch) of a `ui-*` type closes every
  app watch of its tenant (`refresh`) and sends `manifest.changed`; a setup watch still closes only
  on its own inputs.

## Tests

**Before every push, run `kn-core/scripts/precheck.sh`** until it passes: fmt, the two wiring greps
CI runs, clippy and nextest's `fast` profile (the root `.config/nextest.toml`: the source scans of
`core-authz/src/field_access/scans.rs`, the generated schemas and docs, the schema, wiring and route
snapshots). It needs no Docker and takes a few minutes once built; CI runs the same profile
first (the `core` group's `fast_profile` in `monorepo/affects.toml`), but only after a fresh
compile. A new static check of that kind joins the
profile's `default-filter`; a test that needs a database or NATS never does.

Run kn-core's tests from the kn-dev root with `-p`, never the whole workspace (disk):
`cargo nextest run -p kn-core`, or `-p core-authz` etc. for one crate;
`python3 scripts/affected.py --base origin/main` prints the set a change affects. In CI kn-core is
the `core` group: three `Rust tests (core k/3)` partitions of `ci.yml`. The nightly
(`nightly.yml`) runs the whole workspace, ignored tests included.

`/verify` runs everything. Database tests need Postgres and PgBouncer:
`eval "$(scripts/test-db.sh up)"` from the kn-dev root first (the `core` group's `postgres = true`
does the same in CI).
Each is a `#[sqlx::test(migrations = false)]` test on its own database, provisioned with the role
contract by `kn_db::testing::TestDatabase`; `testing::migrated` copies a template database that
core's migrate job migrated once per Postgres server (`provision_from_template`, named from
`migrations_fingerprint` and the crate version; copies share the template's app role, so a test
must not alter it). Always pass `migrations = false`: without it sqlx applies `migrations/`
itself, as the superuser.

`testing::nats()` and `bare_nats()` lease one JetStream account of a per-host shared NATS
container (`kn_nats::testing::SharedNats`), emptied at the lease, and return a `NatsHost`. A test
that stops, kills or restarts NATS, or reads its server-wide monitor, uses `private_nats()` /
`private_bare_nats()` (a container of its own; `NatsHost::private()` reaches `restart`/`stop`):
today `lifecycle::shutdown_drains_nats_before_db`, the authz harness's `Harness::private` tests
(`runtime_faults`, `lifecycle_builds`' transport recovery), the realtime `reloaded_sends_resync`,
`tests/process.rs` and core-events' integration tests. Nextest's `docker-fixtures` group bounds
the Docker-backed `kn-core` tests (`max-threads = 8`).

`kn-core`'s `settings::it` tests use their own `Fixture` (two tenants with the core package, settings
loaded, a `SettingsService`); the API tests serve `core_settings::api::routes` on a loopback
port with a test `PrincipalSource` (`x-test-caller` header). `testing::Running` exposes `addr`,
and `authorization`, the follower `service_observed` wired: a test reads its full-build counter
and never drives it.

The package loader treats a system field's unchanged physical column as stable identity across
API-name changes when its previous name is no longer declared. It updates the existing UUID
through normal history/events, preserving references; conflicting name/column identities fail
the tenant install and roll back. Loader upgrade tests cover the historical `fields.type` →
`fields.fieldType` projection and generic package fields; no storage-type bypass or DB repair
is required.

`core-metadata`'s database tests use `testing::Fixture` (a migrated database, the test package
`tools`/`gadgets`/`entries` from `tests/fixtures/test_tables.sql`, one tenant with the package
installed). `store::tests::every_statement_carries_the_tenant` runs every store statement and
history read both normally and under `predicate_only_tx`; a new statement joins it.

`kn-core`'s `tenancy::it` tests (spec p1/06 §6) provision tenants with a `Fixture` (settings
loaded, the pipeline with core's hooks, a `Provisioner`) and check the registry, the internal
reads, the `users` hooks and the sign-in reads. `authz_it` (the security paths) provisions two
tenants, grants the first one's admin, starts `testing::Running` and calls it over HTTP with
assertions from `Running::signer` (`kn_service::assertion::testing::TestSigner`, the process's
only key); the settings API tests prefix their paths with a slug their test `PrincipalSource`
ignores. Hook-only unit tests take `testing::lazy_grants()` (a pool that never connects).

`kn-core`'s `collections::it` tests (spec p1/07 §6) use the same pattern with one provisioned
tenant: definition writes through the pipeline, the DDL they run, the definition version, the
`UserCollections` registry, `collection-definitions` (write and read) and the reconcile step. Hand changes to a
user table go through `TestDatabase::run_as_platform` (the tables' owner).

`kn-core`'s `records_it` tests (spec p1/08 §6) provision one tenant, define user collections
through `collection-definitions`, and serve `core_api::routes::add` alone on a loopback port behind a test
`Gate` (`Rules`: refuse a collection's access, delay the access stage, record the steps in
order). `Harness::define` and `Harness::commit` echo the events through the dispatcher, as the
routes do; pass `echo: false` to leave the registry behind (the C21 tests). Engine-level races
(two transactions) call `core_query::Engine` directly. The golden replay is `records_it::golden`.

`crates/kn-core/tests/process.rs` runs the real binary: exit codes, `migrate` (exit `0`, a second
run changes nothing, no listener), and SIGTERM → readiness `503` during the 5 s drain → exit `0`.

NATS tests run `nats-server -js` in Docker (the node's Docker in CI): `testing::nats()` gives an
account with the core streams, `bare_nats()` one without (shared server, see above);
`private_nats()` starts a container of its own. Nextest bounds the Docker-backed `kn-core` tests
to eight simultaneous ones; the pure concurrency router tests keep normal scheduling. This bounds
fixture startup pressure, without changing assertions, readiness deadlines or concurrency
exercised inside a test.
`core-events`' `config_propagation_p99_under_one_second` writes 1000 config changes per second for
60 s and asserts commit-to-handler p99 under 1 s on a second connection (spec p1/05 Q26).
It runs alone: the root `.config/nextest.toml` gives it every test thread; a new timing test joins that
filter.

## Tenant request concurrency (p2/06)

`kn-core::concurrency` wraps the registered core routes through `Routes::route_layer`.
Only tenant API paths with an assertion verified by `Authenticator::tenant` are counted;
internal/health paths and realtime sockets are exempt. Each request reads the effective
`tenancy.request-concurrency` setting. A mutex-protected per-tenant `Line` admits at once when a
slot is free and nobody waits; otherwise the request waits first-in, first-out for up to
`tenancy.request-concurrency-wait-ms` (default 2000, `0` refuses at once; spec p2/06 C12a), and a
released slot is handed to the oldest waiter still waiting (a `oneshot` per place; a dropped place
releases a slot sent to it). Past the wait it returns the contracted JSON:API
`503 TENANT_CONCURRENCY_LIMIT`, `Retry-After: 1`. Metrics without tenant labels:
`kn_core_tenant_concurrency_rejected_total`, `kn_core_tenant_concurrency_queued_total`. A permit
lives through response-body completion/error or cancellation; its drop hands the slot on and
removes an idle tenant entry. Router tests cover live changes, tenant isolation, racing
admissions, the line's order, dropped waiters and all release paths.

## Rate admission (spec p2/18)

`crates/kn-core/src/admission/` is the durable authority behind the edge's rate limits. Migration
`0031_rate_admission.sql` holds its `rate_*` tables; `0030_migrate_once.sql` adds
the generic once-only migrate step. The algorithm, policy parsing and wire types are kn-sdk-rust's
`kn-rate` (`kn-sdk-rust/crates/kn-rate/`), a path dependency like every SDK crate.

- **Routes** (`admission/routes.rs`): `/internal/rate-admission/contexts` (201),
  `/contexts/renew`, `/close-through` (204) and `/internal/rate-admission`, internal token only.
  The edge never calls them on an unlimited path: no call, no context, no clock read. A refusal it
  must not fail open on is a 503 with `{"reason": …}` from kn-protocol's closed list.
- **Lock order** (`admission/ledger.rs`): authority shared, context shared, policy guard
  (`rate_admission_gate`), realm head, ledger heads sorted by hash, capacity stripes in stripe
  order, receipt. The clock is sampled after the last lock. Change this order and the racing tests
  in `admission/it.rs` fail.
- **Capacity** (migration `0125_rate_capacity.sql`, runbook → Ledger capacity): `rate_capacity`
  counts heads and receipt slots (4096 per realm) in 16 stripes, each a sixteenth of the setting
  `rate.ledger.max-heads` / `rate.ledger.max-receipt-slots`. A new head or realm takes its share
  through `rate_capacity_take` (SECURITY DEFINER, the one seam from a `TenantTx`) or answers
  `503 capacity`; the recovery pass gives it back when it collects the row. A context records its
  internal credential's generation (`ledger::credential_generation`); a new generation retires the
  old one for good, and the pass reclaims fenced tombstones of a retired generation.
- **Realms**: a preauth bundle (generic IP, login IP, PAT IP) runs in the global realm under a
  labelled `PlatformTx`; a postauth or guest bundle runs in the tenant realm under a `TenantTx`.
- **Clock** (`admission/clock.rs`): `kn_infra.rate_clock_sample_v1()`, provided by the
  kn-dev `clock-provider/` extension on the database host. Without the provider finite paths close;
  unlimited ones keep serving.
- **Recovery** (`admission/recovery.rs`): an unknown clock moves the authority from `ACTIVE` to
  `RECOVERING`. Members reopen after the elapsed drift-corrected time covers the largest horizon,
  guest stages at their own horizon. The scan is one labelled `PlatformTx` across tenants.
- **Operator** (`admission/operator.rs`, runbook `docs/runbooks/rate-admission.md`):
  `kn rate-admission check|install|clear <key> [--tenant|--tier]` reads `DATABASE_*` only and exits
  `0`, `1` or `2`. `check` is read-only and lists every finite value that would close at rollout,
  and each ledger bound at 80 %. `clear --tier` names only tenants whose effective tier is that
  tier; `clear --tenant` writes the value's `record_version` like any system write.
- `kn/tests/rate_fleet.rs` (kn-dev root, `#[ignore]`, nightly): three `kn serve` processes on one
  ledger against a central GCRA oracle, with a partition and a crash.
- **Definitions**: Core ships the edge's and identity's setting definitions (kn-protocol's
  `modules/`, read in place) first, since
  their strict readers refuse a key they cannot read. Core checks the `rate-limit-rules` value with
  `kn_rate::policy::rule_problems`.
- `admission/it.rs` holds the ledger's database tests (`postgres: true`).

## Dependencies

`kn-config`, `kn-db`, `kn-nats`, `kn-outbox`, `kn-routes`, `kn-service`, `kn-settings` and
`kn-telemetry` are SDK crates in `kn-sdk-rust/crates/`: path dependencies in the root `Cargo.toml`'s
`[workspace.dependencies]`, with no tag and no rev. The `testing` features are dev-dependencies
only. `sqlx` matches kn-db's version and features (`sqlx::migrate!` embeds `migrations/`). The
kn-core crates are `version = "0.0.0"` and `publish = false`: kn-core has no version of its own.
One `Cargo.lock`, `rust-toolchain.toml` and `deny.toml` at the root serve every crate.

## Image

`Dockerfile` builds the `kn-core` image (kn-dev spec p1/12, D4): the split binary `kn-core` (`serve`
by default; `migrate`, `outbox`, `streams`) as a static musl binary on distroless, plus busybox's
`wget` for a compose healthcheck; it exposes 8080. A split install and kn-dev's split and gate
stacks run it; `distribution.yaml` pins it by digest.

- **Build context** is the kn-dev root (spec ops/monorepo D10); `Dockerfile.dockerignore` admits
  only the workspace's Rust inputs. Every input is in the tree or on crates.io, so the build needs
  no SSH mount, deploy key or token:

```bash
docker build -f kn-core/Dockerfile -t kn-core .
```

- **CI**: on every push to `main`, `ci.yml`'s `Images` job builds it when its inputs changed
  (`monorepo/affects.toml`) and pushes `ghcr.io/kelta-io/kn-core:<commit>`; an unchanged image is
  re-tagged with the new commit. A pull request builds no image. The package is private: pulling
  it needs a token with `read:packages`.
- **Releases**: kn-core has no tag or release of its own. A platform release is one kn-dev commit
  plus its image digests (`release.yml`, root `CLAUDE.md`). The old kn-core tags are kept in kn-dev
  as `kn-core/v<version>`.

P2/13 uses `kn_routes::ApiPrefixes::contract()` for both route migration and reserved
collection names; there is no separate Core prefix copy. `platform.public-base-url` defaults
to blank. Edge/identity setting packages are kn-protocol's `modules/`, read in place.

## P2/14 implementation in progress

`core-authz::snapshot` owns the pure tenant publication barrier: JSON-safe durable revisions,
maximum invalidation watermark, follower epoch/readiness, served registry fingerprint match,
and atomic complete-snapshot publication. Decisions execute under `with_current` so invalidated
handles cannot survive as authorization leases. Only startup/config follower lifecycle may call
mutation methods; runtime wiring, compiler, transactional revision/outbox and gate integration
remain pending. See `docs/authorization.md`; this increment is not acceptance completion.

Ordinary P2/14 config bursts may revalidate the identical complete bundle only after an
RR authoritative same-head/status read and atomic same-follower/ticket/watermark/metadata
checks. Full startup/reload/loss recovery always reload and compile. The backstop `reloaded` on a
ready follower compiles in place without closing the tenant (`refresh`, p2/14 2026-12-02). The installed head is
sound only because Pipeline/Loader compiler-input writes transactionally bump authz_revision;
never replace this with a row event version or compiler-input-hash memo of served metadata.
See docs/authorization.md and authz_it/lifecycle_builds.rs for the event-storm/catch-up proof.

P2/06 tenant edition validation accepts the same64-character tier-code domain as the tier API.
`maximum_length_tier_code_is_assignable` exercises API creation, actual pipeline assignment,
persisted edition and effective tier resolution, plus rejection of a65-character code.

kn-edge's settings catalog (kn-protocol `modules/kn-edge/`, read in place) includes the P2/14
bounded tenant-policy catch-up
retry delay from Protocol75/Edge29. Core must seed it so operators can change it through
the ordinary platform settings API; Edge fallback alone does not establish configurability.

## Approvals (spec p3/11)

**Security path.** `core-approvals` holds the engine; `core-authz::approvals` holds what it asks
authorization (`Authority`: the submit gate, approver availability, a field update's writer
check C12, the read scope's `participants` and the pending-approver owner branch C13, C14).

- **The lock is a pipeline check** (C11): `Pipeline::with_record_lock` takes
  `core_approvals::record_lock()`; every update and delete probes the pending index after the
  row lock, for every actor but a platform writer, after the gate and owner scope. `ADMIN_ONLY`
  passes an `ownerExemptEdit` update and an `ownerExemptDelete` delete. Any delete that passes
  cancels the pending request in the same transaction. A new pipeline the process writes user
  records through takes the lock too (`lib.rs`, the tools' test state).
- **One lock order** (C7): the record row, then the request row. Every hook's `PreLockHook`
  reads the request unlocked to find the record, locks the record, then the request.
- **Outcome writes** (C9) are `Request::approval_outcome` (scan-pinned to `core-approvals/src/lib.rs`,
  `field_access::scans::approvals_writer_is_used_only_by_its_owner`): `PlatformWriter::APPROVALS`
  with the acting user's attribution. It skips the identity stages and the lock, runs every
  storage stage (validation rules included), and may set a tenant-set non-computed
  `systemMaintained` field of a user collection. History records `APPROVAL` and the request.
  A refusal is `409 APPROVAL_OUTCOME_REFUSED` and rolls back the whole action.
- **Requests and assignments are `kind: log`** with no read or write permission: every
  non-portal profile may submit, and reads are narrowed by `participants`. The approvals admin
  is `MANAGE_APPROVALS` (setup grade).
- Tests: `authz_it::approvals` (submit, decisions, the lock, deletes, approvers, field updates,
  pins, the tool's names); the black-box cases are kn-dev `acceptance/automation/tests/approvals.spec.ts`.

## Approvals in the app (spec p3/12)

Runbook `docs/runbooks/approvals.md`. Security paths: `core-approvals/src/meta.rs`, the record
read's `record_metas` (`core-api/src/records.rs`), `core-authz` `approvals::record_path`, the
guest refusal in `read_scope::cedar_access`, `menu_counts` and `author::FlowLaunchAuthor`.

- **`meta.approval`** (C1): `core_api::record_meta::RecordMeta`, registered in `main()` with
  `RecordsState::with_meta`. It is served only on an HTTP `GET /api/{collection}/{id}` of a user
  collection by a signed-in user. `prepare` is one indexed statement; when it finds nothing, the
  read asks nothing more. The rules are pure functions in `core_approvals::meta` (`state`,
  `may_recall`, which `submit` reuses, and `locked`). There is no process registry: the statement
  reads `approval_process` in the read's `TenantTx`.
- **Record path** (C5): `Gate::query_refused` runs before a list or aggregate parses its query.
  `RecordGate` refuses `filter[collection]` or `filter[record]` alone on the two approvals
  collections (`400 required`). `cedar_access` refuses a guest on both collections (`403`).
- **Menu counts** (C10): shape rules are in `core_metadata::menus`. The author's read scope is
  `core_authz::menu_counts::MenuCounts`, bound after the menu rules, and checks only new or
  changed counts.
- **Settings** (C14): `ui.menus.max-counts` and `ui.realtime.min-refetch-ms` (client exposure).
- **`flow.launch`** (C13): `core_views` checks the input, and `Catalog::flow` resolves the name.
  `FlowLaunchAuthor` (`MANAGE_WORKFLOWS`) is bound before the view checks. `graph::view_edges`
  turns a literal flow into an edge. The `module` adapter's operations are the tenant's direct
  actions (kn-dev spec p6/06 C15; `core_views::module_invokes`, `tenant_module.direct_actions`,
  `docs/modules.md` → A view's `module` invoke).
- **Timeline sources** (C9): `activity-sources` gained `titleMessage`, `titleVariant` and
  `detailField` (migration `0064`). `core_model::activity_sources::copy_problems` requires a
  message for every variant value a row can serve. App copy lives in
  `metadata/ui-messages.app.en.json`, which kn-shell's copy must match.
- **Tests:**
  - `core_approvals::meta::tests`
  - `core_authz::approvals::tests::record_path_needs_both_filters`
  - `core_metadata::menus::tests`
  - `core_views` flow-launch tests
  - `core_model::package::tests` (`activity_sources_rows_load`, `every_activity_message_has_its_variants`, `approvals_inbox_view_route_and_link`, `record_route_lists_the_approval_actions`)
  - `authz_it::approvals` (`approval_meta_*`, `record_path_refuses_guests`, `assignment_*`)
  - `authz_it::menus` and `authz_it::views` count and launch cases

## Field security (spec p2/24)

`docs/authorization.md` → Field security is the map. When adding code:

- A new hook declares `reads()`; an empty answer is a reviewed statement, and the snapshot
  `every_bound_hook_declares_its_reads` shows it.
- An API write enters the pipeline through `Request::caller` with the access stage's `Admissions`;
  a new owner joins `core-authz/src/field_access/scans.rs`. So does a new direct `store::` read or
  raw SQL file: add the consumer to the contract's §2 first.
- A new platform write takes a `PlatformWriter` constant, never a label.
- A collection whose rows a route serves without a read scope sets `fieldGrants: false`.
- Test sites use `Request::testing` and `Admissions::testing_open` (feature `testing`).

## Native-module record routes (kn-dev spec p5/13 C24, security path)

[Spec p5/13](../specs/p5/13-suppression-unsubscribe-feedback.md) C1, C2, C24, D5, D7.

- **`nativeWrite`** (`CollectionSpec::native_write`, `{module, fields}`; kn-protocol's package
  schema): a collection of core's own package only (core-model `build_with_modules` and
  core-modules `check` refuse it elsewhere), every listed field one of the collection's. Today one
  collection: `email-suppressions` (`metadata/system/collections/email-suppressions.json`, table
  `email_suppression`, migration `0094`; `address` immutable, lower case, unique; read `VIEW_SETUP`,
  write `CUSTOMIZE_APPLICATION`; list view and record page seeded in `ui-routes.json` and
  `ui-views.json`). `message-templates.transactional` (BOOLEAN, default `true`, migration `0094`)
  is served on the internal template read's variants.
- **The routes** (`src/internal/module_records.rs`, through `InternalCalls`; kn-protocol
  `openapi/internal/module-records.yaml`): `POST /internal/tenants/{id}/module-records/{collection}/lookups`
  (`{field, value}` → `{records: [...]}`, at most 10, ASCII case folded on text) and `…/upserts`
  (`{match, create, widen?}` → `{id, outcome: created|unchanged|widened}`, a transaction lock on the
  folded match value), behind `KN_INTERNAL_TOKEN`. In order: `401` (no body), `403
  NATIVE_WRITE_NOT_DECLARED`, `400 INVALID_PAYLOAD`, `422 FIELD_NOT_NATIVE`, `404 TENANT_NOT_FOUND`
  (not `ACTIVE`), `409 AMBIGUOUS_MATCH`. A write runs the record pipeline in one `TenantTx` as
  `PlatformWriter::NATIVE_MODULE` (`native-module`), which may set only the collection's
  `nativeWrite` fields; record events go through the outbox; each write is audited
  `module-record.written` (actor `system`, `provenance: module:<id>`). An `unchanged` upsert writes,
  emits and audits nothing. No Rust names a module or the collection outside test fixtures.
- **Tests**: `internal::tests::module_records::*` (the six of the spec's test map),
  `authz_it::email_suppressions::email_suppressions_address_pattern_refuses_upper_case`,
  `core_metadata::message_templates::tests::transactional_defaults_true`.
