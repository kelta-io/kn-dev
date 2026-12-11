# P4.01 — Manifest v2 and module versions: one fetch, pinned by digest, and the platform registry

> **Status:** ✅ Built 2026-11-12: kelta-io/kn-protocol#181 and #183 (the contracts and the core
> package schema); kelta-io/kn-sdk-rust#74 (v0.27.3: the module audit entries); kelta-io/kn-core#216
> and #218, first released in kn-core v0.51.0 (`kn` is pinned with it by kelta-io/kn-dev#514); the
> `kn` wiring test, the Phase 4 test overlays and fixtures in this spec's kn-dev PR. The 47 cases of
> `acceptance/modules` passed with `KN_PHASE=4 KN_SLICES=p4/01` on a local all-in-one test stack
> built from the slice's kn-core. Spec reviewed (Craig, 2026-11-11: "Auto-approve everything");
> drafted 2026-11-11 from kn-protocol PR #1's v2 draft, cut to what Phase 4 builds.
> **Repos:** kn-protocol (manifest v2 and package-document schemas, the `module-versions` OpenAPI,
> error codes, the distribution's module versions under `modules/`), kn-core (the new crate
> `core-modules`: manifest checks, the fetch, the two stores, the routes, the seed step that
> replaces `system_modules.rs`; module-host paths, CLAUDE.md rule 10), kn-dev (`kn` wiring, the
> Phase 4 test overlays, `fixtures.sh` / `stack-origin.sh`, `acceptance/modules/`) · **Extractor
> session:** the p4/01 extractor session, 2026-11-11 (started by the Phase 4 planner session) ·
> **Implementer session:** the p4/01 implementer session, 2026-11-11 (started by the Phase 4 planner session)
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `W/` =
`kelta-worker/src/main/java/io/kelta/worker/`, `RC/` =
`kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/`, `MIG/` =
`kelta-worker/src/main/resources/db/migration/`. "Spec p1/NN", "p2/NN" and "p3/NN" are earlier
slices. Their terms are used as defined there: `TenantTx`, `PlatformTx`, `ConfigChanged`, package,
provenance, platform content, tree file, plan/apply, outbox, guard setting, `kn-egress`, session-only.
The Phase 4 plan's design calls 1, 2, 5, 8 and 9 and its Decisions Q1 and Q2 apply
([`README.md`](README.md)).

## 1. Scope

Inventory rows: `core.modules.registry`, the registry half: which module versions exist, where each
came from and what it pins. Slice p4/03 does the tenant half (installed modules: enable, disable,
health, uninstall) and slice p4/09 the pages. Carried from earlier phases: the platform module
registry and `distribution.yaml` seeding a fresh install (spec p1/12), the system modules' packages
that kn-protocol holds and migrate applies (spec p1/04 Q5: "Phase 4 replaces this with
manifests").

Today each tenant installs a module by URL. Its manifest is fetched from the module, once to plan,
again to install and again on every upgrade. Its UI bundle is pinned by `sha256` in object storage.
No platform-wide registry exists (prod: 2 modules, 5 installs in 3 tenants, all `ACTIVE`, all
protocol v1; 3 installs have a UI bundle; the largest stored manifest is 9461 bytes, 6182 on
average; `core.modules.registry` serves 23,125 requests in 30 days). Kelta Next keeps the job and
gives it one shape:

- **A module version** is a manifest plus the files it pins: a metadata package, a UI bundle, wasm
  components. Each file is named by a path and its `sha256`. Core fetches a version **once**, by
  the URL of its manifest, through `kn-egress`. It checks every file against its digest, stores the
  bytes, and never fetches them again. Every install of that version runs the same bytes.
- **Two stores** (rule 4). The **platform registry** holds the versions the platform operator
  registered by URL, plus the distribution's own modules, seeded by `migrate`. Every tenant may
  install from it, and its UI is trusted to run same-origin (Q1). A **tenant's own versions** are the
  ones its admin fetched by URL. Only that tenant sees them.
- **`module-versions`** is one JSON:API resource type with two routes. `/api/module-versions` is what
  a tenant may install: the platform registry's available versions and its own. A tenant admin
  fetches one there. `/api/admin/module-versions` is the platform registry, for the platform
  operator.
- **The distribution's modules** (kn-edge, kn-identity, kn-notify, kn-shell) become seeded registry
  rows. The compiled list `crates/kn-core/src/system_modules.rs` and its per-module Rust code go.

This slice writes nothing into a tenant and calls no module. Installing (p4/03), signed calls
(p4/02), invocation (p4/04), events (p4/05), routes (p4/06), UI serving (p4/08) and the wasm sandbox
(p4/11) read the stored versions this slice writes. It adds the first cases of
`acceptance/modules/` (`tests/module-versions.spec.ts`, `tests/platform-registry.spec.ts`).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A module version is named by its manifest's `id` and `version`. `id` matches `^[a-z][a-z0-9-]{1,62}$` and is stable forever: it is the provenance key `module:<id>`. `version` is a semantic version of at most 64 characters (Kelta Next drops build metadata: Annex A). `name` is at most 120 characters (today 200) and `description` at most 1000. | `W/module/ModuleManifestParser.java:67,86-88,180-192`; `RC/…/ModuleVersion.java:25` |
| R2 | A fetched manifest that is not JSON, or fails the schema, is refused before anything is stored. Each violation is its own error. | `W/module/ExternalModulePlanner.java:131-133`; `W/module/ModuleController.java:180-182` |
| R3 | A manifest for a protocol version the platform does not run is refused with its own code. | `ModuleManifestParser.java:32,35,169-178` (`UNSUPPORTED_MANIFEST_VERSION`) |
| R4 | The fetch follows no redirect. A `3xx` answer is a failure. | `W/module/ModuleHttpClient.java:27-29,162,212`; `RC/outbound/OutboundHttpClient.java:72` |
| R5 | The fetch is bounded. Connect timeout 5000 ms, total timeout 15000 ms. A byte cap is enforced while reading, not trusted from `Content-Length`: 1 MiB for the manifest, 5 MiB for the UI bundle. Only a `200` is accepted. | `ModuleHttpClient.java:58-62,60,210,214-216` |
| R6 | The fetch goes through an SSRF guard. Only an `https` URL is accepted, and it carries no credentials. A host must resolve to public addresses only, unless the operator allowed it explicitly. Link-local and metadata addresses are never reachable. | `RC/outbound/ModuleHostGuard.java:103-144` |
| R7 | The manifest and bundle fetches send no credentials: no assertion, no token, no cookie. The manifest is unauthenticated and must hold no secret. | `ModuleHttpClient.java:31-35`; `docs/module-protocol/openapi.yaml:102-115` |
| R8 | A UI bundle whose bytes differ from its declared `sha256` is refused (`UI_BUNDLE_MISMATCH`). The pinned bytes are stored by the platform and never proxied live from the module. | `ExternalModulePlanner.java:224-249`; `W/module/ExternalModuleUiBundles.java:69-71,91-111`; `ModuleController.java:485-501` |
| R9 | Nothing is fetched at call time: what runs is what was stored. | `W/module/ExternalModuleRegistry.java:59-66,341` |
| R10 | The same version with different content is refused (`SAME_VERSION_DIFFERENT_MANIFEST`). The same version with the same content changes nothing. | `ExternalModulePlanner.java:273-302` |
| R11 | A module URL has no query and no fragment. | `ModuleHttpClient.java:177-200` |
| R12 | A module that cannot be reached answers `502`. | `ModuleController.java:322-363` (`ModuleUnreachable`) |
| R13 | A tenant's modules are its own. Another tenant never sees them. | `MIG/V1__baseline.sql:2625-2644,4934-4935` (`tenant_module`, unique per tenant) |
| R14 | Capability timeouts are bounded. Action `timeoutMs` is 1–120000 (default 30000). A long-running action's `maxDurationSeconds` is at most 604800. A hook's `timeoutMs` is 100–5000 (default 2000). | `ModuleManifestParser.java:49-64` |
| R15 | The platform ships modules every tenant gets. Today these are three built-in modules found by a classpath scan. | `W/config/FlowConfig.java:190-215` |

## 3. Deliberate changes

### The manifest (kn-protocol `schemas/module/manifest.v2.schema.json`)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Manifest v2, cut to Phase 4** (field table: Annex A). The object is closed. `protocolVersion: 2` is the only version field: the manifest format is part of the protocol, so `manifestVersion` goes. Top level: `id`, `version`, `name`, `description`, `author`, `tier`, `baseUrl`; the pinned files `package`, `ui`, `wasmComponents`; the capability lists `actions`, `jobs`, `subscriptions`, `hooks`, `validators`; the ports `provides`, `requires`; and `credentials`, `egress`. | yes | Design call 1. The manifest holds only what the host must know before it calls the module. Everything the module adds to a tenant is package data. |
| C2 | **Everything a tenant can see or edit is in the package, not the manifest.** That covers collections, fields, permissions it defines, `flow-tools` rows (an action's palette entry and schemas), `job-types`, `event-types`, `credential-types`, `message-templates`, components, `module-routes.json` (module routes and webhooks; spec [p4/06](06-module-routes.md) C1, C2), views, slot assignments and setting definitions. The draft's embedded `metadata`, `settingDefinitions`, `catalogs`, `profileTemplates`, `permissions.defines`, `permissions.flows`, `ownedCollections`, `routes`, `webhook` and `ui.exposes` are therefore not manifest fields. | yes | Design call 1 and spec p2/08 Q1 (one item format). An upgrade then diffs package rows against provenance (p4/03), so tenant edits survive. |
| C3 | **A capability is wire shape plus runtime.** Each entry of `actions`, `jobs`, `subscriptions`, `hooks`, `validators` and each `provides[].operations` entry has a `key` (or `op`), a `runtime` (`http`, `wasm` or `native`), a `wasm` entry `{component}` exactly when the runtime is `wasm` (the component's world names its exports), and an enforced `timeoutMs`. Each list adds only its own wire fields (Annex A). The allowed runtimes: `hooks` and `validators` are `wasm` only, with `runtime` required (design call 6; spec p4/11). `actions`, `jobs`, `subscriptions` and port operations are `http` or `native`. A wasm action waits for a world that defines one: p4/11 defines `kn:extension/write@1.0.0` only. | yes | One shape, so p4/04, p4/05, p4/07 and p4/11 give behavior to fields this slice only validates and stores. |
| C4 | **`scope` is not a field: `tier` decides it.** `tier` is `system`, `platform` or `tenant` (default `tenant`). `system` and `platform` are platform-scoped and `tenant` is tenant-scoped, as the draft's `allOf` already forced. Where a version lives (the platform registry or a tenant's own) is the version's `source`, not a manifest field. | yes | One fact in one place. Q1 lets a tenant install a registry version of a `tenant`-tier module (kn-billing), so registry membership is not scope. |
| C5 | **`minPlatformVersion` goes.** Kelta Next has no single platform version: `distribution.yaml` pins each service by tag. Compatibility is the protocol version plus the port versions in `requires`. | yes | No value to compare against. Revisit when a release version exists. |
| C6 | **Pinned files.** `package` is `{path, sha256}`: the package document (C8). `ui` is `{manifest: {path, sha256}}`: the bundle's `ui-manifest.json` in spec p2/09a's format, `ui-bundle-manifest.v1`, whose `files` pins each asset with an SRI `sha256-…`. `wasmComponents[]` is `{key, path, sha256, world}`; p4/11 defines `world`. A path is relative to the manifest's URL. Its segments match `[A-Za-z0-9._-]+`, with no `.` or `..` segment, no `?` or `#`, and at most 512 characters, so every file is on the manifest's origin and under its directory. A UI asset's path is relative to its `ui-manifest.json`. | yes | Design calls 2 and 8. One pin chain from the manifest to every byte. The p2/09a loader format is reused, and its assets are JS under `assets/` only. |
| C7 | **Tier and runtime rules**, checked on the manifest alone (codes: C17). A tenant admin's fetch accepts `tier: tenant` only. The operator may register `platform` or `tenant`. `system` comes only from the distribution seed. `native` comes only from the seed: it is code linked into the platform binary. `kn-` ids are the platform's: the seed and the operator may use one (kn-billing is registered), a tenant fetch may not. The ids `kn`, `core`, `shell`, `tenant` and `label` are refused for every source (spec p4/08 C24). A tenant fetch may not use an id the platform registry holds either. The registry refuses to register an id the distribution seed has ever held, withdrawn or not (`422 MODULE_ID_RESERVED`, `meta.id`; amended by spec p4/13 C8), so a seed id always names the seed's module. Cross-references: keys are unique within each list, `wasm.component` names a declared component, and an `http` capability needs `baseUrl`. The manifest's `permissions` (spec p4/02 C15a) is checked for its shape only. Slice p4/03 resolves its names and bounds consent. `baseUrl` is an `https` URL with no userinfo, query or fragment. It is stored normalized: its WHATWG URL serialization (lower-case scheme and host, no default port), without a trailing `/`. The stored value is the one spec p4/02 signs calls for (the assertion `aud`). The host does not call it in this slice: p4/04 and kn-egress check it at call time. | yes | Q1 trust model. An id is the provenance key, so a tenant cannot shadow a registered module or a distribution one. |

### Files of a version

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **The package is one JSON document** (`schemas/module/package-document.v1.schema.json`): `{"formatVersion": 1, "files": [{"path", "content"}]}`. A file is a tree file, the same item plan/apply already reads (`config-plan.v1` `TreeFile`). Paths follow the package layout of spec p1/03: `package.json`, `collections/*.json`, `records/*.json`, `platform/*.json`, `routes.json`, `route-policies.cedar`. Each path is unique, relative, and at most 4096 characters. At fetch, core parses it with the package loader's structural check (`Package::parse`, check 1). `package.json`'s `id` must equal the manifest's `id`. A `tenant`-tier package holds no platform content (`platform/` files or `route-policies.cedar`): a tenant's fetch never writes a platform row, when it is fetched or installed. Spec [p4/06](06-module-routes.md) C2 narrows this: a fetched or registered version of any tier holding `routes.json` or `route-policies.cedar` is `PLATFORM_CONTENT_NOT_ALLOWED` (only the distribution's seed writes edge routes), and a module's routes are its `module-routes.json`, checked at fetch (`meta.problem: "ROUTES"`). Kn-dev spec [p8/21](../p8/21-mcp-load-bounds.md) C3 narrows it the other way for one file: a version the distribution seeds (`Source::Seed`) may hold `platform/setting-definitions.json` in a `tenant`-tier package, which the seed's migrate step writes as the platform; every other `platform/` file, and that file in a fetched or registered version, is still refused. Setting definitions are platform content, so where a tenant-tier module declares its own settings is slice p4/04's (README → Carried from earlier phases: `settingDefinitions[]`, 01 and 04). Checks against a tenant (references, conflicts) are p4/03's plan. | yes | The server never unpacks an archive (spec p2/36 D1). The document is bounded by size and file count, and it feeds the existing engine as it is. |
| C9 | **A version records its files.** The attribute `files` is `[{kind, path, sha256, bytes}]`. `kind` is `manifest`, `package`, `ui-manifest`, `ui-asset` or `wasm`. `path` is relative to the manifest's directory (the manifest's own entry is its file name). Every digest is over the bytes as fetched and stored. Two fetches are "the same version" exactly when the manifest's digest and every file's digest are equal. | yes | Fixes the reference's comparison of fetched text with `jsonb` text read back (§4). The digest is over bytes, never over re-serialized JSON. |

### The fetch

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **One fetch-and-pin step** serves both the operator's registration and a tenant admin's fetch (algorithm: Annex B). A version is fetched once. Its manifest is fetched first, then every file it pins, each checked against its digest. Nothing is stored unless every file passes, and then one transaction writes the version and its files. The fetch runs outside any database transaction, so no pooled connection waits on the network. Nothing is fetched again: install, upgrade and call time read the store. | yes | Design call 2. Today plan, install and upgrade each re-fetch the manifest, so the reviewed bytes and the installed bytes can differ. |
| C11 | **Through `kn-egress`, unchanged** (spec p3/05 C18): `https` only; no userinfo; a port in `net.egress.allowed-ports`; every resolved address checked against `net.egress.denied-cidrs` unless the exact `host:port` is in `net.egress.allowed-hosts`; one lookup, and the connection goes to the checked address; no proxy; TLS verified against the webpki roots plus `KN_TLS_EXTRA_CA_FILE`; no redirect; connect and total timeouts; the caller's byte cap. A refused destination is `422 DESTINATION_BLOCKED`. The reference's separate `KELTA_MODULE_ALLOWED_HOSTS`, its plain-`http` exception and its re-resolution on every request go. The fetch reads no `modules.allowed-hosts`: that call-time setting (spec p1/04) is slice p4/04's. | yes | One outbound guard for every tenant-chosen destination. An operator who allows a private host in `net.egress.allowed-hosts` allows it for every tenant-chosen destination, as for credential tests. |
| C12 | **Bounded by settings** (rule 1; C19). Per request: connect timeout, total timeout, and the byte cap of the file's kind. Per version: a deadline over all its files, a total byte cap and a file count. Concurrent fetches are bounded per process. A tenant has a fetch rate, a count quota and a stored-bytes cap. Core sends `Accept-Encoding: identity` and refuses any other `Content-Encoding`, so a cap counts the bytes received and no decompression bomb exists. A `Content-Length` above the cap fails before the body is read. | yes | R5 with numbers an operator can change. Outbound work is budgeted per tenant, as spec p3/05 C15 does for tests. |
| C13 | **Types.** The manifest, the package document and a `ui-manifest.json` must arrive as `application/json`, parameters allowed. An HTML error page is refused before it is parsed. A pinned file is checked by its digest alone. The type a UI asset is later served with (p4/08) comes from a closed table by extension, never from the fetched header. | yes | The digest already binds the bytes. The type check catches a misconfigured host early. |
| C14 | **The URL is the manifest's own URL**, any `https` URL to the file, at most 2048 characters. A module service may serve its manifest at `/.well-known/kn-module.json`, and a static host works too. It has no query and no fragment, so no signed URL or token is ever stored or logged. A caller may pin the manifest it reviewed by passing `sha256`. A different digest is refused, and nothing is stored. | yes | Static hosting needs any path, while R11 still holds. A caller-side pin lets an admin fetch exactly what they read. |

### Stores, resources and the seed

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **Two stores** (rule 4). The platform registry is `module_version` and `module_blob`, written and read in a `PlatformTx`. A tenant's request reads them with a labelled `begin_platform_read("module-registry-read")`, the pattern of the identity policy reads. A tenant's own versions are `tenant_module_version` and `tenant_module_blob`, with `tenant_id`, RLS, and every access in a `TenantTx`. A blob is content-addressed by `sha256`, holds `bytea`, and belongs to one store. A tenant's blob is never shared with another tenant or the platform, so no request crosses partitions to write. Deleting a version deletes the blobs no other version in its store references, in the same transaction. Blobs sit behind a `ModuleBlobs` port, and Phase 5 can move them to kn-files' object storage (design call 8). `core-modules` also gives readers one call for a version's file in a tenant's request. It reads the tenant's own store in its `TenantTx`, and a registry version's blob through the labelled platform read `module-blob-read`. It answers for any version that tenant can read (C16). Whether the version is installed is the caller's check (p4/03, p4/11). Spec p4/11's `ComponentSource::load(version, component)` is this call for a wasm component. | no (rule 4 is checked black-box by isolation) | Rule 4 by type. A platform row is never written from a tenant's transaction. |
| C16 | **`module-versions`** (JSON:API, spec p2/40; shape: Annex C). `/api/module-versions`: `GET` lists the tenant's own versions plus the platform registry's versions that are not withdrawn (`source`: `tenant` or `platform`). `POST {url, sha256?}` fetches into the tenant's own store: `201` with `Location`, or `200` with the existing resource when the same version and bytes are already there. `GET /{id}` returns any version the tenant can see; a withdrawn registry version is still readable by id. `DELETE /{id}` removes a tenant's own version (`204`). `/api/admin/module-versions` is the platform registry: `GET` (`filter[withdrawn]` too), `POST {url, sha256?}` registers, `GET /{id}`, `PATCH /{id} {withdrawn}`, and `DELETE /{id}` (`204`). Versions are immutable: a `PATCH` of any other attribute is `400 immutable` at its pointer. A distribution version refuses `PATCH` and `DELETE`. Lists merge their sources in memory, both bounded (`quota.module-versions`, `modules.registry.max-versions`). They sort by `moduleId`, then by semantic version descending (or `sort=createdAt` / `-createdAt`), and leave `manifest` out unless `fields[module-versions]` asks for it. `filter[moduleId]`, `filter[source]` and `filter[tier]` work on both routes. | yes | Rule 2. One type, because a version is the same thing wherever it lives. Removing a version a tenant has installed is p4/03's refusal (`MODULE_VERSION_IN_USE`). |
| C17 | **Errors** (new codes in kn-protocol `errors.yaml`). A request field fails with `400` at its pointer and a constraint code (spec p2/08): `url` not `https`, carrying userinfo, a query or a fragment, longer than 2048 characters, or not absolute is `format`; a malformed `sha256` is `format`. `422 DESTINATION_BLOCKED` (C11). `502 MODULE_FETCH_FAILED`: `meta.file` and `meta.reason`, one of `CONNECT`, `TLS`, `TIMEOUT`, `STATUS` (with `meta.status`), `REDIRECT`, `CONTENT_TYPE`, `CONTENT_ENCODING`, `TOO_LARGE`, `DEADLINE`. `422 MODULE_DIGEST_MISMATCH`: `meta.file`, `meta.expected`, `meta.actual`, with `source.pointer` `/data/attributes/sha256` when the caller's pin failed. `422 INVALID_MANIFEST`: one error per violation, `meta.pointer` a JSON pointer into the manifest (at the member a rule refuses, or at the object that lacks a required member, as spec p3/10 points into a tool's parameters) and `meta.constraint` its constraint code from `errors.yaml` (`required`, `pattern`, `enum`, `maxValue`, `unique`, `additionalProperties`, and the new `baseUrlRequired` and `wasmComponentUnknown`). `422 UNSUPPORTED_PROTOCOL_VERSION`, `422 TIER_NOT_ALLOWED`, `422 RUNTIME_NOT_ALLOWED`, `422 MODULE_ID_RESERVED`. `422 INVALID_PACKAGE`: `meta.file` and `meta.problem`; `PLATFORM_CONTENT_NOT_ALLOWED` is one problem. `422 INVALID_UI_BUNDLE`: the schema fails, `name` is not the module id, `version` is not the module version, or a budget is exceeded. `409 MODULE_VERSION_EXISTS`: same `id` and `version` with other bytes, in the same store. `409 MODULE_VERSION_READ_ONLY`: `PATCH` or `DELETE` of a distribution version, or a tenant `DELETE` of a registry version. `409 QUOTA_EXCEEDED` (`quota.module-versions`, `modules.registry.max-versions`; spec p2/06). `409 MODULE_STORAGE_FULL`. `429 MODULE_FETCH_TOO_SOON` with `Retry-After`. `503 SERVICE_UNAVAILABLE` with `Retry-After` while every fetch slot of the process is busy. | yes | R2, R3, R10 and R12 with today's jobs, and an error a client can act on. Errors about a fetched document point into it with `meta`, because `source` points into the request. |
| C18 | **Who may do what.** The new system permission `MANAGE_MODULES` is admin-grade (`setupGrade: true`): "Fetch, install, upgrade and remove modules. A module acts with the grants you consent to." It is in core's package and granted to the System Administrator profile. Tenant `POST` and `DELETE` need `MANAGE_MODULES`. Tenant reads need `VIEW_SETUP`. A PAT may fetch, because a fetch changes nothing until an install. Every `/api/admin/module-versions` route needs `MANAGE_TENANTS` through the platform-admin grant and carries the route tag `session-only`, like platform credentials (spec p3/05 C11). The edge's `pat-no-session-only` policy and core both refuse a PAT. Registering a version with a `ui` answers `meta.disclosure`, the sentence of spec p4/08 C2, so the operator is told the reach of what they register. | yes | A registered version runs its UI same-origin in every tenant that installs it (Q1), so registration is as sensitive as a platform credential. |
| C19 | **Settings** (core's package, namespace `modules`; `allowedScopes: [platform]` and `exposure: platform` unless noted. "Per tenant" means `allowedScopes: [platform, tier, tenant]` with `protected: true`, like `audit.member.max-per-minute`: only the platform admin sets a tenant's value). `modules.fetch.connect-timeout-ms` 500–30000, default 5000. `modules.fetch.timeout-ms` (one request, total) 1000–60000, default 15000. `modules.fetch.deadline-ms` (all files of one version) 5000–120000, default 60000. `modules.fetch.max-concurrent` (per process) 1–32, default 4. `modules.fetch.max-per-minute` (per tenant; every admitted fetch counts, failed ones too) 1–600, default 30. `modules.manifest.max-bytes` 4096–1048576, default 262144. `modules.package.max-bytes` 65536–33554432, default 4194304. `modules.package.max-files` 1–40000, default 10000. `modules.ui.max-file-bytes` 4096–16777216, default 5242880. `modules.ui.max-bytes` (all assets plus the manifest) 65536–104857600, default 20971520. `modules.ui.max-files` 1–2000, default 500. `modules.wasm.max-component-bytes` (per tenant; spec p4/11 → Install checks) 4096–67108864, default 4194304. `modules.version.max-bytes` 65536–268435456, default 67108864. `modules.registry.max-versions` 1–100000, default 1000. `modules.tenant.max-stored-bytes` (per tenant) 1048576–17179869184, default 268435456. The quota `quota.module-versions` (spec p2/06, per tenant, counter `count` of the tenant's own versions) defaults to 100. The operator's registrations have no rate: they are bounded by the process's fetch slots and `modules.registry.max-versions`. The edge route of both `POST`s gets a total timeout of 135 s, above the deadline's maximum. | yes | Rule 1. Defaults follow R5, with room for prod's largest manifest (9461 bytes) and a v2 UI build of several chunks. |
| C20 | **Audit and events.** New `event-types` rows (spec p2/11, `audit: true`): tenant `module-version.fetched`, `module-version.fetch-failed` (with the code, the reason and the URL's host, so probing shows), `module-version.deleted`; platform `platform-module-version.registered`, `.updated` (withdrawn or restored), `.deleted`. Each write also emits `kn.config.module-versions.changed` (platform) or `kn.config.module-versions.changed.<tenantId>` through the outbox, like every config row. No process caches module versions in this slice. | yes (audit log) | Rule 8. Later caches (p4/03, p4/08) get a feed. Probing internal addresses through the fetch leaves a trail. |
| C21 | **The distribution's modules are seeded registry rows** (replacing `system_modules.rs`). kn-protocol's `packages/system-modules/<id>/` becomes `modules/<id>/`. Each module directory holds `kn-module.json` (a v2 manifest: `kn-edge` and `kn-identity` with `tier: system`, `kn-notify` with `tier: platform`, `kn-shell` with `tier: system`; each starts at `1.0.0`, with no capability yet: p4/07 adds kn-notify's) and `package/` (today's files: `package.json`, `platform/setting-definitions.json`, `records/…`, `collections/…`, `routes.json`, `route-policies.cedar`). Next to them sits the generated `kn-package.json`: the package document built from `package/`, with files sorted by path and serialized as RFC 8785 canonical JSON. The manifest's `package.sha256` is that document's digest. `modules/index.json` lists the ids in apply order. kn-protocol's `npm run check` fails when the document or the digest does not match the tree. It also fails when a module's files changed against `main` while its `version` did not. kn-core vendors `modules/index.json` and each module's two files `kn-module.json` and `kn-package.json` as `metadata/modules/` (`scripts/vendor-modules.sh`, byte-equal, checked by a test). The build embeds that directory as data, so adding a distribution module is a data change. Core's component catalog file moves to `packages/core/records/components.json` (vendored as today). | yes (the seeded rows) | Design call 2. No module is compiled into a list, and each version carries its own version and digests. |
| C22 | **`kn migrate`'s step `seed-module-registry`** (replaces `load-system-module-packages`, same place: after `load-core-metadata-package`). For each seeded module in index order, it runs C7's checks for the `seed` source, builds and checks the package, then runs the existing package checks: `platform_package_problems`, and no setting namespace owned twice. In one `PlatformTx` per module it upserts the `module_version` row (`origin: distribution`, `url` null) and its blobs. If the stored row has the same id and version but other digests, the step fails: "module <id> <version> is already registered with other content: bump its version". A distribution version that is no longer in the seed is marked withdrawn, never deleted. The step then applies platform content exactly as today. `edge-routes` and `edge-route-policies` read each owner's routes from the seeded packages. The system collection registry (`wiring::packages`), `core_authz::views::hooks`' module ids and the settings and schema counts read the one parsed seed (`core_modules::seed`). Amended by spec [p4/07](07-ports-notify.md) C27: a seeder withdraws only the distribution versions of the module ids it seeds, and kn-notify seeds its own version with `seed-notify-module` through `kn_core::module_seed::register`. | yes (step name in its report lines) | One source of bytes per process. Migrate is the one writer of seeded rows, in both topologies: it is the only step that runs before every service. |
| C23 | **Serve checks the seed.** `kn serve` and `kn-core` add the startup task `module registry seed`. It reads the platform registry and is not done until every embedded seed version is stored with equal digests. Readiness waits on it, and the log says "run `kn migrate`", as for a schema that is behind. | no (readiness) | Serve and migrate must agree on the bytes. A pod with an older seed still passes during a rollout, because an old version is withdrawn, not deleted. |

### Test stacks

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C24 | **How a test stack reaches the module fixture** (`acceptance/modules/support/module-fixture.mjs`: an HTTPS server in the Playwright worker for the one host `module-fixture`, port 8443). Four test-only parts; no install sets any of them. (1) **Trust**: the Phase 4 test overlays set `KN_TLS_EXTRA_CA_FILE` to a CA bundle. The bundle is the GitHub stand-in's CA plus the fixture's CA (`acceptance/modules/support/certs/ca.test-only.pem`), and each CA's name constraint permits one name. (2) **Name**: locally, `extra_hosts: ["module-fixture:host-gateway"]` on `kn` (`compose/overlays/p4.test.yaml`) and on both `kn-core` replicas (`compose/overlays/split.p4.test.yaml`). In the gate, `compose/overlays/p4.gate.yaml` resets `extra_hosts`, and the runner container joins the stack's network with the alias `module-fixture` (p4/15's `gate.sh`). (3) **Address**: the fixture's address is private, so `fixtures.sh` and `scripts/stack-origin.sh` with `KN_PHASE=4` add `module-fixture:8443` to `net.egress.allowed-hosts`. It is an exact `host:port`, so any other port of that host and every other private address stay blocked. (4) **Rate**: `fixtures.sh` with `KN_PHASE=4` sets the platform value of `modules.fetch.max-per-minute` to 600. `acceptance/modules` fetches about 45 versions as one tenant in under a minute, past the seeded 30. Its rate case sets that tenant's own value to 1. | no | kn-egress's existing exception path (spec p3/05 C18, C22). The fixture lets every case make its own version and fault, with no image to publish. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Protocol v1 manifests and `/kelta/v1` side by side (the draft's "Versions side by side") | No compatibility (Guiding rule 1). The one tenant-built module is rebuilt on v2 by its owner (Q3). | Craig, 2026-11-02; README Q3 |
| `manifestVersion`, `scope`, `minPlatformVersion` | C1, C4, C5 | — |
| The draft's `ingest[]`, `storageAdapters[]`, `channels[]`, `actions[].mcp`, `catalogs.fieldTypes` (wasm field types), `platformEvents[]` | No module uses them (README → What production uses, Not in Phase 4). `subscriptions[].eventTypes` covers platform events when p4/05 opens them. | prod aggregates 2026-11-11 |
| `routes[].mount` and `ownedCollections[].adoptTable` | No external path to keep (README → Cut or merged), and no table is adopted (ROADMAP → Data rule). | — |
| Re-fetching the manifest at install and upgrade, and the `planHash` that compared the two fetches | C10: one fetch; p4/03's plan digest covers the stored version's id | `ExternalModuleService.java:121-125,147-153,351-359` |
| The reference's same-version check over `jsonb` text (reference bug: `jsonb` rewrites whitespace and key order, so the same bytes look different and a no-op is refused) | C9 compares digests of stored bytes. A behavior change, listed for the parity report. | `ExternalModulePlanner.java:273-302` vs `JdbcModuleStore.java:41,162,221` |
| `module_provisioned_resource.module_version varchar(20)` against a 64-character version | Provenance is spec p1/03's `package_resource`, with the version at full length. | `V190__module_provisioned_resource.sql:18` vs `V221__external_module_install.sql:28` |
| Signed manifests, publishers, listings | A marketplace is Phase 8 (README → Not in Phase 4). The digest pins what was reviewed; who published it is Phase 8's. | — |
| Built-in classpath modules (`kelta-core-actions`, `kelta-integration`, `kelta-schema`) | Their jobs are core flow tools (spec p3/02, p3/06), not modules. | `FlowConfig.java:190-215` |

## 5. Open questions

None for Craig. The design calls this spec makes or changes are recorded in §3 and in Build note
B1, each with its reason.

## 6. Test map

### Black-box (`acceptance/modules/`, `forSlice('p4/01')`)

Every case makes its own module version on the module fixture. The module id is `acc-<random>`, so
cases never collide, and the fixture's request log shows exactly what the stack fetched.

| Rule | Test | Where |
|---|---|---|
| C10, C9, R7 | `tests/module-versions.spec.ts › a tenant admin fetches a module version by URL, and every pinned file is fetched once without credentials` | acceptance/modules |
| R9, C10 | `› the stored version answers with the fixture gone, and reads fetch nothing` | acceptance/modules |
| R10, C9 | `› fetching the same bytes again answers 200 with the same version` | acceptance/modules |
| R10, C17 | `› the same version with other bytes is 409 MODULE_VERSION_EXISTS` | acceptance/modules |
| R8, C17 | `› a package that differs from its digest is 422 MODULE_DIGEST_MISMATCH and nothing is stored` | acceptance/modules |
| R8, C6 | `› a UI asset that differs from its SRI hash is 422 MODULE_DIGEST_MISMATCH` | acceptance/modules |
| C14 | `› a manifest that differs from the caller's sha256 is 422 at /data/attributes/sha256` | acceptance/modules |
| R4 | `› a redirect is not followed: 502 MODULE_FETCH_FAILED REDIRECT` | acceptance/modules |
| R5 | `› a status other than 200 is 502 MODULE_FETCH_FAILED STATUS` | acceptance/modules |
| C13 | `› a manifest that is not application/json is 502 MODULE_FETCH_FAILED CONTENT_TYPE` | acceptance/modules |
| C12 | `› a compressed answer is 502 MODULE_FETCH_FAILED CONTENT_ENCODING` | acceptance/modules |
| R5, C12 | `› a manifest over modules.manifest.max-bytes is TOO_LARGE, with or without Content-Length` | acceptance/modules |
| C12, C19 | `› a package over modules.package.max-bytes is TOO_LARGE` | acceptance/modules |
| R5, C19 | `› a manifest slower than modules.fetch.timeout-ms is TIMEOUT` | acceptance/modules |
| R6, R11, C14, C17 | `› a URL that is not https, has userinfo, a query or a fragment is 400 format at /data/attributes/url` | acceptance/modules |
| R6, C11 | `› a private address is 422 DESTINATION_BLOCKED, and only the allowed host:port passes` | acceptance/modules |
| R2, C1, C7 | `› an invalid manifest is 422 INVALID_MANIFEST at its path: <each Annex D fixture>` | acceptance/modules |
| R3 | `› protocolVersion 1 is 422 UNSUPPORTED_PROTOCOL_VERSION` | acceptance/modules |
| C7 | `› a tenant fetch of a platform or system tier is 422 TIER_NOT_ALLOWED` | acceptance/modules |
| C7 | `› a native runtime is 422 RUNTIME_NOT_ALLOWED` | acceptance/modules |
| C7 | `› a kn- id is 422 MODULE_ID_RESERVED` | acceptance/modules |
| C8 | `› a package whose package.json names another id is 422 INVALID_PACKAGE` | acceptance/modules |
| C8 | `› a tenant package with platform content is 422 INVALID_PACKAGE PLATFORM_CONTENT_NOT_ALLOWED` | acceptance/modules |
| C6, C17 | `› a UI bundle named for another module is 422 INVALID_UI_BUNDLE` | acceptance/modules |
| R13, C15 | `› tenant B neither reads nor lists tenant A's version, and fetches the same URL into its own store` | acceptance/modules |
| C18 | `› a member is refused and an anonymous caller is 401` | acceptance/modules |
| C16 | `› a tenant admin deletes its own version; a registry version is 409 MODULE_VERSION_READ_ONLY` | acceptance/modules |
| C21, C22 | `› the distribution's modules are seeded platform versions` | acceptance/modules |
| C19, C17 | `› fetches past modules.fetch.max-per-minute are 429 MODULE_FETCH_TOO_SOON with Retry-After` (sets the platform value, then restores it; skips without the platform admin) | acceptance/modules |
| C16, C18 | `tests/platform-registry.spec.ts › the platform admin registers a version by URL, and every tenant sees it` | acceptance/modules |
| C7 | `› the operator may register platform and tenant tiers, never system` | acceptance/modules |
| C7 | `› a tenant fetch of an id the registry holds is 422 MODULE_ID_RESERVED` | acceptance/modules |
| R10 | `› registering the same version with other bytes is 409 MODULE_VERSION_EXISTS` | acceptance/modules |
| C16 | `› a withdrawn version leaves the tenants' list and stays readable by id` | acceptance/modules |
| C16 | `› the platform admin deletes a registered version; a distribution version is 409 MODULE_VERSION_READ_ONLY` | acceptance/modules |
| C18 | `› a tenant admin without the platform grant is 403 on the registry` | acceptance/modules |

### Internal (unit and integration tests)

| Rule | Test | Where |
|---|---|---|
| C1–C7 | `kn-protocol scripts/validate.mjs`: every `schemas/module/examples/valid/*` passes and every `invalid/*` fails with its `expectations.json` code, constraint and path (Annex D) | kn-protocol CI |
| C21 | `validate.mjs › each modules/<id>/kn-package.json equals the canonical build of package/ and its digest is in kn-module.json`; `› a changed module bumps its version against main` | kn-protocol CI |
| C1–C7 | `core_modules::manifest::tests::annex_d_fixtures` (kn-protocol's vendored `schemas/module/examples/`: every `invalid/*` fails with its `expectations.json` code, constraint and pointer, every `valid/*` passes), `::protocol_and_shape_come_first` | kn-core |
| C7 | `core_modules::manifest::tests::rules_by_source` (seed, registered, fetched × tier × runtime), `::kn_prefix_is_platform_only`, `::wasm_entry_names_a_component`, `::http_needs_base_url`, `::paths_stay_under_the_manifest` | kn-core |
| C8 | `core_modules::package::tests::parses_with_check_1`, `::id_must_match`, `::tenant_tier_has_no_platform_content`, `::caps_files` (the document's byte cap is the fetch's: `core_modules::fetch::tests::stops_at_the_cap_without_content_length`) | kn-core |
| C10–C13 | `core_modules::fetch::tests` against a local TLS server with an extra CA and an allowed host: `::fetches_each_file_once`, `::stops_at_the_cap_without_content_length`, `::refuses_a_declared_length_over_the_cap_before_the_body`, `::refuses_compression`, `::deadline_spans_all_files`, `::no_redirect`, `::no_ambient_credentials`, `::nothing_stored_on_any_failure`, `::urls_are_https_without_query_or_userinfo`; through the routes, `kn_core::authz_it::module_versions::nothing_stored_on_any_failure` (a digest mismatch, a failed fetch and a blocked destination store nothing and each audit `module-version.fetch-failed`) | kn-core integration |
| C12, C19 | `core_modules::fetch::tests::concurrent_slots_answer_503_with_retry_after` (the slots), `core_modules::api::tests::no_slot_is_503_with_retry_after`; `kn_core::authz_it::module_versions::concurrent_slots_answer_503_with_retry_after`, `::rate_per_tenant_is_429`, `::quota_and_storage_are_409`, `::storage_full_is_409` | kn-core integration |
| C15 | `kn_core::authz_it::module_versions::tenant_rows_need_a_tenant_tx`, `::platform_rows_never_written_from_a_tenant_tx`, `::delete_drops_unreferenced_blobs_only`, `::rls_hides_other_tenants`; `kn_core::schema::tests::catalog_follows_conventions`, `::no_admin_bypass_policy`, `::app_role_has_dml_only` (the seven tables; blobs and file rows are content-addressed `check_catalog` exceptions) | kn-core integration |
| C16 | `kn_core::routes::tests::route_table` (snapshot of the new routes); `kn_core::edge::tests::declared_routes_pass_the_validator` (`core.api.module-versions`, `core.api.admin.module-versions`: `session-only` on the admin route, C19's read timeout); `core_modules::api::tests::lists_merge_and_sort_by_semver`, `::manifest_only_with_sparse_fields`, `::resource_is_annex_c`, `::list_filters`, `::withdrawn_is_the_one_writable_attribute`, `::asked_reads_the_url_and_the_pin`, `::manifest_errors_point_into_the_manifest`; `kn_core::authz_it::module_versions::lists_merge_and_sort_by_semver`, `::same_bytes_is_200` | kn-core |
| C18 | `kn_edge_core::policies::pat_and_missing_amr_are_refused_on_session_only` (existing, now for the new routes); `kn_core::authz_it::module_versions::admin_routes_refuse_a_pat_in_core`; `kn_core::authz_it::the_catalog_and_the_held_rows`, `::me_reports_the_access_model`, `core_model::package::tests::unknown_permission_name_is_refused` (`MANAGE_MODULES` in the catalog, held by System Administrator) | kn-edge, kn-core |
| C20 | `kn_core::authz_it::module_versions::writes_audit_and_config_changed_through_the_outbox` | kn-core integration |
| C21 | `core_modules::seed::tests::index_is_the_directory`, `::digests_match`, `::a_package_its_manifest_does_not_pin_is_refused`, `::edge_files_come_from_the_packages`. The copy is `scripts/vendor-modules.sh`'s, byte for byte from a named kn-protocol ref, as every vendored kn-protocol file is (B5) | kn-core |
| C22 | `kn_core::module_seed::tests::seed_writes_rows_then_platform_content`, `::changed_bytes_without_a_version_bump_fail`, `::a_dropped_version_is_withdrawn`, `::rerun_changes_nothing`, `::packages_pass_their_checks`, `::a_namespace_has_one_owner`, `::module_defaults_pass_their_checks`; existing `edge_routes` and settings tests on the seed | kn-core integration |
| C23 | `kn_core::module_seed::tests::serve_waits_for_every_seed_version` | kn-core integration |
| C23 | `kn::tests::process::serve_waits_for_the_module_seed` | kn-dev `kn/tests` |
| C24 | `kn/tests/compose.rs`: only the Phase 3 and 4 test overlays set `KN_TLS_EXTRA_CA_FILE`; the bundle is exactly the two test CAs; only the Phase 4 test overlays add `module-fixture`; the gate overlay resets it; no dev or split install file has either | kn-dev |
| C24 | `acceptance/modules npm run test:helpers` (the fixture's own checks: TLS for the one name, spaces, faults, request log) | kn-dev acceptance workflow |

## 7. Contracts touched

- kn-protocol `schemas/module/manifest.v2.schema.json` (Annex A), `package-document.v1.schema.json`,
  `schemas/module/examples/{valid,invalid}/` with `expectations.json` (Annex D; replaces the draft's
  `module/examples/`); `openapi/core/module-versions.yaml` (both routes, `x-kn-caller`, `Location`,
  the resource schema of Annex C); `errors.yaml` (C17's codes, their `meta` members, and the constraint codes `baseUrlRequired` and `wasmComponentUnknown`); `modules/<id>/`
  and `modules/index.json` (C21; `packages/system-modules/` goes; `packages/core/records/components.json`);
  `scripts/validate.mjs` (C21's checks); `generated/` (type names, JSON:API operations).
- kn-core's package: the `modules` setting definitions (C19), `quota.module-versions`, the
  `MANAGE_MODULES` permission and its System Administrator grant (C18), the `event-types` rows
  (C20), the edge routes `core.api.module-versions` and `core.api.admin.module-versions` (C16, C18,
  C19's timeout; core's `core.api.*` naming).
- kn-protocol PR #1 stays a reference draft. Each Phase 4 slice takes its part: the module-side
  endpoints (p4/04–p4/06), the assertion (p4/02), the WIT world (p4/11). Slice p4/15 closes it.

## 8. Docs to update

- kn-core `CLAUDE.md`: "Edge routes and system modules" becomes "Edge routes and the module seed"
  (C21, C22: `metadata/modules/`, `scripts/vendor-modules.sh`, `seed-module-registry`); a
  `core-modules` row in the crate map; rule 10's security paths gain `crates/core-modules` (p4/02's
  PR adds it to CLAUDE.md rule 10; this slice's code is already module-host code, so its PR names
  the path).
- kn-dev `CLAUDE.md`: `kn migrate`'s steps (`seed-module-registry`), the Phase 4 test overlays and
  the fixture's egress host (Test stack, Gate stacks), readiness's new task.
- kn-protocol `README.md`: `schemas/module/`, `modules/`.
- `acceptance/modules/README.md`: the status line and the inventory table.
- `inventory/features.yaml`: `core.modules.registry` gets this slice's tests (`extract_acceptance.py
  --sync-features`); its notes name p4/01 (registry, versions), p4/03 (tenant half) and p4/09 (UI).
- [`README.md`](README.md): row 01's Spec link; design call 2's change (B1).
- `ROADMAP.md` → Module protocol v2: the "Scopes + tiers" row says `tier` decides scope (C4).
- This status line.

## Annex A — Manifest v2 (Phase 4)

Closed objects throughout (`additionalProperties: false`). "Slice" names the slice that gives a
field behavior. This slice validates and stores every field. Amended by spec
[p4/07](07-ports-notify.md) C1, C19: `provides[]` gains `description`, the `op` and port-name
patterns and the namespace rule, and `jobs[].timeoutMs` is 1–120000 for `http` and 1–3600000 for
`native`.

| Field | Shape | Slice |
|---|---|---|
| `protocolVersion` | `2` | 01 |
| `id` | `^[a-z][a-z0-9-]{1,62}$`; a `kn-` id only for platform versions (seeded or registered) | 01 |
| `version` | `^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$` (`ui-bundle-manifest.v1`'s: no build metadata, which has no order), ≤ 64 characters | 01 |
| `name` | 1–120 characters | 01 |
| `description` | ≤ 1000 characters | 01 |
| `author` | ≤ 200 characters, display only | 01 |
| `tier` | `system` \| `platform` \| `tenant` (default `tenant`) | 01 (rules), 03 (install) |
| `baseUrl` | `https` URL, no userinfo, query or fragment, ≤ 2048; required when any capability is `http` | 04 |
| `package` | `{path, sha256}`: the package document (C8) | 01 (pin), 03 (apply) |
| `ui` | `{manifest: {path, sha256}}`: a `ui-bundle-manifest.v1` whose `name` is `id` and `version` is `version` | 01 (pin), 08, 14 |
| `wasmComponents[]` | `{key, path, sha256, world, type?, limits?}`: `path` relative to the manifest like every pinned file (a wasm-only module has no `baseUrl`); `world` one of spec p4/11's worlds (`kn:extension/write@1.0.0`); `type` `component` (default) \| `javascript`; `limits {fuel? ≥ 1, memoryMiB? 1–512}`, the lower of these and the platform's applies | 01 (pin), 11 |
| capability (base) | `{key, runtime?, wasm?: {component}, timeoutMs?}`; `runtime` `http` \| `wasm` \| `native`, default `http` where the list allows it; `wasm` present exactly when `runtime` is `wasm`; `component` is a `wasmComponents[].key` | 01 |
| `actions[]` | capability (`http` \| `native`) + `async?: {maxDurationSeconds: 1–604800}`; `timeoutMs` 1–120000, default 30000; its palette entry and schemas are the package's `flow-tools` row of kind `module` naming `<id>:<key>` | 04 |
| `jobs[]` | capability (`http` \| `native`); `key` is a package `job-types` key; `timeoutMs` 1–120000, default 30000 | 04 |
| `subscriptions[]` | capability (`http` \| `native`) + `eventTypes: [event-types name]` (1–50) + `collections?: [name]`; `timeoutMs` 1–30000, default 10000 | 05 |
| `hooks[]` | capability, `runtime: wasm` required; the hook fields spec p4/11 defines (→ Capabilities in the manifest: `collections`, or `*` alone; the events `beforeCreate` \| `beforeUpdate` \| `beforeDelete`; `order` 0–10000, default 1000; `failurePolicy` `fail` \| `ignore`; `reads`; `writes`); `timeoutMs` 100–5000, default 2000 | 11 |
| `validators[]` | capability, `runtime: wasm` required; the validator fields spec p4/11 defines (`collections`, or `*` alone; the operations; `fields`; `reads`); `timeoutMs` 100–5000, default 2000 | 11 |
| `provides[]` | `{port, version ≥ 1, operations: [{op, runtime?: http \| native, timeoutMs? 1–30000 default 10000}]}`; `port` matches `^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)*$` | 07 |
| `requires[]` | `{port, version ≥ 1, optional? (default false)}` | 03, 07 |
| `credentials[]` | `{key, type}`: a named credential the module reads, of a `credential-types` key | 04 |
| `egress` | `{hosts: ["host:port", …]}`, exact names, at most 50 | 04, 11 |
| `permissions` | the service principal's grants, `{system?, objects?, fields?}`, default `{}`: spec p4/02 C15a's shape | 01 (shape), 02, 03 (consent) |

Until the Phase 4 gate the schema is a draft (`2.0.0-draft`). A later slice may amend it in
kn-protocol, with its reason in its spec, as p4/02 (`permissions`) and p4/11 (the hook, validator
and component fields) do. Slice p4/11 also adds `core_wasm::check(bytes, declared)` to the fetch,
right after a component's digest (Annex B step 3; spec p4/11 → Install checks). For a component the
check only validates (`wasmparser`) and applies static caps: it never compiles. A component it
refuses is `422 INVALID_WASM_COMPONENT` with `meta.file` (the component's path) and `meta.problem`
(the check's code), and nothing is stored.

## Annex B — The fetch, step by step

1. **Admit.** Check the request fields (C17 `400`). For a tenant, check the rate
   (`modules.fetch.max-per-minute`, `429`), the quota and the stored bytes (`409`). Take one of the
   process's `modules.fetch.max-concurrent` slots, or answer `503`. Start the version's deadline
   (`modules.fetch.deadline-ms`).
2. **Manifest.** `GET <url>` through kn-egress, with `Accept: application/json` and `Accept-Encoding:
   identity`, no credential, and the caps of C19. Require a `200`, `application/json` and identity
   encoding. If `sha256` was given, compare the digest. Parse it and validate it against the schema,
   then run C7's rules for this source.
3. **Files.** Resolve each pinned path against the manifest's directory URL. Fetch the package, then
   the UI manifest, then each asset its `files` lists, then each wasm component, one at a time, under
   each kind's cap and the version's remaining deadline and byte budget. A file arrives once even
   when two entries name it. Check each digest as its last byte arrives. Check the package document
   (C8) and the UI manifest (C6) as soon as each is in.
4. **Decide.** Any failure answers its error, writes `module-version.fetch-failed`, and stores
   nothing. If the store holds the same `id` and `version`: equal digests answer `200` with that
   version, and other digests answer `409 MODULE_VERSION_EXISTS`.
5. **Store.** In one transaction of the store's kind: insert the version row and every blob its
   store lacks, write the audit event and `kn.config.module-versions.changed` through the outbox,
   and commit. Answer `201` with `Location`.

## Annex C — The `module-versions` resource

```json
{
  "jsonapi": { "version": "1.1" },
  "data": {
    "type": "module-versions",
    "id": "0193f5a2-7c1e-7b3a-9f10-2d4c5e6f7a8b",
    "attributes": {
      "moduleId": "acc-example",
      "version": "1.0.0",
      "name": "Example",
      "description": "A module the cases make.",
      "author": null,
      "tier": "tenant",
      "source": "tenant",
      "origin": "fetched",
      "url": "https://modules.example.com/example/1.0.0/kn-module.json",
      "baseUrl": "https://modules.example.com/example/api",
      "manifestSha256": "…64 hex…",
      "packageSha256": "…64 hex…",
      "uiSha256": "…64 hex…",
      "bytes": 18234,
      "files": [
        { "kind": "manifest", "path": "kn-module.json", "sha256": "…", "bytes": 612 },
        { "kind": "package", "path": "kn-package.json", "sha256": "…", "bytes": 1840 },
        { "kind": "ui-manifest", "path": "ui/ui-manifest.json", "sha256": "…", "bytes": 402 },
        { "kind": "ui-asset", "path": "ui/assets/widget-3f9a1c2e.js", "sha256": "…", "bytes": 15380 }
      ],
      "withdrawn": false,
      "createdAt": "2026-11-11T12:00:00Z",
      "manifest": { "protocolVersion": 2, "id": "acc-example", "…": "the manifest as fetched" }
    },
    "links": { "self": "/tenant-a/api/module-versions/0193f5a2-7c1e-7b3a-9f10-2d4c5e6f7a8b" }
  }
}
```

`source` is `platform` or `tenant`. `origin` is `distribution` (seeded; `url` and `baseUrl` null),
`registered` (the operator, by URL) or `fetched` (a tenant admin, by URL). `withdrawn` is only ever
`true` for a platform version. `uiSha256` is the UI manifest's digest. Every attribute is read-only
except `withdrawn` on `/api/admin/module-versions/{id}`. The write body is `{"data": {"type":
"module-versions", "attributes": {"url": "…", "sha256": "…"}}}`, with `sha256` optional.

## Annex D — Invalid manifest fixtures

kn-protocol `schemas/module/examples/invalid/`. Each fixture's `expectations.json` entry names the
error code, the constraint code and `meta.pointer`. The black-box cases make the same manifests and
fetch each one through the module fixture.

| Fixture | Code | Path |
|---|---|---|
| `missing-id` | `INVALID_MANIFEST` (`required`) | empty (the root) |
| `bad-id` (`Example`) | `INVALID_MANIFEST` (`pattern`) | `/id` |
| `unknown-field` (`metadata`) | `INVALID_MANIFEST` (`additionalProperties`) | `/metadata` |
| `bad-version` (`1.0`) | `INVALID_MANIFEST` (`pattern`) | `/version` |
| `bad-digest` (`package.sha256` upper case) | `INVALID_MANIFEST` (`pattern`) | `/package/sha256` |
| `escaping-path` (`../package.json`) | `INVALID_MANIFEST` (`pattern`) | `/package/path` |
| `http-without-base-url` (`runtime: http`, no `baseUrl`) | `INVALID_MANIFEST` (`baseUrlRequired`) | `/actions/0/runtime` |
| `wasm-without-entry` (a hook with `runtime: wasm`, no `wasm`) | `INVALID_MANIFEST` (`required`) | `/hooks/0` |
| `wasm-unknown-component` (a hook) | `INVALID_MANIFEST` (`wasmComponentUnknown`) | `/hooks/0/wasm/component` |
| `http-hook` | `INVALID_MANIFEST` (`enum`: a hook's `runtime` is `wasm` only) | `/hooks/0/runtime` |
| `duplicate-action-key` | `INVALID_MANIFEST` (`unique`) | `/actions/1/key` |
| `action-timeout-too-long` (120001) | `INVALID_MANIFEST` (`maxValue`) | `/actions/0/timeoutMs` |
| `protocol-v1` | `UNSUPPORTED_PROTOCOL_VERSION` | `/protocolVersion` |
| `platform-tier` (fetched by a tenant) | `TIER_NOT_ALLOWED` | `/tier` |
| `native-action` (fetched) | `RUNTIME_NOT_ALLOWED` | `/actions/0/runtime` |
| `kn-prefix` (`kn-example`, fetched by a tenant) | `MODULE_ID_RESERVED` | `/id` |

## Build notes

- **B1. Design call 2, changed** (decided for kn-notify by spec [p4/07](07-ports-notify.md) C27:
  kn-notify's migrate registers its own version, and kn-core carries no copy of its package). The plan said the vendored package copies in kn-core go. They stay,
  as data. `metadata/modules/` holds two files per module, and `system_modules.rs`' compiled list and
  per-module code go. The bytes must ship in the image that runs `migrate`. An install may be offline,
  and the edge's and identity's routes must exist before any service serves, so `migrate` cannot
  fetch them. kn-core's migrate is the only step that runs before every service in both topologies.
  kn-edge and kn-shell have no migrate of their own. When a module's own migrate can write its seed
  through a `core-modules` library call, its copy leaves kn-core: p4/07 decides this for kn-notify,
  whose split topology has its own migrate. Until then the seed directory is the one place a
  distribution module's version lives, and kn-protocol stays its source (rule 9).
- **B2.** Blobs are `bytea` in Postgres (design call 8). A version's files are held in memory while
  it is fetched, so memory per process is bounded by `modules.fetch.max-concurrent` ×
  `modules.version.max-bytes` (default 4 × 64 MiB).
- **B3.** `MODULE_FETCH_FAILED` is `502` for every reason, including `TOO_LARGE` and `CONTENT_TYPE`:
  the module's host answered badly, and `meta.reason` tells which way.
- **B4.** The tenant list reads the platform registry with a labelled platform read and the tenant's
  versions in a `TenantTx`, then merges them in memory. Both sets are bounded by settings, so no
  cross-partition SQL exists.
- **B5. The seed's copy has no cross-repo test.** The test map named
  `core_modules::seed::tests::vendored_equals_kn_protocol`, byte-equal against the pinned
  kn-protocol. kn-core's CI has no kn-protocol checkout, and no other vendored kn-protocol file
  (`scripts/vendor-protocol-schemas.sh`, `scripts/vendor-component-catalog.sh`) has such a test.
  The copy is `scripts/vendor-modules.sh`'s, byte for byte from a named ref; kn-protocol's
  `validate.mjs` checks each `kn-package.json` is the canonical build and its digest is in
  `kn-module.json`, and kn-core's `digests_match` fails a copy whose package its manifest does not
  pin.
- **B6. `meta.pointer`, not `meta.path`.** C17 first named the manifest pointer `meta.path`. Every
  error of a `/{slug}/api` route already carries `meta.path`, the request's path (core-authz
  `enveloped`), so kn-protocol `errors.yaml` names it `meta.pointer`, and the black-box cases read
  `meta.pointer`.
- **B7. Route ids.** §7 named the routes `core.module-versions` and `core.admin.module-versions`.
  They are `core.api.module-versions` and `core.api.admin.module-versions`, as every other
  `/api/**` route of core's `routes.json`.
- **B8. Where the integration tests live.** The routes' integration tests need core's router,
  authorization, settings and outbox, so they are kn-core `authz_it::module_versions::*`, beside the other
  route suites, not `core_modules::*::it`. The seed step's are `kn_core::module_seed::tests::*`.
  `core-modules` keeps the unit tests, and its fetch tests run a local TLS server.
