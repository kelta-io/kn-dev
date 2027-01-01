# Journey review 3: a module developer, from first line to production

Persona: a developer in another repository who ships a service (and wants a screen) to tenants. Read on main at
`5700f045f`. Nothing was built or run: "WORKS" means the code path was read, not exercised. Paths are relative to the repo root.

## (a) The answer

1. The **inside** of the module system is complete and careful: signed calls, a plan with consent, provenance, upgrade
   merge, breaker, dead letters, uninstall that keeps data. Keep it as it is.
2. The **joints around it** are not. An install, its version and its settings are in no config tree, so "config in git →
   other environments" stops at the first tenant that uses a module. Sandboxes have the same hole.
3. The **developer's own loop** is missing: no scaffold, no CLI command, no supported way to run a module on a laptop
   beside a platform. The only working setup is the repository's test-only overlay.
4. **Upgrades with real data** work for additive changes. For anything else the author must know rules nobody wrote down:
   one service process serves every installed version, and the only migration hook is a 10-second notice after the DDL.
5. **There is no module micro-frontend any more** (p4/16). Screens are views as data. That is a sound decision, but the
   README and ROADMAP still promise the old one, and no page tells a developer when a module is the right tool at all.

## (b) The journeys

### 1. Start

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Find the docs | `kn-module/README.md` is good (one-file example, config table, tests, conformance). The SDK's front page says "Planned: `kn-module`" and shows tag v0.11.1 | PARTLY | `kn-sdk-rust/crates/kn-module/README.md`; `kn-sdk-rust/README.md` under the crate table |
| Learn what a UI can be | The author guide for views is good. README and ROADMAP still say modules declare micro-frontends | PARTLY | `kn-sdk-web/docs/authoring/module-views.md`; `README.md:6-7, 23`; `ROADMAP.md:310, 482-499` against `specs/p4/16-retire-module-code-ui.md` |
| Scaffold | No command or template. Copy `kn-module-stub`, which holds one of every capability (too much for a first module) | MISSING | CLI command list `kn-cli/src/commands/`; `samples/` holds only config bundles |
| Get the SDK | Git tag on the mirror repository. Rust only | WORKS | p4/10 §5 Q1 |
| Use another language | Implement the protocol from OpenAPI. The conformance kit is language-neutral. No service SDK besides Rust | BY HAND | `kn-protocol/module/openapi.yaml`; p4/10 X4 |
| Write a small synchronous rule in JS | `@kn/extension` builds a wasm hook or validator; a wasm-only module needs no service | WORKS | p4/11; `kn-sdk-web/packages/extension` |
| Hello world on a local platform | See journey 2 | BY HAND | |

### 2. Local development loop

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Unit tests | `TestPlatform` signs real calls and injects faults | WORKS | `kn-module` `testing` feature |
| Conformance | `kn-conformance run` and `version`; reusable CI workflow | WORKS | `.github/workflows/module-conformance.yml` (runs on the organisation's private runner class, so an outside author needs their own copy) |
| Run the service beside a local platform | Core needs `https`, allows port 443 by default, and never calls loopback or link-local, allow-listed or not. The way through is a TLS proxy container, a test CA and an egress setting, as the test overlay does. That file says "TEST ONLY: no dev stack includes this file" | BY HAND | `core-modules/src/call.rs:351-393, 1168`; `setting-definitions.json:7578`; `compose/modules.yaml`; `acceptance/modules/support/module-fixture.mjs` |
| Sign calls at all | With `platform.public-base-url` unset: `503 MODULE_SIGNING_UNAVAILABLE` | PARTLY | `.claude/docs/stacks.md:143` |
| Change service code | Restart the service. No new version needed | WORKS | the version pins manifest and package, not the service |
| Change a page, field or setting | Bytes of a version are immutable (`409 MODULE_VERSION_EXISTS`), so each edit is: bump, pack, fetch, plan, consent | BY HAND | `core-modules/src/api.rs:420` |
| Script that loop | Install, upgrade and enable need a signed-in session; a token gets `403 MODULE_CONSENT_NEEDS_SESSION` | BY HAND | `core-modules/src/installs/api.rs:64-172`; `kelta approve` also needs a session |
| Design a page in the builder, bring it back | The package is JSON files. I found no export of a tenant's rows as package rows | BY HAND | searched `kn-module-pack`, `kn config`, kn-cli |
| Debug calls both ways | `traceparent` is passed on, calls are audited, dead letters can be replayed | WORKS | `kn-core/docs/modules.md` |

Searched for a local loop: "local dev", "local module", "tunnel", "hot reload", "dev mode" in p4 specs, kn-core docs,
both SDKs, `.claude/docs`, README and kn-cli docs. Nothing.

### 3. What a module may contain

| Need | Verdict | Evidence |
|---|---|---|
| Collections, fields, validation rules, permissions, credentials types, jobs, events, flow tools, reports, decision tables, calendars, templates, retention, lifecycles, pages, routes, slots, record actions, settings, HTTP routes, ports | WORKS | `moduleWrite` on the collection definitions; `core-modules/src/plan.rs:366-470` |
| Flows | PARTLY: allowed by data, refused by the spec text (gap 7) | `metadata/system/collections/flows.json:7`; p4/03 C7 |
| Menu entry | By design no: "menus stay the tenant's layout". A new module's page is not in the app menu until an admin adds it | p4/08 §9 |
| Global picklists, list views, approval processes, `apis`, connectors, metrics, profiles and object grants | MISSING: `PACKAGE_TYPE_NOT_ALLOWED` | same allowlist |
| Starter or reference data | BY HAND: the module writes it as its own principal after `installed`. Tenant bundles do have seed records | p4/03 C7; p2/36 |
| A new UI component, field type, realtime channel | By design no: propose a generic one | `module-views.md`; p4/README |

### 4. Config and code together

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Keep the tenant's config in git | Works until an item names a module's row (a flow step that calls its action, a view that shows its route) | PARTLY | flow tools are `x-kn-ref` to `flow-tools`, `onDelete: restrict` (`config-types.md:540`) |
| Promote that tree to an environment without the module | `422 REFERENCE_UNRESOLVED` with the two rows. It does not say "install module X" | PARTLY | `core-config/src/plan.rs:1488-1505`; `core-authz/src/config_plan.rs:380` |
| State "this config needs module X ≥ 1.4" | Not expressible. A bundle's `requires` has `platform` and `bundles`, no `modules` | MISSING | `core-config/src/bundle.rs:260-290`; p2/36 R2, R10 |
| Know the order | Module first, then config. Written nowhere a tenant reads | MISSING | `docs/config-repo.md` has no mention of modules |
| Keep edits to a module's own rows in git | An edited row is in the tree, an unedited one is not | WORKS | p2/08 tree membership |

### 5. Release

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Version and pack | Semver in the manifest; `kn-module-pack` writes a canonical package (two packers, Rust and Node, same name) | WORKS | `kn-module/src/bin/kn-module-pack.rs`; `mfe-vite` `pack-cli.ts` |
| Publish | Serve the version files over HTTPS; the platform copies and pins them by SHA-256 | WORKS | p4/01 |
| Publisher signature | None. A digest pin is optional. `module-signing.md` is about the platform's own call keys | Accept | p4/01 |
| Say which platform is needed | Only `protocolVersion: 2` and required ports. No platform range | MISSING | manifest v2 schema; bundles have `requires.platform` |
| First-party release | Image by the org workflow on a tag, then a pin in `distribution.yaml` | WORKS | `distribution.yaml:26-30`; p4/12 C29 |

### 6. Install per environment

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Fetch, plan, consent, apply | Good pages: blockers, access, egress, credentials, settings, then an explicit consent on one digest | WORKS | p4/09 C8-C10; `/setup/modules` |
| Repeat it in test, staging, production | By hand in each, per tenant. Nothing compares environments | BY HAND | `tenant-modules` is `readOnly`; p4/03 D6 calls promotion "a later slice" |
| Settings per environment | Held on the install, changed by PATCH or form; not in the tree or its environment overlay | BY HAND | p4/04; `tenant_module.settings` |
| Credentials per environment | Vault credential by name; a missing one is a plan warning | WORKS | p4/09 C9 |
| Try it in a sandbox | The copy is a config-tree apply. Nothing in it reads installs, so a parent whose config uses a module should fail with `REFERENCE_UNRESOLVED` | MISSING (LIKELY) | `sandbox_plan` → `plan_with` (`config_plan.rs:1708`); no mention in `specs/p6/03-sandboxes.md`, either `sandboxes.rs`, or `sandboxes_it.rs` |

### 7. Upgrade with real data

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Learn that a version exists | Only by opening the module page and pressing Upgrade. Nothing upgrades itself | PARTLY | `ModuleHeader.tsx:133, 210-283` |
| Merge with the tenant's edits | Unedited rows change, edited rows stay, deleted stay deleted, and the plan says which | WORKS | p4/03 C22-C26 |
| New permissions | Widening is listed and bounded by the admin who applies | WORKS | p4/03 D9 |
| Drop a field or collection that holds data | Left to the tenant, not deleted | WORKS | `core-modules/src/uninstall.rs:36-83` |
| Change a field's type | The engine drops the column and adds a new one. The plan labels that step "update"; it is also in the destructive list behind a checkbox, but with no count of values lost. The "holds data" check looks at delete steps only | PARTLY | `core-config/src/plan.rs:919-925`; `plan.rs:715-718` (`Replace` → `"update"`); `uninstall.rs:38` |
| Migrate data | One `upgraded` notice after the DDL committed: 10 s deadline, 8 attempts. No long-running step, no progress | PARTLY | `modules.notices.*`; p4/03 |
| Two versions at once | Each tenant has its own version, but one base URL serves all of them, and action, job and event calls do not carry the installed version. Two processes need two URLs, which widens consent | PARTLY | kn-module `call.rs`; `compose/modules.yaml` (`kn-alerting-previous`) |
| Canary | Upgrade one tenant first. Covers the package, not the service | PARTLY | as above |
| Failure | Install goes `failed`, its principal is suspended, calls stop, new schema stays. Retry by enable | WORKS | p4/03; `runbooks/modules.md` |
| Roll back | Downgrade is refused; publish a higher version with the old content | WORKS, not in the author's docs | p4/03 `MODULE_DOWNGRADE_NOT_ALLOWED` |
| Upgrade many tenants | One admin consent per tenant. No list of who runs what | BY HAND | no fleet route found in p4/01, p4/03, kn-cli |

### 8. Operate

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| See state and health | Status, breaker, last error in words, a check button, activity lists | WORKS | p4/09 C7, C11 |
| Recover | Replay or discard a dead letter in the UI; breaker probes and closes itself; the runbook is good | WORKS | p4/09 C16; `kn-core/docs/runbooks/modules.md` |
| Be told | `tenant-module.degraded` and `recovered` can start a flow; `tenant-module.failed` and a new dead letter cannot. No notification is seeded | PARTLY | `event-types.json` (`triggerable`); no seeded flow found |
| Watch from outside | `kn_module_*` metrics carry "no module or tenant label", so an alert cannot say which module fails | PARTLY | `kn-core/docs/modules.md:393` |
| The developer sees production problems | Own service logs and traces only. No view across tenants of version, failures or dead letters | MISSING | as above |
| Dead lifecycle notices | SQL on the queue table | BY HAND | `runbooks/modules.md:41-46` |

### 9. Uninstall

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Plan | Shows what goes and what stays, with reasons (adopted, edited, has data, in use) | WORKS | p4/03 C27-C28 |
| Data | Kept unless the admin asks for removal and allows destruction; record counts are shown | WORKS | `plan.rs` `records` |
| Identity | Principal retired, audit stays | WORKS | p4/02 |
| Config in git that used the module | Blocked as in use while it exists. Once gone, an older commit no longer applies (gap 1) | PARTLY | `MODULE_ROW_IN_USE` |

### 10. When to use what

No guide exists (searched "when to use", "choose between", "decision ladder" in docs, specs, both SDKs and kn-cli).
Proposed ladder; stop at the first line that does the job:

1. **Setting, field, validation rule or formula**: one record, no side effect.
2. **Flow**, with decision tables and subflows: steps, waiting, approvals, notifications.
3. **Script step in a flow** (being specified): reshaping data between steps. No network, no state.
4. **API operation or connector**: calling someone else's HTTP API. Connector when you need records, limits, retry, inbound.
5. **Wasm hook or validator**: must decide inside the save, on every write path. Ships as a module with no service.
6. **Module with a service**: own state, own protocol, long work, a secret algorithm, or the same feature sold to many tenants.

Two rules beside it: a tenant's own collections live in the tenant's config tree; a collection lives in the module only
if the module's code reads or writes it. Config reused by many tenants with no code is a **bundle**, not a module.

## (c) Gaps, ranked

Security path = touches `.github/security-paths.yaml` code (module host, authz, internal routes) and needs Craig's review.

**1. Installs, versions and module settings are outside git. SERIOUS. VERIFIED. Security path: yes.**
A tenant that uses a module cannot rebuild an environment from its repository. Spec p4/03 D6 deferred this on purpose.
- *First step, S:* add `modules: [{id, version}]` to the `requires` that bundles already have, and the same block to the
  config tree. The plan then answers "install module X 1.4 or newer" before it resolves references. Document the order
  (module, settings, credentials, config) in `docs/config-repo.md`.
- *Second step, M/L:* a `tenant-modules` tree type with version, digest and settings (settings use the environment
  overlay), applied under the person-approved digest of p2/31 R50, as D6 foresaw. Do this before the first tenant runs
  more than one environment. It becomes a BLOCKER on that day, not before.

**2. Service and installed version can differ, and nothing says so. SERIOUS. VERIFIED. S. Security path: yes (call claims).**
Deploying new service code hits every tenant still on the old version, and the handler cannot tell which it serves.
- Put the installed version in the signed call and expose it on `Call`. State the rule in the kn-module README: a service
  must serve every version still installed. The SDK already stores the version per install (`InstallState.module_version`),
  so exposing that is an even smaller start with no protocol change.

**3. No data migration story; a type change loses the column. SERIOUS. VERIFIED. S + M. Security path: yes (plan code).**
- *S:* in the module plan, show a replace as "replace, data lost" with a count, by extending `probes()` from delete steps
  to replace steps. Same probe, one more action.
- *S:* document expand → backfill → contract over two versions, with the backfill as a module job or task.
- *M, only if needed:* let `upgraded` answer with a module task, so a long backfill has progress and the install shows
  "upgrading". Module tasks already have heartbeats and expiry.

**4. No local loop. SERIOUS. VERIFIED. M. Security path: no, if done as an overlay.**
- Turn the test overlay into a documented developer overlay: same TLS proxy, same CA, proxying to a port on the host.
  Do not relax the loopback rule in core.
- Add `kelta module dev`: pack with a prerelease version, fetch, plan, show the consent once, apply, watch the files.
  It uses the developer's signed-in session, so the consent rule stays.

**5. Sandboxes ignore modules. SERIOUS. LIKELY (no test or code covers it; I did not run it). M. Security path: yes.**
- *S:* fail before the copy with the list of missing modules, using gap 1's `requires`.
- *M:* install the parent's versions during provisioning, disabled, with no credentials and no settings marked local.
  Enabling stays a person's act, so a sandbox never calls a live service by accident.

**6. Nobody is told when a module fails. SERIOUS. VERIFIED. S. Security path: seeds no, metric label yes (all of core-modules).**
- Make `tenant-module.failed` and "dead letter added" triggerable, and seed one notification to holders of `MANAGE_MODULES`.
- Add a `module` label to `kn_module_*`. Module ids are few; keep tenant out of it.
- An operator list "module, version, tenants, failed, degraded, dead letters" on the registry page serves both fleet
  upgrades and the developer's question "who still runs 1.3?". M, platform admins only.

**7. Packaged flows slipped past the rule that refused them. SERIOUS. Code VERIFIED, effect LIKELY. S. Security path: yes.**
p4/03 C7 and review point B2 refuse flows in packages because a flow runs with someone else's authority. p8/25 set
`moduleWrite: user` on `flows` for one seeded flow of kn-notify, for every module. A record-trigger flow needs no `runAs`
and runs as the record's writer. No consent contributor covers flows, so the admin sees a plan step, not a sentence.
- Either limit packaged flows to distribution modules, or add a consent entry ("this flow runs as the user who saves a
  record of X and calls Y"). Then correct C7.

**8. No scaffold, no CLI, stale entry pages. ROUGH. VERIFIED. S. Security path: only if it touches `kn-cli/src/http/`.**
- `kelta module new | pack | check | install | status`, mostly wrappers over the packer, the kit and existing routes.
  A minimal template: one collection, one action, one page.
- Fix `kn-sdk-rust/README.md`, `README.md:6-7, 23`, `ROADMAP.md:310, 482-499`, and remove the micro-frontend wording.
- Merge the two packers of the same name, or say which to use. With UI code gone, the Node one has little left to do.

**9. No platform range in the manifest. ROUGH. VERIFIED. S. Security path: yes (plan code).**
Reuse the bundle's `requires.platform` and its check. Today a too-new package fails on a row error that does not explain itself.

**10. Small packaging holes. ROUGH. VERIFIED. S each. Security path: no for the `moduleWrite` data, yes for core-modules code.**
- Allow global picklists and list views: plain data with the same merge as views.
- After an install, offer "Add its pages to the menu" on the module page. Keep menus the tenant's.
- Export selected tenant rows as package files, so a page built in the builder can go back to the repository.

**Accept and only document:**
- No publisher signature: the digest pin, the registry and consent cover it.
- No downgrade: a higher version with the old content is clearer.
- No service SDK in other languages until someone needs one; the protocol and kit are language-neutral.
- No module UI code. Say it plainly on the first page.
- Consent needs a person in production. Only the developer loop should be made short.
- Approval processes, profiles and grants stay out of packages: they carry authority.
- No seed data in packages: the module writes it as itself.

**Order I would build in:** 7 (small, security), 2, 3's first two steps, 1's first step, 6's first two steps, 8's doc
fixes, then 4, 5, and 1's second step.

## (d) What is complete: do not touch

- The plan, consent and apply cycle on one digest, including widening and blockers.
- Provenance: what the module owns, what the tenant changed, and the merge at upgrade.
- Uninstall that keeps data by default and explains each kept row.
- Signed calls, per-install principal, credential reads, egress consent.
- Breaker, retries, dead letters, replay, and the modules runbook.
- The module pages in setup. They follow the job (install, review, operate), not the tables: a good model for the rest.
- `TestPlatform`, the conformance kit and the full example in `kn-module-stub`.
- Views as the only module UI, and the guide for them.

## (e) What I did not look at

- I ran nothing: no stack, install, upgrade or sandbox. Gaps 5 and 7's effect need one test each.
- Out-of-tree module repositories (billing, alerting, support, campaigns): only their pins and specs here.
- The module protocol's cryptography, kn-identity's side of principals, and ports in depth.
- Registry and tier rules for who may offer a module to which tenant; billing for modules.
- Whether the plan page shows more for a type change than `ModulePlan.tsx` and the plan document suggest.
- The script step under design, connectors beyond p10/16's rules, and Apple rendering of module views.
