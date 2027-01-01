# 6. Configuration and modules: how they are defined, moved and extended

Read at `origin/main` 9f2b65e48. Paths are relative to the repo root; `core-x` means `kn-core/crates/core-x`.
Sizes are lines, non-test / test, from a counting script (`area6/loc6.py`). "Saved" figures are estimates; each says how it was made. Nothing was built or run.

## The short answer

- **The core idea is sound and mostly delivered.** A config type is one collection file. Schema, graph node, reference guards, history, events, CRUD, export, plan, apply, reset, CLI and MCP then come for free (`kn-core/docs/config-types.md`: "Adding one needs no code here"). There is one plan engine, one settings resolver and one config registry type.
- **The excess is at the edges:** contract text generated several times, one-off migration code for a product that is not in production, twin features added one phase apart (member/node quotas, web/email domains), the same audit hook written about ten times, and the same service wiring written four times.
- **One real product question:** the WASM record-hook and JavaScript-bundle route into the platform has no user except its own stub.

## Findings, ranked by value

| # | Finding | Verdict | Estimate | Effort | Risk | Security path | Confidence |
|---|---|---|---|---|---|---|---|
| 1 | Contract text generated or copied more than once | DELETE | −150k to −170k generated or copied lines, little hand-written code | S–M | low | no | VERIFIED |
| 2 | One-off migrate steps and 241 SQL migrations | DELETE / squash | −2.5k Rust with tests, about −10k SQL | M | med | yes, in part | VERIFIED sizes |
| 3 | WASM record hooks and JS bundles with no user | owner decision; park = DELETE | −4k to −8k, plus 2 × 1.35 MB binaries | M | med | yes | VERIFIED no in-tree user |
| 4 | Member/node quotas and user/node entitlements | MERGE | about −900 | M | med | partly | VERIFIED |
| 5 | Web domains and email domains | MERGE | −900 to −1,100 | M | med | yes | VERIFIED structure |
| 6 | Native module wiring ×4; kn-notify outside `kn-module` | EXTEND EXISTING | −700 to −900 | M | med | yes | VERIFIED wiring; kn-notify move LIKELY |
| 7 | Hand-written audit hooks per config type | EXTEND EXISTING | −600 to −800 | S–M | low | yes | VERIFIED on 5, LIKELY on the rest |
| 8 | Loaded-registry shell repeated | EXTEND EXISTING | about −500 | S | low | yes | VERIFIED on 3, LIKELY on the rest |
| 9 | `kn-notify.send` v1–v4 | MERGE | about −300 | S | low | yes | VERIFIED in tree |
| 10 | Two "person approves a digest" stores | MERGE, low priority | about −150 | S | med | yes | LIKELY |

### 1. Contract text generated or copied more than once — DELETE

| What | Evidence | Lines removed |
|---|---|---|
| The whole core package embedded as `examples` in its own schema | `kn-protocol/schemas/metadata/package.v1.schema.json` is 109,798 lines; 108,150 are `examples`; the schema itself is 1,624. Source: `core-model/src/schema.rs:28`. Rewritten in 230 commits | 108,150 |
| Snapshots of the config type schemas | `core-metadata/src/schema/snapshots/*.snap`, 68 files, 28,192 lines, the same content as `kn-protocol/schemas/config/types/*.json` (27,917; compared in full for `apis`). `kn-core/src/tests.rs:18` already checks the published files | ~28,000 |
| Byte-identical copies | By content hash, 19,026 duplicate lines. Largest: MCP view `catalog.json` 5,539 ×2 (`kn-protocol/ui/mcp-view`, `kn-sdk-web/packages/mcp-view/built`), `setup-compiled.json` 2,270 ×2 (kn-shell), `module-call-vectors.json` 1,564 ×3 | up to 19,000 |
| Projections of one operation list | `kn-protocol/generated/`: agent-operations 6,168, agent-surface 5,826, jsonapi-operations 8,948, tree-operations 5,819, app-surface 656 | 12,000–15,000 |
| Hand-written OpenAPI for generic collections | `kn-protocol/openapi/collections/llm-*.yaml`, ~1,442 lines. They say they project the generic record entry; no other system collection has one | ~1,400 |

- **Mechanism.** The collection files in `kn-core/metadata/system` win. The `examples` are read only by kn-protocol scripts (`agent-grant.mjs:48`, `component-catalog.test.mjs:29,49`, `jsonapi-lint.mjs:79,160`, and the config-export, formula-contract and notify-contract tests). Those scripts can read the collection files directly now that everything is one repository. Copies become symlinks, as the "No vendored copies" rule already asks. The five projections become one `operations.json` with a row per operation.
- **At risk.** An outside reader loses a worked example; keep one small one. Some copies may exist because an SDK is exported to a mirror: check each before linking it.
- **Basis.** Measured, except the projection figure, which assumes one merged file of about the size of the two largest.
- **Do not touch** the `$defs` embedded in config type schemas (19,410 of 27,917 lines). They make each published schema self-contained, on purpose.

### 2. One-off migrate steps and the SQL history — DELETE

- **Evidence.** Nothing is in production, yet `kn-core/src/migrate.rs:77-102` still runs steps that repair earlier development states: `retired_module_ui.rs` (1,095 / 477), `unknown_icons.rs` (212 / 185, which imports helpers from it), `org_tree.rs` (256), and small steps such as `remove_theme_appearance_step`, `remove_api_call_tier_seeds_step`, `retire_isolated_ui_step` and `warn_shell_connect_origins_step`. `core-metadata/src/provenance.rs` also carries a "legacy rule" branch. SQL: kn-core 193 files / 11,597 lines, kn-identity 28 / 1,491, kn-notify 16 / 542, kn-files 4 / 346.
- **Mechanism.** One baseline migration per service, plus the package loader. Delete the repair steps and their scan pins in `core-authz/src/field_access/scans.rs:154,529,1121`.
- **At risk.** Staging and every development database must be reset or re-baselined. **Only the owner can approve that.** I did not check each small step: some (`reserved_names_step`, `system_names_step`) may be standing checks and should then stay.
- **Basis.** Rust is file sizes. SQL assumes the baseline is about a quarter of today's text.
- Best done once, just before the first production tenant, not repeatedly.

### 3. WASM record hooks and JavaScript bundles — owner decision

- **Ways to extend the platform with code today:** (a) an HTTP module, (b) a WASM component for record hooks and validators, (c) a JavaScript bundle for the same hooks, (d) a WASM calculator. Connectors (p10/16) are configuration, not code.
- **Who uses them.** HTTP modules: four in tree (kn-files, kn-mcp, kn-notify, kn-observability) and four out of tree (`distribution.yaml`: kn-alerting, kn-billing, kn-campaigns, kn-support). Of the 8 in-tree manifests, none declares `hooks`, `validators`, `calculators` or `wasmComponents`. Spec p4/11 §1 says "No module uses wasm today"; the inventory row `core.scripts.scripts` is `later`, "0 scripts and 0 requests".
- **Size.**

| Part | Lines | Needed by something real? |
|---|---|---|
| `kn-core/src/extensions*` (hook runtime) | 1,896 / 965 | no |
| `core-modules/src/contributors/wasm*` | 573 / 221 | no |
| `kn-js-engine` + `core-wasm/src/js.rs` | 1,749 / 1,363 | no |
| `@kn/extension` (TypeScript) | 1,554 in all | no |
| `kn-js-engine.wasm`, committed twice | 1.35 MB each | no |
| `core-wasm` sandbox, `render.rs` (1,200) | rest of 5,434 | **yes**, document and form rendering |
| `calculate.rs`, `calculations/wasm_engine.rs` | 197 + not counted | calculation runs; no in-tree calculator |

- **Recommendation.** Keep the sandbox and rendering. Remove the JavaScript engine first: it is the least used and carries its own lock file and vendored binary. Remove record hooks too unless a module that needs them is planned.
- **At risk, plainly.** This removes a capability: a module could no longer run code inside a record's save transaction. Validation rules, derived fields, lifecycles and flows cover much of that as data, but not arbitrary code. The owner asked to keep capabilities, so this is the owner's call, not a refactor.
- `core-metadata/src/extensions.rs` (466) is **not** all removable: `WriteSession` also carries dry-run, ledger and roll-up state (`core-api/src/atomic.rs`, `core-metadata/src/derive.rs`).
- **Basis.** Lower figure is non-test Rust in the "no" rows; upper adds tests and TypeScript.

### 4. Member quotas and node quotas — MERGE

- **Evidence.** `core-metadata/src/quota/member.rs` (471) and `quota/node.rs` (776) with `quota/node/rules.rs` (435). The `member-quotas` and `node-quotas` collections share name, label, collection, where, entitlement, default, message and active; member adds `appliesTo`, node adds `meter` and `nodeTypes`. `user-entitlements` and `node-entitlements` are the same collection except for the lookup (`user` or `node`). Both run the same sequence: advisory lock, limit, used, `409 QUOTA_EXCEEDED`. The meter code (`quota/node/meters.rs`, 270) is already shared.
- **Mechanism.** The node version wins, because it is the superset. One `quotas` collection with `subject: member | node`, one `entitlements` collection with the same switch.
- **At risk.** Nothing functional. kn-billing provides `kn-billing.entitlements` and lives out of tree, so it must change in step.
- **Basis.** About 400 of `member.rs` and 300 of duplicated node rules, plus two collection files and their schemas.
- **Keep apart:** tenant quotas. They are settings whose limit comes from the tenant's tier and is set by the operator.

### 5. Web domains and email domains — MERGE the shared half

- **Evidence.** `kn-core/src/domains*` (1,913 / 343) and `kn-core/src/email_domains*` (1,548 / 30). Same store functions (get, page, throttle, checked, activate, lapse, record_check), same hook set, same check API, and twin `*-checks` log collections with identical fields. The DNS proof, clock and settings are already shared.
- **Recorded reason to keep apart.** `email_domains.rs` header: an email domain is unique per tenant; a web host is unique across the platform and has certificates. That justifies different uniqueness and takeover rules. It does not justify a second store, hook set, API and log.
- **Mechanism.** One verified-name store, check API and check log with `purpose: web | email`. Certificates, platform-wide holding and takeover stay web-only; sign-in method stays email-only.
- **At risk.** The tenant/platform transaction boundary. An email path must never gain the platform transaction the web path uses.
- **Basis.** About 65% of the smaller side.

### 6. Native module wiring — EXTEND `kn-module`

- **Evidence.** `kn-files/.../wiring.rs` (719), `kn-mcp/.../wiring.rs` (608), `kn-observability/.../wiring.rs` (457) and `kn-notify/.../wiring.rs` (264) each build the same `config_task`: the `module-signing-keys` handler, the broadcast timings from `events.broadcast.*`, the backstop, subscribe, `with_backstop`. Three define the same `Slot(Arc<OnceLock<(Module, Router)>>)` and `module_task` (kn-files `:111,:643`; kn-mcp `:55,:493`; kn-observability `:72,:394`).
- kn-notify does not use `kn-module`. Its `module_calls.rs` (250) is a second verifier shell over the same `kn_jose::CallVerifier` and `JwksCache` that `kn-module/src/{module,verify,jwks}.rs` wraps.
- **Mechanism.** A `native` part of `kn-module` owns the slot, the key handler, the config task and the module task; each service passes its extra handlers. Then move kn-notify onto it.
- **At risk.** kn-notify refuses a bad call from its headers, before reading the body, and answers a platform-scope credential test. `kn-module` has both steps (`routes.rs:262`, `installs.rs:394-397`), but I did not compare their answers case by case.
- **Basis.** About 200 lines in each of three services and 250 in kn-notify, less about 200 added.

### 7. Audit hooks — EXTEND the collection definition

- **Evidence.** `core-metadata/src/seal.rs:608-672` and `lifecycles.rs:1698-1762` are the same code with a different event name, target and attribute list. The pattern repeats in `egress_hosts.rs:176-250`, `llm.rs:789-845` and `connectors.rs:515-600`. The binding list shows about six more by name (erasure, field definitions, org assignments, node domains).
- **Mechanism.** `audit: {event, target, attributes, details}` on the collection file and one generic hook, bound the way the generic `reference-guard` already is for all 68 types.
- **At risk.** Events that depend on a transition (a connector's enable or mode change) need a hand-written hook still. Event names and details must not change.
- **Basis.** About 75 lines × 10–11 sites, less about 120.

### 8. Loaded registries — EXTEND `kn-nats`

`ConfigRegistry<T>` (`kn-nats/src/config.rs:387-640`) is already the one generic cache, and rule 3 holds. But `kn-identity` wraps it three times in the same shell (`registry.rs`, `hosts.rs`, `connected_apps/registry.rs`): a `OnceCell`, an init lock, and load / is_loaded / apply, 70–90 lines each. About six more sites show the same pattern in search results only. Add one `LoadedRegistry` beside it.
**Count:** about 16 `ConfigRegistry::new` sites and about 45 non-test subscriptions, all through one dispatcher.

### 9. `kn-notify.send` versions — MERGE

`kn-protocol/schemas/ports/kn-notify.send.v1..v4` (443 lines) are each a superset of the last. kn-notify provides v4; kn-identity calls v1. Publish one version before production. The four out-of-tree modules call this port, and I could not see which version: check them first. Keep the versioning mechanism itself.

### 10. Config approvals and operation plans — MERGE, low priority

`config_plan_approval` (`core-authz/src/config_plan.rs:3117-3213`, consent at `:2059-2140`) and `operation_plan` (`kn-core/src/operation_plans`, 2,324 / 456) both record that a person accepted a digest, and an operation plan can already name a config plan as its `basis` (`api.rs:140-169`). The catch: an operation plan is drafted by a delegated agent, while a config approval also lets a person approve for a CI token (p5/15 C10). Folding them needs operation plans to accept that case. Worth doing only if that code is open anyway.

## The config types

120 system collections in the package: 54 writable config, 10 read-only config, 26 read-only log, 9 writable log, 21 data. 68 have a published config type schema. All 68 get the generic treatment. Bespoke code is almost entirely hooks: 201 validators, 150 delete guards, 56 effects, 21 access, 21 normalize, 20 defaults, 34 other. Of those, 68 validators and 68 delete guards are the one generic `reference-guard`.

Source: `kn-core/src/snapshots/kn_core__wiring__tests__bindings.snap`. Counts exclude the generic guard.

| Bespoke hooks | Types |
|---|---|
| 46 | fields |
| 23 | collections |
| 15–17 | users, org-nodes |
| 7–9 | profiles, credentials, profile-system-permissions, org-assignments |
| 6 | seal-rules, lifecycles, bulk-jobs, org-node-email-domains, profile-object-permissions |
| 5 | global-picklists, ui-routes, connected-apps, field-definition-sets, field-definitions, flow-runs, flows, org-node-domains, profile-field-permissions, setting-values, tenants, ui-views |
| 4 | auth-methods, oidc-providers, calendars, validation-rules, ui-menus, connectors, retention-policies, erasure-rules, erasure-requests, legal-holds, llm-models, org-assignment-nodes, report-shares, scheduled-jobs |
| 2–3 | 25 types, among them reports, apis, decision-tables, metrics, member-quotas, node-quotas, llm-prompts, list-views |
| 1 | 15 types, among them document-templates, form-templates, message-templates, ui-themes, ui-view-templates, report-folders |

The cost sits in `fields`, `collections` and identity, where the rules are real. Templates, themes and folders are already nearly pure data.

## Movement formats: what really exists

| | Count | Detail |
|---|---|---|
| Planners | 1, plus the loader | `core_config::plan::compute` serves tree, items, bundle, git, sandbox copy and module packages (`core-authz/src/config_plan.rs`, `package_apply.rs`) |
| Archive formats | 2 families | The config tree (a bundle is a tree plus `bundle.json` and `seed/`); the metadata package (`package.v1`), used by core and by modules |
| Digests | several, by purpose | tree manifest seal, plan digest, module plan digest (`kn-module-plan`), package hash |
| Approval stores | 2 | finding 10 |

The "one format, one engine" rule holds for the engine and nearly holds for the format. I found no second planner to delete.

## Keep apart

- **The core loader and the plan engine.** `core-metadata/src/loader.rs` (1,673) installs the core package for every tenant at `migrate`, with no user, no consent and platform content. The engine assumes a caller with permissions.
- **`kn config` (Rust) and `kelta config` (TypeScript).** Spec p5/20 D1 refused a second codec; they split whole trees from single items.
- **Settings and bootstrap config.** Bootstrap holds only what is needed before settings can be read (p1/04 Q14). One resolver covers user, profile, node, tenant, tier, platform and default. Feature flags are not a separate system.
- **Tenant, sandbox, org node, customer.** A sandbox is a child tenant, so its isolation is the tenant boundary (p6/03). An org node is a subtree inside one tenant. A customer is an org node plus sign-in. These are layers, not duplicates.
- **Connectors and modules.** A connector is configuration for calling a vendor; a module is a running service.
- **`kn-conformance` and `kn-module-stub`** (4,785 and 869). They prove the module protocol for eight real modules. If finding 3 goes ahead, `kn-conformance/src/wasm.rs` (689) mostly goes too.

**Worth a look, not a finding:** there are 698 setting definitions. All are named in code, so none is dead, but 323 are platform-only and 33 are `wasm.*` limits. Many look like constants nobody will tune.

## Not looked at

- Out-of-tree module repositories, including which port versions they call.
- The editors for config types in kn-shell, and `kn-migrate-from-kelta` beyond its size.
- View templates (p8/33), data-only import (p7/03) and provider console (p9/13) beyond a skim; no finding rests on them.
- Git push and drift code line by line; only that it reuses `core-config-tree`.
- `ui/conformance` (about 399k lines of expected render output) and `reports/` (about 284k): counted, not judged.
- Whether `calculations/wasm_engine.rs` shares code with the hook runtime in finding 3.
