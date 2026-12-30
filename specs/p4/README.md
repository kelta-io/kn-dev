# Phase 4 — Module host v2 + SDKs

**Phase closure:** closed by maintainer decision on 2026-11-15. See [closeout.json](closeout.json) and [documented history](../../docs/history.md#phase-4). The [cumulative Phase 5 gate](../../reports/p5-gate.json) passed on 2026-12-30 and supplies the first paired proof of this phase. The planning status and individual slice table below are historical.


Scope and gate: `ROADMAP.md` → Phases → Phase 4. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Inventory
rows are the 11 `target.phase: 4` rows of `inventory/features.yaml`. Each row's `planned: slice
p4/<n>` note names the slice that completes it. When a row is split across slices, the slice table
says which half each slice does.

**Status (2026-11-13):** 🔵 Building. Slices 01, 02 and 03 are built (kn-core v0.53.0, pinned in
`distribution.yaml`). Slice 06 is built (kn-sdk-rust v0.30.0, kn-edge v0.8.0, kn-core kelta-io/kn-core#232 and #234 on `main`, not yet in a kn-core release or pinned; `kn/tests/modules.rs` and its black-box cases have not run; spec 06 §10). Slice 11 is built (kn-core kelta-io/kn-core#230 and #243, kn-sdk-rust v0.34.0, kelta-io/kn-sdk-web#79; #243 is not yet in a kn-core release, and its black-box cases have not run; spec 11 §10). Slice 04 is built in kn-core `main` (kelta-io/kn-core#231, #233, #235), not yet in a kn-core release. Slice 09 is built (kn-sdk-web v0.10.0, kn-shell v0.11.0, kn-core kelta-io/kn-core#244 on `main`, not yet in a kn-core release; its cases have not run; spec 09 §9). Slice 12 is built (kn-billing v0.1.0, kn-sdk-rust v0.37.0, kn-sdk-web v0.11.1, kn-shell v0.12.1, kn-core kelta-io/kn-core#248, not yet in a kn-core release or pinned; its cases have not run; spec 12 §10). Slice 14 is built (kn-sdk-rust v0.36.0, kn-sdk-web v0.10.0, kn-edge v0.9.0, kn-shell v0.11.0, kn-core kelta-io/kn-core#245, not yet in a kn-core release or pinned; its cases have not run; spec 14 §10). Slice 07 is built (kn-core v0.55.0, kn-notify v2.0.0, kn-identity v0.8.0, kn-sdk-rust v0.37.2, kn-edge v0.9.2, and `kn` on them; not yet pinned in `distribution.yaml`, and its black-box cases have not run; spec 07 §9 → As built). Specs 05, 08, 10 and 13 are reviewed and not built (specs 10 and 13 since 2026-11-13). Spec 15 (the gate) is reviewed, and its list and runner half are built (spec 15 §9). Every
slice has a spec. The slice list, order and design calls were written on 2026-11-11.
Craig decided Q1–Q3 on 2026-11-11 (→ Decisions). Every Phase 4 spec is
approved as written, and Phase 4 PRs merge on green, until the Phase 4 gate (Q2; CLAUDE.md
rule 10, Phase 4 exception).

**Scope.** Today's module jobs, each with the simplest design that does the job: a platform
operator registers a module; a tenant admin installs it after reading what it adds and consenting
to what it may do, upgrades it without losing the tenant's edits, disables or uninstalls it; the
module's actions run as flow steps, its schedules as scheduled jobs, its event subscriptions as
deliveries with a dead letter, its routes and webhooks through the edge, its UI inside the shell;
the module calls back into the platform as its own service principal; a module author builds it
with an SDK and proves it with a conformance kit. Phase 4 also builds the one sandbox (wasm) that
sync hooks and, right after this phase, tenant scripts run in (spec p3 → Decisions, Q2). Kelta
Next has no module host yet: kn-core reaches kn-notify through two hard-wired ports and the shared
`KN_INTERNAL_TOKEN` (`crates/kn-core/src/system_modules.rs`: "Phase 4's module manifests replace
this").

**What production uses** (prod aggregates, 2026-11-11): two modules, both protocol v1. Billing
has 3 installs in 3 tenants, a UI bundle, 18 actions, events, hooks, routes, schedules,
services (the entitlements port), a Stripe webhook and a metadata package (15 collections and 35
fields provisioned across installs). One tenant-built module has 2 installs, 2 actions and
permissions, with no UI. `core.modules.registry` serves 23,125 requests in 30 days; installs by
URL, 3. No module uses ingest, storage adapters, realtime channels, MCP exposure, module field
types, module flow triggers or wasm.

**Gate:** every Phase 1–3 suite again, plus the Phase 4 suite `acceptance/modules/` (registry,
install from the registry and by URL with consent, upgrade, uninstall, module flow tools, schedules, event delivery and its dead
letter, module routes with SSE and WebSocket, module UI same-origin and
isolated, a wasm hook) and each slice's cases in
the existing suites; `kn-conformance` green against kn-billing, kn-notify and the stub module;
billing's slice tests against `stripe-mock`; green twice in a row on **both** topologies from
fresh volumes, on one pinned `distribution.yaml` (→ The gate).

## Slices

| # | Slice | Repo | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Manifest v2 and module versions: the manifest schema (identity, version, `tier`, base URL or wasm component, each capability's wire shape and `runtime`, required ports, egress hosts, credential reads, UI bundle digest, the package digest), `module-versions` (a module version fetched once by URL through `kn-egress`, its manifest, package and bundle pinned by `sha256` and stored), the platform registry (versions the platform operator registered, which every tenant may install, trusted to run their UI same-origin), the distribution's modules (kn-notify, kn-identity, kn-edge, kn-shell) as seeded registry rows replacing the compiled `system_modules.rs` list; kn-protocol PR #1's v2 draft is the starting text, cut to what this phase builds | kn-protocol, kn-core, kn-dev | `core.modules.registry` (registry half) | — | [✅ Built](01-manifest-registry.md) |
| 02 | Service principals and signed calls (security): one `SERVICE` principal per install (spec p1/06 reserved the type; not a seat, cannot sign in) whose grants are the consented permissions; core's ES256 assertion on every call to a module (`body_sha256`, `htm`, `htu`, a short lifetime) and the module JWKS; a short-lived access token for the install's principal on every call, minted by kn-identity, which the module uses for the public API | kn-core, kn-identity, kn-protocol, kn-dev | `core.modules.signing-jwks`, `core.modules.service-principals` | — | [✅ Built](02-service-principals.md) |
| 03 | Install, consent, upgrade, uninstall (security): `tenant-modules` as a resource (install a registered version or any module by URL (Q1), enable, disable, status); the install plan (what the package adds, the permissions the principal gets, egress hosts, credential reads, required ports, settings), consent, and apply through Phase 2's plan/apply engine with provenance `module:<id>@<version>`; an upgrade plans the new package against provenance and keeps every tenant edit, and asks consent again when grants widen; the uninstall plan (what is removed, what data stays) | kn-core, kn-protocol, kn-dev | `core.modules.install-plan`, `core.modules.registry` (tenant half) | 01, 02 | [✅ Built](03-install-consent.md) |
| 04 | Invocation: `actions[]` as `flow-tools` rows of kind `module` (spec p3 design call 4); async actions (`202` and a module task the principal completes, no task token; the step waits as spec p3/08's waits do); `jobs[]` as module `job-types`, with packaged `scheduled-jobs` rows for their schedules (spec p3/01's job port, generalized; spec 04 C10, C15, C16); resolved settings sent on every call (spec p1/04 C21); credential reads declared in the manifest (spec p3/05); the per-module egress allowlist (`kn-egress`); enforced timeouts; health and a breaker whose state every replica shares (`DEGRADED`) | kn-core, kn-protocol, kn-dev | `core.modules.invocation` (calls half) | 03 | [✅ Built](04-invocation.md) |
| 05 | Events to and from modules: an install's subscriptions to `event-types` entries and record events, delivered at least once by a work consumer per install with backoff (on `KN_MODULE_DELIVERIES`, which core's fan-out fills from `KELTA_RECORDS` and `KELTA_EVENTS`; spec 05 D1), dead letters listed and replayed through `kn events dead` and by the tenant's admin; events a module publishes (`POST /api/module-events`) are `event-types` entries owned by the module, so spec p3/09's triggers start flows on them | kn-core, kn-protocol, kn-dev | `core.modules.event-delivery` | 03 | [✅ Built](05-module-events.md) |
| 06 | Module routes through the edge (security): a module's routes and inbound webhooks come from its package's `module-routes.json`, owned by `module:<id>`, each with a declared permission or `public` (today's module routes declare none); the edge matches them per tenant from its tenant document and routes them to core, which checks them again and makes the signed module call, so the edge has no module upstream and `kn-routes`' `Service` enum stays closed (spec 06 D1); SSE and WebSocket pass through; the public webhook route hands the raw body and headers to the module, which verifies its provider's signature | kn-edge, kn-core, kn-sdk-rust, kn-protocol, kn-dev | `core.modules.invocation` (routes half) | 01, 02, 03 | [✅ Built](06-module-routes.md) |
| 07 | Ports between modules, and kn-notify on v2: `provides[]` / `requires[]` (install blocks on an unmet required port), core brokers a port call to its provider for the caller's principal (the provider acts with its own token, spec 07 D1); kn-notify gets a manifest and its package comes from it (no vendored copy in kn-core), `notify.send` and the `notify.email` tool become its declared port and action, and its internal calls move from `KN_INTERNAL_TOKEN` to signed calls (02); the shared token then serves only system modules | kn-core, kn-notify, kn-protocol, kn-dev | — (generalizes spec p3/10's port) | 04 | [✅ Built](07-ports-notify.md) |
| 08 | Module UI (security, kn-shell `src/boot/**`): the bundle fetched with its version (01), `sha256`-checked and kept in a content-addressed blob store, served immutable at `/ui/modules/{id}/{sha}/`; a registered module's UI runs same-origin; module entries in the import map through `GET /api/ui/manifest`; `registerComponent` in `@kn/shell-api`, so module components join the component catalog with their descriptors and are placeable in views; `@kn/shell-api` and `@kn/mfe-vite` move to kn-sdk-web and are published for module authors | kn-shell, kn-sdk-web, kn-core, kn-protocol, kn-dev | `core.modules.ui-bundles`, `sdk.plugin-sdk` | 01, 03 | [✅ Built](08-module-ui.md) |
| 09 | Modules pages: the platform registry, the tenant's available and installed modules, the install plan and consent dialog, a module's detail (health, actions, provisioned resources, dead letters), enable, disable, upgrade and uninstall, all as seeded views of the setup bundle (spec p2/41) | kn-shell, kn-sdk-web, kn-core, kn-dev | `core.modules.registry` (UI) | 03, 05, 08 | [✅ Built](09-modules-pages.md) |
| 10 | Module SDK and conformance: kn-sdk-rust `kn-module` (manifest types generated from kn-protocol, assertion checks against core's module JWKS, the call's principal token, typed handlers for actions, async tasks, events, routes, webhooks and schedules, settings per call) and `kn-conformance` (the protocol's black-box checks against any module URL, plus a stub module that passes them), run in each module repo's CI | kn-sdk-rust, kn-protocol, kn-dev | — | 04, 05, 06 | [✅ Built](10-module-sdk.md) |
| 11 | The wasm runtime (security): kn-core `core-wasm` on wasmtime (fuel, memory cap, epoch deadline, a pre-initialized instance pool), the WIT world `kn:extension` in kn-protocol, `runtime: wasm` capabilities pinned by `sha256` (sync write hooks and validators first), host functions limited to what the capability declares; the Rust guest SDK (`wit-bindgen`) and the JS guest SDK (javy); a wasm stub in `kn-conformance` | kn-core, kn-protocol, kn-sdk-rust, kn-sdk-web, kn-dev | — (spike c; scripts build on it next, spec p3 Q2) | 01, 04 | [✅ Built](11-wasm-runtime.md) |
| 12 | kn-billing: plans, subscriptions, checkout and the customer portal, the Stripe webhook; a new repo on `kn-module`, a tenant module whose UI is declarative views, tested against `stripe-mock` | kn-billing, kn-dev | `billing.plans-checkout`, `billing.stripe-webhook` | 03–06, 08, 10 | [✅ Built](12-billing.md) |
| 13 | kn-billing entitlements and passes: the `entitlements` port (`provides`), passes and their expiry as a module schedule, plan limits as spec p2/06 count quotas per member, with limits from the entitlement rows billing writes (design call 6), never a hook on every create | kn-billing, kn-core, kn-protocol, kn-dev | `billing.entitlements-passes` | 07, 12 | [✅ Built](13-billing-entitlements.md): member quotas are spec p2/06 count quotas per owner, with limits from `user-entitlements` rows billing writes (D1) |
| 14 | Isolated module UI (security, kn-shell `src/boot/**`): a module installed by URL renders in a sandboxed iframe (an opaque origin, `sandbox="allow-scripts"`, a strict CSP), never same-origin; its components, pages and slot contributions reach the shell through a message bridge in `@kn/shell-api` that offers only what its consent grants, and the user's token never enters the frame; the platform operator registering a version is what makes it trusted | kn-shell, kn-sdk-web, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev | — (Q1) | 08 | [✅ Built](14-isolated-module-ui.md) |
| 15 | Gate run: `acceptance/gate/p4.yaml`, the Phase 4 suites on both topologies, twice; parity report v4; kn-billing, `stripe-mock` and the stub module in the gate stacks; `kn-conformance` against each module | kn-dev | — | all | [🟡 Spec reviewed](15-gate.md): the list, `env.sh`'s `kn-modules`, the runner's Phase 4 wiring, the module services and the conformance probes (built 2026-11-14) are built; the pin and the exit are not (spec 15 §10) |
| 16 | Retire module code UI (security, added 2026-11-27, Craig's decision): a module's UI is catalog views only. The manifest's `ui` and a package's `components` rows are refused; kn-files, kn-observability and kn-support move to views of generic catalog parts; spec 08's code parts and spec 14 are deleted. [✅ Built](16-retire-module-code-ui.md). |

Security slices (02, 03, 06, 08, 11, 14, 16) get the reviewer bot on the spec, and their code PRs touch
security paths (kn-core authz and module-host paths, kn-identity, kn-edge, kn-shell `src/boot/**`,
the sandbox). CLAUDE.md rule 10 gains the module host's paths (`core-modules`, `core-wasm`) in
slice 02's PR. Their PRs merge on green under the Phase 4 exception (Q2).

## Order and waves

The manifest (01) and the principals (02) start at once, with the sandbox (11) on its own lane;
install (03) needs both; everything an installed module does (04–06) needs install; the SDK (10)
needs the wire shapes of 04–06; billing (12, 13) needs the SDK and every capability it uses.

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 02, 11 (its WIT world and runtime need only 01's capability shape: start after 01's spec) | now |
| 2 | 03 (01, 02), 08 (01; its install step lands with 03) | as soon as its slices in brackets are built |
| 3 | 04 (03), 05 (03), 06 (03: its routes are an install's, spec 06 C5), 09 (03, 05, 08), 14 (08) | as above |
| 4 | 07 (04), 10 (04, 05, 06) | as above |
| 5 | 12 (03–06, 08, 10) | as above |
| 6 | 13 (07, 12) | as above |
| 7 | 15 | every other slice built |

The longest path is 01/02 → 03 → 04 → 10 → 12 → 13: start it first. A slice may start before its
wave when its spec can be written against the contracts of the slices it needs; it lands after
them.

## Definition of done (every slice)

Phase 3's (→ [`../p3/README.md`](../p3/README.md#definition-of-done-every-slice)) applies. Phase 4
adds:

- **Every module capability has a conformance case.** A capability the host can call has a
  `kn-conformance` check (from slice 10 on; earlier slices add theirs to its list in their spec)
  and an `acceptance/modules/` case through the stub module.
- **No module reaches core except through the protocol.** A tenant module never gets NATS,
  database or `KN_INTERNAL_TOKEN` access; its data goes through the public API as its service
  principal (ROADMAP → Data rule).
- **Black-box cases** go in `acceptance/modules/` with `forSlice('p4/NN')`. Phase 4 cases never go
  into a suite that the Phase 1–3 gates list with a fixed `cases:` count; a later-phase case still
  counts as listed there (spec p3 → Definition of done).

## Design calls made by this plan

The slice specs inherit these; an extractor who finds one wrong changes it in its spec with the
reason.

1. **A module is a manifest plus a metadata package.** Everything a module adds to a tenant
   (collections, fields, permissions, `flow-tools`, `job-types`, `event-types`, `credential-types`,
   `message-templates`, components, routes, views, slot assignments, settings) is package data
   applied by Phase 2's plan/apply engine with provenance `module:<id>@<version>` (ROADMAP → v2:
   defaults in the package, never fixed manifest data). The manifest holds only what the host must
   know before it calls the module: identity and version, where it runs (base URL or wasm
   component), each capability's wire shape and runtime, required ports, egress hosts, credential
   reads, the UI bundle's digest and the package's digest. An upgrade is a plan of the new package
   against provenance, so a tenant edit survives it (spec p2/31's merge).
2. **One fetch, pinned by digest.** A module version is fetched once by URL, through `kn-egress`
   (the SSRF guard), whether the platform operator registers it or a tenant admin installs it by
   URL (Q1). Its manifest, package and UI bundle are checked against their `sha256` and stored, and
   an install points at that stored version. Nothing is fetched again at call time, and every
   install of a version runs the same bytes. Versions the platform operator registers form the
   platform registry, which every tenant may install from. A version fetched by a tenant admin is
   that tenant's own. The distribution's modules are seeded registry rows, so `system_modules.rs`
   and its compiled list go; kn-core keeps the seed's manifests and package documents as data, since
   `migrate` writes them before any service runs (spec p4/01 B1).
3. **A call to a module carries two proofs and no stored secret.** Core's ES256 assertion proves
   the call is core's (the module checks it against core's module JWKS); a short-lived access token
   for the install's service principal lets the module call the public API inside that call or
   task. No module holds a long-lived credential for the platform, and a tenant module never uses
   NATS (ROADMAP → internal contract). `KN_INTERNAL_TOKEN` is accepted only by system modules
   (slice 07 moves every call into kn-notify off it; spec 07 C26).
4. **The principal's grants are the consent.** The service principal holds exactly the
   permissions the admin consented to, through the ordinary Cedar bundle (spec p2/04), so field
   security, owner scope and audit apply to module writes as to any user's. An upgrade that widens
   them asks again; until then the old grants hold.
5. **Capabilities run on the engines Phases 2 and 3 built.** Actions are `flow-tools` rows of kind
   `module`; schedules are `scheduled-jobs` rows of a module job type on the one job queue;
   subscriptions are work consumers on `KELTA_RECORDS` and `KELTA_EVENTS` whose dead letters `kn
   events dead` lists (spec [05](05-module-events.md) D1: core's two fan-out consumers read those
   streams and fill `KN_MODULE_DELIVERIES`, which the consumer of each install reads, so a replay
   reaches one install); an async action's completion is a flow signal (spec p3/08); a module's
   published event is an `event-types` entry. No module-only scheduler, retry loop or dead-letter
   table.
6. **A write hook that must answer before commit runs in wasm, never over HTTP.** A synchronous
   HTTP hook puts a remote module's latency and availability inside every write of every tenant it
   is installed in (ROADMAP → v2: "sync hooks should be `wasm`"). HTTP modules react after commit
   through events. Billing's before-create quota hook does its job through spec p2/06's quotas:
   member quotas whose limit for each owner comes from the `user-entitlements` row billing writes
   when that member's subscription or pass changes (slice 13, D1; amended by spec 13's PR).
7. **Module routes are edge routes the module owns.** Each declares a permission the edge checks,
   or is `public` (an inbound webhook, which the module verifies). Streaming passes through. A
   route under the module's prefix only; no legacy mounts (Guiding rule 1: no external path to
   keep). Spec [06](06-module-routes.md) builds it: routes are per install, served from the edge's
   tenant document, and core makes the module call (the one signer, spec 02), so the edge never
   connects to a module.
8. **Module UI is a pinned bundle served by the platform**, same-origin like the setup bundle
   (spec p2/09a), from a content-addressed blob store behind a port: a Postgres table first, kn-files'
   object storage when Phase 5 brings it. Same-origin UI is for registered versions only, whose
   code the platform operator vouches for. A module installed by URL renders in a sandboxed
   iframe (slice 14), because its code may be anyone's and same-origin code acts with the user's
   session.
9. **Admin screens are views** (spec p3 design call 8): the registry, the module list, the install
   and consent dialog and the module detail are seeded `ui-views` rows of catalog blocks.
10. **One sandbox.** `core-wasm` is the only place untrusted code runs in core: wasmtime with fuel,
    a memory cap and an epoch deadline, a component pinned by `sha256`, host functions limited to
    what its capability declares (no ambient network or file system). Module hooks and validators
    use it in Phase 4; tenant scripts (spec p3 Q2) use it right after, as the `script` tool.
11. **Conformance is the contract test.** `kn-conformance` checks a running module against the
    protocol; each module repo's CI runs it, and the gate runs it against kn-billing, kn-notify and
    the stub.

## Cut or merged

| Item (ROADMAP or inventory) | Done by | Why the job is still done |
|---|---|---|
| Plugins page and plugin extension points (`core.modules.ui-bundles`) | 08 | module components join the component catalog and are placed in views and slots (specs p2/09, p2/35) |
| v1's per-install `settings` object | 01, 04 | module `settingDefinitions[]` in the package, resolved values on every call (spec p1/04) |
| Module reconcile scheduler | 03, 04 | the install's state machine and a health job type |
| The breaker per pod | 04 | one health state per install that every replica reads |
| Module dead-letter table | 05 | `kn events dead`, the platform's one dead-letter command (spec p2/11) |
| Billing's `*` before-create quota hook | 13 | spec p2/06 count quotas per member (`member-quotas`), with limits from the `user-entitlements` rows billing writes (design call 6; spec 13 C5–C7) |
| Legacy mounts (`routes[].mount`) | — | dropped: no external path to keep (Guiding rule 1) |

## Not in Phase 4

v2 additions no module uses today (→ What production uses). Each is one slice when its first
module needs it; the seam that keeps it cheap is named.

| ROADMAP v2 item | First consumer | Seam kept |
|---|---|---|
| External event ingest (`ingest[]`) | `kn-alerting` (Phase 6) | 05's work consumer per install, fed by a mapped subject |
| Storage adapters (`storageAdapters[]`) | `kn-external-data` (Phase 6) | spec p1/07's storage-adapter dispatch |
| Realtime channels from modules (`channels[]`) | `kn-telehealth` (Phase 6) | spec p2/02's channel authorization |
| MCP exposure (`actions[].mcp`) | `kn-mcp` (Phase 5) | the action's `flow-tools` row and its schemas |
| Module field types (wasm) | no module today | 11's sandbox and the `field-types` catalog |
| A marketplace: listing, publishers, reviews | Phase 8 | 01's platform registry |

## Carried from earlier phases

| Deferred | Slice |
|---|---|
| Module `settingDefinitions[]`, resolved settings per call, per-install settings (spec p1/04 C21) | 01, 04 |
| `KN_INTERNAL_TOKEN` replaced by service-principal calls (spec p1/04; kn-sdk-rust `kn-service/src/internal.rs`) | 02, 07 |
| `modules.allowed-hosts`, event retry backoff, the reconcile job (spec p1/04) | 04, 05 |
| Module dead letter, `kn.config.tenant-modules.changed` (spec p1/05) | 03, 05 |
| `SERVICE` principals and their run-as binding (specs p1/06, p2/01, p2/25) | 02 |
| Module hooks on writes (spec p1/08) | 11 (design call 6) |
| The module host as the second route writer (spec p1/10) | 06 (per-install routes in the tenant document, not `edge_route` rows; spec 06 C8, C12) |
| `sdk.plugin-sdk` → `@kn/shell-api` (spec p1/11) | 08 |
| The platform module registry and `distribution.yaml` (spec p1/12) | 01 |
| Module permissions and quotas (specs p2/04, p2/06) | 03, 13 |
| kn-notify's package on v2; per-caller credentials (spec p2/07) | 07 |
| Module components, bundle locations, `registerComponent`, `@kn/shell-api` and `@kn/mfe-vite` leave kn-shell (specs p2/09, p2/09a, p2/35) | 08 |
| Module audit and `event-types` entries (spec p2/11) | 05 |
| Module job types; the job port's caller check (specs p3/01, p3/04) | 04 |
| Manifest-declared credential reads (spec p3/05) | 04 |
| Module awaited tasks (spec p3/08) | 04 |
| Module events as flow triggers (spec p3/09) | 05 |
| The `module` tool kind (spec p3 design call 4) | 04 |

Stale lines that name Phase 3 for module work (spec p1/10's second route writer, kn-sdk-rust
`kn-routes`' `Service` comment) are fixed by the slice that does the work.

## The gate

Slice 15 reuses the phase-generalized runner (specs p2/39, p3/16); nothing else about the gate
changes.

- **The gate list** `acceptance/gate/p4.yaml`, with `env: { KN_PHASE: "4" }`: every Phase 3 entry
  again, the new `acceptance/modules/` suite, and each slice's cases in other suites (which move
  their `cases:` counts then).
- **Later-phase cases by rule** (Craig, 2026-11-02): a case tagged `forSlice('p5/…')` or later is
  out of the Phase 4 gate.
- **The stacks**: kn-billing, `stripe-mock` and the stub module join both topologies through a
  Phase 4 overlay. kn-billing is a registered version; the stub module is installed by URL, so its
  UI runs isolated (slice 14); `kn-conformance` runs as gate probes against each module.
- **Exit**: both topologies pass twice in a row on one `distribution.yaml` hash and one kn-dev
  commit; `reports/p4-gate.json` and `reports/p4-parity.md` committed; tag `phase-4`; ROADMAP's
  Phase 4 status. After this gate the billing tenants can move (ROADMAP → Phase 7).

## Questions for Craig

Product calls only; each with a recommendation. Craig decided all three on 2026-11-11 (→ Decisions).

- **Q1. Who may install a module: only versions the platform operator registered, or any URL?**
  Today a tenant admin installs by URL with consent (3 requests in 30 days), and both modules in
  production were installed by the platform owner. Installing by URL means running unreviewed
  code's UI inside the shell with the user's session, so it needs iframe isolation and a review
  story first. *Recommendation:* in Phase 4 a tenant admin installs from the platform registry
  only; the platform operator registers a module version by URL. Install by URL, with iframe
  isolation, comes with the marketplace (Phase 8).
- **Q2. How do Phase 4 PRs merge?** Phase 3's auto-approval ends at the Phase 3 gate (CLAUDE.md
  rule 10). Phase 4 is the surface third-party code runs on: consent, service principals, signed
  calls, edge routing, the shell loader, the sandbox. *Recommendation:* you review the specs of the
  five security slices (02, 03, 06, 08, 11) before they are built, and their code PRs merge on
  green checks with the reviewer bot, as in Phase 3. Every other spec is approved as written. The
  alternative is rule 10 as written: you review every security PR.
- **Q3. The tenant-built module moves to v2 how?** One tenant module besides billing runs in
  production (2 installs, 2 actions). Kelta Next keeps no v1 compatibility (Guiding rule 1), so it
  must be rebuilt on v2 before its tenants move. *Recommendation:* its owner rebuilds it on
  `kn-module` after slice 10, as the first outside user of the SDK; Phase 4 does not port it.

## Decisions

Craig's answers on 2026-11-11. The slices above follow them.

- **Q1. A tenant admin may install any module by URL, with consent** (Craig chose "Any URL with
  consent" over the recommendation). The platform registry stays, for the distribution's modules
  and for versions the platform operator vouches for. Both paths share one fetch-and-pin step (design
  call 2). Untrusted code's UI never runs same-origin: slice 14 renders it in a sandboxed iframe.
- **Q2. Phase 4 is auto-approved** (Craig: "Auto-approve everything"). Until the Phase 4 gate,
  every Phase 4 spec is approved as written (`🟡 Spec reviewed` with this quote), and every Phase 4
  PR merges on green checks, security PRs included. Each PR body names the security paths it
  touches, CODEOWNERS stays, and security specs still get the reviewer bot. `allow_auto_merge` stays
  on for kn-identity and kn-edge until then. This is CLAUDE.md rule 10's Phase 4 exception.
- **Q3. The tenant-built module is rebuilt by its owner on `kn-module`** after slice 10, as the
  SDK's first outside user. Phase 4 does not port it.
