# acceptance/modules/ — Kelta Next module host, black-box

Playwright specs for Phase 4 (Module host v2 + SDKs, [`specs/p4/README.md`](../../specs/p4/README.md)):
module manifests and versions, the platform registry, install and consent, invocation, events,
module routes, the retirement of module code UI and the wasm sandbox. Kelta Next only. Every case is declared with
`forSlice('p4/NN')` (`support/slices.ts`, a re-export of `../support/slices.ts`), so it is tagged `@p4-NN`
and skips until the stack under test has built that slice.

**Status (2026-11-12):** the module fixture and the cases of the specified slices, which skip
until each is built. Slice p4/01's 47 ([`specs/p4/01-manifest-registry.md`](../../specs/p4/01-manifest-registry.md),
§6): `tests/module-versions.spec.ts` (a tenant admin's fetch by URL) and
`tests/platform-registry.spec.ts` (the platform registry). p4/01 is built, and its 47 passed on a
local all-in-one Phase 4 test stack (`KN_PHASE=4 KN_SLICES=p4/01`). Slice p4/02's 16
(`tests/service-principals.spec.ts`): p4/02 is built. Its 7 that need no install passed on a local
all-in-one Phase 4 test stack (`KN_PHASE=4 KN_SLICES=p4/02`), and all 16 passed in p4/03's run
(below). Slice p4/03's 37 ([`specs/p4/03-install-consent.md`](../../specs/p4/03-install-consent.md), §6):
`tests/install-consent.spec.ts` (the plan, consent and apply; lifecycle notices; enable, disable,
upgrade and uninstall). p4/03 is built, and its 37 passed with p4/01's 47 and p4/02's 16 on a local
all-in-one Phase 4 test stack (spec p4/03 B12: `env.sh` unsets `KN_SLICES`, so the run lists these
four files). Slice p4/06's 24 ([`specs/p4/06-module-routes.md`](../../specs/p4/06-module-routes.md),
§6): `tests/module-routes.spec.ts` (module routes through the edge), below. Slice p4/11's 19, below. Slice p4/08's cases went with module code UI (spec p4/16 C21). Slice p4/04's 29 ([`specs/p4/04-invocation.md`](../../specs/p4/04-invocation.md), §6):
`tests/invocation.spec.ts` (module actions in flows, async tasks, module jobs, settings, credential
reads and health), below. Slice p4/05's 23 ([`specs/p4/05-module-events.md`](../../specs/p4/05-module-events.md), §6):
`tests/module-events.spec.ts` (subscriptions, deliveries, dead letters and published events), below. Slice p4/07's 25 ([`specs/p4/07-ports-notify.md`](../../specs/p4/07-ports-notify.md), §6):
`tests/ports.spec.ts` (ports in the manifest and the plan, the broker, kn-notify on module v2), below. Slice p4/09's 26 ([`specs/p4/09-modules-pages.md`](../../specs/p4/09-modules-pages.md), §6):
`tests/modules-pages.spec.ts` (the seeded modules pages and the registry pages, and 18 browser cases), below. Slice p4/10's 15 ([`specs/p4/10-module-sdk.md`](../../specs/p4/10-module-sdk.md), §6):
`tests/module-sdk.spec.ts` (the conformance stub on `kn-module`, installed by URL), below. Slice p4/14's cases went with it too. Slice p4/16's 14 ([`specs/p4/16-retire-module-ui.md`](../../specs/p4/16-retire-module-code-ui.md), §6):
`tests/no-ui-code.spec.ts` (no door takes a `ui` member or a `components` file, nothing serves module code, and kn-files', kn-observability's and the generic HTML part's pages in the browser), below; they typecheck and list and have not run. Slice p4/12's 28 ([`specs/p4/12-billing.md`](../../specs/p4/12-billing.md), §6):
`tests/billing.spec.ts` (kn-billing against `stripe-mock`: checkout, the portal, the Stripe webhook, its
pages; and the module-route redirect answer), below. Slice p4/13's 26 ([`specs/p4/13-billing-entitlements.md`](../../specs/p4/13-billing-entitlements.md), §6):
`tests/entitlements.spec.ts` (core's `user-entitlements` and member quotas with a fixture writer; kn-billing's
passes, entitlements, maintenance job and `kn-billing.entitlements` port), below; written with the spec, not yet run. The other slice
extractors add theirs to `tests/`. Earlier phases' gates leave these
cases out by rule. The Phase 4 gate list `acceptance/gate/p4.yaml` runs the whole suite as
`kn-modules` (spec [p4/15](../../specs/p4/15-gate.md) C1, C2): the runner image installs it, `env.sh`
maps its variables, and the runner container is `module-fixture` on the stack's network. A slice
that adds or removes a case moves that entry's `cases:` count in the same PR.

p4/11's 19 cases (`tests/wasm-runtime.spec.ts`, spec [p4/11](../../specs/p4/11-wasm-runtime.md)) are
a module's wasm hook and validator in a write, their limits, and the install refusals of code.
The slice is built (kn-core#243) and the stub builds are vendored in
[`fixtures/wasm/`](fixtures/wasm/README.md). The cases have not run yet: they need a stack on a
kn-core release that holds kn-core#243 (spec p4/11 §10 → Left). Besides p4/11 they need slices
p4/01, p4/02 and p4/03, because each case fetches the stub module by URL and installs it
([`support/wasm.ts`](support/wasm.ts): the fetch is p4/01's route; its install helpers wrap spec
p4/03's, in [`support/installs.ts`](support/installs.ts)).

## Environment

As [`support/api.ts`](support/api.ts) documents: `API_BASE_URL` and `API_TOKEN` (a tenant A admin
without the platform-admin grant), optionally `MEMBER_TOKEN`, `TENANT_B_BASE_URL` with
`TENANT_B_TOKEN`, `PLATFORM_BASE_URL` with `PLATFORM_TOKEN` (a platform admin's session),
`CORS_ORIGIN` (slice p4/06's preflight case), and `KN_PHASE` / `KN_SLICES` (`support/slices.ts`). The module fixture reads `MODULE_FIXTURE_ORIGIN`,
`MODULE_FIXTURE_PORT` and `MODULE_FIXTURE_BIND` (below).

Slice p4/02's cases (`tests/service-principals.spec.ts`) also read, optionally, `MODULE_ISSUER` (the
platform's module issuer, `{platform.public-base-url}/api/modules`; default `API_BASE_URL`'s origin
plus `/api/modules`, [`support/module-call.ts`](support/module-call.ts)) and `OIDC_ISSUER` (tenant
A's issuer, `{issuer base}/{tenant A slug}`, as `acceptance/platform/identity-first-access.sh`
prints it; the public token endpoint, discovery and userinfo checks skip without it,
[`support/principals.ts`](support/principals.ts)).

Slice p4/08's browser cases (`(browser)` in their titles) read `UI_BASE_URL`, `UI_TENANT_SLUG`,
`UI_USERNAME` and `UI_PASSWORD` (tenant A's admin, the `API_TOKEN` user), and optionally
`UI_MEMBER_USERNAME` with `UI_MEMBER_PASSWORD` (the `MEMBER_TOKEN` user) and `UI_SECURE_ORIGINS`, as
[`support/browser.ts`](support/browser.ts) documents. They skip without the first four. Slice p4/09's
registry case also reads `UI_PLATFORM_TENANT_SLUG`, `UI_PLATFORM_USERNAME` and `UI_PLATFORM_PASSWORD`
(a platform admin, the `PLATFORM_TOKEN` user) and skips without them.

## Signed calls (slice p4/02)

- [`support/module-call.ts`](support/module-call.ts) is a reference verifier of a module call: the
  checks M1–M12 of spec p4/02 → Module verification, in order, each failure named by its check. The
  cases verify every call the module fixture received with it, and check a tampered or expired copy
  one check at a time. `replay` sends a received call to the fixture again.
- [`support/installs.ts`](support/installs.ts) is spec p4/03's install API: plan, apply, the
  install's state and the lifecycle notices a module space received. `installFixtureModule` installs
  the fixture module by URL with its base URL at a case's space and waits until it is active;
  `setInstallEnabled` and `uninstallModule` enable, disable and remove it. The cases that need them
  skip until p4/03 is built. `verifyingModule` is the module itself: it answers `401` to a call that
  fails a check.
- [`support/principals.ts`](support/principals.ts): the signing-key routes, scratch collections,
  the principal token as a client, and a realtime handshake probe.

**Run secrets (spec p3/16 C2).** Every secret a case mints or reads back is registered with the gate
run's secret inventory through [`support/run-secrets.ts`](support/run-secrets.ts), as in
`acceptance/automation/`: every bearer token a client sends (`call` in `support/api.ts`) already is.

## Install and consent (slice p4/03)

`tests/install-consent.spec.ts` serves each module version from a fresh fixture space and fetches it
by URL. A module with a base URL is a space of its own whose `lifecycle` path answers the stack's
notices (`noticesOf(space)` reads what it received, `awaitNotice` waits for one). Package files are
`records/<type>.json` config items (spec p4/03 C6). Two cases need optional clients: the registry
withdrawal case needs `PLATFORM_*`, and the isolation case needs `TENANT_B_*`. Four cases hide a
scratch field from the System Administrator profile for the case's length (spec p4/03 C9) and remove
the grant afterwards. A permission a case's module defines is named in that module's namespace
(`ACC_<HEX>__…`, spec p4/03 C7). The install and apply lists are generic record reads, so they filter
with `filter[moduleId][eq]`.

## Module routes (slice p4/06)

`tests/module-routes.spec.ts` installs a fixture module whose package holds a `module-routes.json`
([`support/routes.ts`](support/routes.ts): `routesFile`, `installRoutesModule`). A route call reaches
the module at `{base URL}/routes{rest}` (spec p4/06 C14), so a case serves `routes/…` in its install's
space and reads what arrived with `routeCallsOf(space)`; every received call is verified with
`support/module-call.ts` (M1–M12) and its `route` claim checked. `routeCall` sends one request to
`{API_BASE_URL}/modules/<moduleId>{rest}` through the edge and follows no redirect; `readStream`
reads an `sse` route chunk by chunk with each chunk's arrival time; `openRouteSocket` opens a `ws`
route as a browser does, the access token as the `kn.bearer.` subprotocol entry (spec p2/02 E2).
The module fixture answers WebSocket handshakes on the paths a case gives `serveSocket` and echoes
messages. The permission case needs `MEMBER_TOKEN`, the isolation case `TENANT_B_*`, and the preflight
case `CORS_ORIGIN` (an origin the stack's CORS settings allow for tenant A, as `acceptance/edge/`).
`errorMetaOf` reads an error's `meta` (`reason`).

## No module UI code (slice p4/16)

`tests/no-ui-code.spec.ts` ([`support/no-ui.ts`](support/no-ui.ts)) checks spec p4/16's doors with
fixture versions whose manifest adds a `ui` member (`publishModule`'s `manifest` option: no version
serves UI code any more) or whose package holds `records/components.json`. The retired-version case
needs `RETIRED_MODULE_VERSION_ID`, the stored UUID of a version of tenant A with a `ui` member from before the
slice, and skips without it; on the gate, `acceptance/gate/fixtures.sh` stores one (step 12) and
`./env.sh kn-modules` passes its id. The old isolated host is `ISOLATED_UI_HOST` (default
`module-ui.localhost`), sent as the `Host` of a request to `API_BASE_URL`'s address and compared with
an unknown host's answer. The browser cases read the view runtime's test ids (`view-node-<id>` plus
the part's own): kn-files' attachments view as a `detail.tab` slot of a fresh collection (the reader
case also needs `UI_MEMBER_*` and `MEMBER_TOKEN`, one user, with a read grant from spec p2/14's
helper), kn-observability's packaged pages, and tenant views of `kn.data-table` over a fixture
module's route and of `kn.html-document`.

## Phase 10 fixtures

`atomic-dry-run-hook.spec.ts` installs its own hook through the module fixture. A native local
stack can use `MODULE_FIXTURE_ORIGIN=https://localhost:<port>` with the core's localhost test CA
and an exact localhost egress allow entry for that port.

`calculation-upgrade.spec.ts` requires the disposable fixture described in
[automation](../automation/README.md). Set `CALC_ACCEPTANCE_MODULE_ID` to the installed module
at version 1.0.0 and `CALC_ACCEPTANCE_COMPONENT_PATH` to the component file it serves. The
calculator capability must be named `statement`. The test upgrades that install to 2.0.0,
then replays a run made with version 1.0.0. Start with a fresh fixture for each run.

## The module fixture

[`support/module-fixture.mjs`](support/module-fixture.mjs) is a small HTTPS server in the Playwright
worker's own process. It serves the files of the module versions the cases make (a manifest, a
package, a wasm component, any file) at URLs the stack fetches, and records every
request it receives, so a case can check what the stack sent and how often. Slices p4/01, p4/02,
p4/03, p4/06 and p4/11 share it; no case reaches the internet.

- **Use it** through the worker fixture `moduleFixture` of [`support/test.ts`](support/test.ts): a
  case takes `moduleFixture.space('<label>')`, a path prefix no other case or run uses, and serves
  files (`FixtureResponse`) or handlers below it. A response can also carry a fault: a status, a
  content type (or none), a redirect, a delay, a trickled body, a body of any size that is never
  held in memory, a missing `Content-Length`. `serveSocket` accepts a WebSocket handshake on a path
  (with the subprotocol a case picks, or a refusal) and echoes each message, ping and close. Every
  other path answers `404`. Types:
  [`support/module-fixture.d.mts`](support/module-fixture.d.mts).
- **The proxy** (spec p4/10 C35). `proxy(prefix, upstream)` forwards every request whose raw path is
  the fixed `prefix` or below it to a plain-HTTP `upstream` (`http://<host>:<port>`) and returns the
  prefix's URL. It sends the method, the raw path below the prefix and the raw query exactly as
  received (never parsed, so a signed call's `htu` still matches), the headers and the body unchanged
  and streamed with no size cap, streams the answer back unchanged, and tunnels WebSocket upgrades.
  It records nothing: a proxied request never reaches `requests()`, so no token or assertion is kept.
- **TLS.** The fixture serves the committed test-only leaf for the one host `module-fixture`
  (`support/certs/`). Its CA's name constraint permits only that name, and its private key was
  discarded when [`support/gen-certs.sh`](support/gen-certs.sh) made it, as for the GitHub stand-in.
  `kn-egress` fetches over `https` only (spec p3/05 C18).
- **Where it listens.** `MODULE_FIXTURE_ORIGIN` (default `https://module-fixture:8443`) is the origin
  the stack fetches from; the host must be `module-fixture`. The fixture listens on
  `MODULE_FIXTURE_BIND` (default `0.0.0.0`) and `MODULE_FIXTURE_PORT` (default: the origin's port).
  One worker (`playwright.config.ts`), so one listener.
- **How the stack reaches it** (spec p4/01 → Test stacks): the Phase 4 test overlays make the stack's
  outbound TLS trust the fixture's CA (`KN_TLS_EXTRA_CA_FILE`, a CA bundle with the GitHub stand-in's)
  and resolve `module-fixture`, locally to this machine (`extra_hosts: module-fixture:host-gateway`)
  and in the gate to the runner container (its network alias on the stack's network). The fixture's
  address is private, so `acceptance/gate/fixtures.sh` and `scripts/stack-origin.sh` with
  `KN_PHASE=4` add `module-fixture:8443` to the platform setting `net.egress.allowed-hosts` (spec
  p3/05 C22), as they add the GitHub stand-in. Slice p4/01 built this wiring.
- **A host firewall in the way** (local runs only). `host-gateway` sends the stack's fetch to this
  machine's Docker bridge address. A firewall that drops incoming traffic from the bridge networks
  (ufw's `deny (incoming)` default without a rule for 8443) makes every fetch `502
  MODULE_FETCH_FAILED` `TIMEOUT`. Run the fixture on a port the firewall allows
  (`MODULE_FIXTURE_PORT`; the origin keeps 8443). In a local compose override, reset `extra_hosts`
  on core's service (`!reset []`). Then run a TCP forwarder on the stack's network with the network
  alias `module-fixture`, from 8443 to that port on the bridge address. The gate needs neither: the
  fixture is on the stack's network there.

[`support/modules.ts`](support/modules.ts) builds on it. `publishModule(moduleFixture, options)`
serves one module version in a fresh space: `kn-module.json` and the package document
`kn-package.json`, every digest correct. Its options change one
file's answer or the manifest, so a case can make one fault at a time.

The fixture's own checks run without a stack: `npm run test:helpers` (the acceptance workflow runs
it).

## Run it

```bash
cd acceptance/modules && npm ci
npm run typecheck                    # tsc --noEmit, as the acceptance workflow runs it
npm run test:helpers                 # the module fixture's own checks, no stack
npx playwright test --list           # the cases and their tags
npx playwright test                  # against a Phase 4 test stack, with the variables above
```

The module services run beside a Phase 4 test stack from `compose/modules.yaml`
([`.claude/docs/stacks.md`](../../.claude/docs/stacks.md) → The module services): add
`--profile modules` to the stack's `up` for `stripe-mock`, kn-billing (`KN_BILLING_URL`
`http://localhost:${KN_DEV_BILLING_PORT:-8091}`) and the conformance stub (`CONFORMANCE_STUB_URL`
`http://localhost:${KN_DEV_STUB_PORT:-8092}`). A split stack sets
`KN_DEV_MODULES_PLATFORM_ORIGIN=http://app.localhost:8080` and `KN_DEV_MODULES_EDGE_URL=http://kn-edge:8080`
first. In the gate both run by digest and `acceptance/gate/env.sh kn-modules` sets both URLs.

## Conformance (spec p4/15 C7)

`conformance.sh` runs kn-sdk-rust's conformance kit (`kn-conformance`) against each module target
and prints one `PASS` line per check that passes as its target expects. The kit plays the platform:
it signs every call with keys it makes for that run. So each target is a module started to trust
the kit (compose profile `conformance`), never one the stack installed. Each target is one
`docker compose run --rm --use-aliases kn-conformance run …` (profile `kit`), on the stack's
network as `kn-conformance`, with the module's input fixtures on stdin.

| Target | Module | Inputs | Expected (`conformance/<target>.json`) |
|---|---|---|---|
| `conformance-stub` | `kn-module-stub-conformance`, main version | `conformance/inputs/conformance-stub.json` (kn-sdk-rust's `crates/kn-module-stub/kn-conformance.json`) | 56 pass; `version.wasm-components` skips |
| `conformance-stub-wasm` | the same stub's wasm-only version (`/wasm/kn-module.json`) | none | 5 pass; every call check and the version checks of what it lacks skip |
| `kn-billing` | `kn-billing-conformance` | `conformance/inputs/kn-billing.json` (kn-billing's own `kn-conformance.json`) | 50 pass; the wasm, action, SSE and WebSocket checks skip |
| `kn-alerting` (`TARGETS=kn-alerting`) | `kn-alerting-conformance` | `conformance/inputs/kn-alerting.json` (kn-alerting's own `kn-conformance.json` at `v0.4.0`) | 45 pass, 22 skip: the wasm, action, event, port, connector, raw-body, principal-token (a route that declares `principal`), SSE and WebSocket checks |
| `kn-support` (`TARGETS=kn-support`) | `kn-support-conformance` | `conformance/inputs/kn-support.json` (kn-support's own `kn-conformance.json` at `v0.4.1`) | 42 pass, 22 skip; `kitArgs` deselects three more (below) |
| `kn-campaigns` (`TARGETS=kn-campaigns`) | `kn-campaigns-conformance` | `conformance/inputs/kn-campaigns.json` (kn-campaigns' own `kn-conformance.json` at `v0.1.1`) | 41 pass, 16 skip: the module-routes, wasm, async, event, port and http route checks |

A declared skip prints an `INFO` line, which is no case. Anything else fails: a check that fails
or errors, an unknown status, a skip the file does not declare, a declared skip that ran, an
expected check the kit did not report, or one the file does not list. The gate list's count is the
sum of the targets' passes (111). Before the first target, every secret string of the input
fixtures is registered in the run's secret inventory (`REGISTER_SECRET`), so a leak of one in a log
fails the run. A kit, stub or kn-billing release that adds or changes a check updates the expected
file and the count in the same PR. `acceptance/gate/test/conformance.test.mjs` runs the script
against a stubbed kit.

```bash
# against a local Phase 4 test stack, from the repo root: start the two targets, then run the probe
STACK="docker compose -f compose.yaml -f compose/overlays/test.yaml -f compose/overlays/p2.yaml -f compose/overlays/p3.test.yaml -f compose/overlays/p4.test.yaml"
GH_TOKEN=$(gh auth token) $STACK --profile conformance up --build -d kn-module-stub-conformance kn-billing-conformance
COMPOSE="$STACK" acceptance/modules/conformance.sh
```

The `kn-notify` target (spec p4/15 C6, `conformance-notify.sh`) runs on the split gate stack
only, against `kn-notify-conformance` (`compose/overlays/split.p4.gate.yaml`). kn-notify is native, so the
kit signs for `kn-native://kn-notify`, sends no token and serves its keys at
`/internal/modules/module-call-jwks` behind the replica's internal token, which
`KN_NOTIFY_MODULE_CALL_JWKS_URL` points the replica at. A native module serves no manifest:
`conformance/inputs/kn-notify/` is kn-protocol's `modules/kn-notify/kn-module.json` and
`kn-package.json`, byte for byte (`distribution.py check` refuses a stale copy, as for kn-mcp's and
kn-observability's). Before the run the probe copies
tenant A's row into the replica's database, recreates the replica (it reads
`platform.public-base-url`, the issuer it checks), and seeds a volume with the manifest, the
fixtures (tenant A) and the token. 35 checks pass; the lifecycle, async, event, route (`route.ui-claim` too: kn-notify has no HTTP route), token and
wasm/settings/routes version checks skip (`conformance/kn-notify.json`).

The `kn-mcp` and `kn-observability` targets (kn-dev spec p5/23 C9, `conformance-p5.sh`) run the
same way on the split gate stack only, against `kn-mcp-conformance` and
`kn-observability-conformance` (`compose/overlays/split.p5.gate.yaml`, profile `conformance`): the pinned
images as native modules whose issuer is the kit's (`KN_MODULE_ISSUER`) and whose JWKS is the kit's
native route (`KN_MODULE_JWKS_URL`, behind the stack's test-only internal token in a content
config). Each split binary reads its settings and tenant check from core's internal API
(`KN_CORE_INTERNAL_URL`), which the kit does not serve, so neither runs on all-in-one (a reasoned
exclusion in `p5.yaml`). kn-mcp's platform calls go to the kit's recording platform API. The
manifest is `conformance/inputs/<target>/`: the module's `kn-module.json`, `kn-package.json` and,
for kn-observability, its `ui/`, copied from kn-protocol `modules/<target>/` (`distribution.py
check` refuses a copy whose version is not kn-protocol's). The fixtures are
`conformance/inputs/<target>.json`, the module's own `kn-conformance.json`, with tenant A added
(`TENANT_ID`, `TENANT_SLUG`) before the run. The probe recreates the twin, seeds the volume and
runs the kit with `--native <target>`. Expected: kn-mcp 31 passes, kn-observability 33
(`conformance/<target>.json`, each skip with the kit's reason in `skipReasons`), the outcomes of
the kit's in-process run in each crate's `conformance_tests`.

The Phase 6 targets (kn-dev spec p6/11 C6) take their outcomes from each module's own
`conformance.yml` report at the tag the gate pins (`moduleVersion`, which `distribution.py check`
compares with the pin): kn-alerting `v0.4.0` (run 52350296135), kn-support `v0.4.1` (run
52374459308) and kn-campaigns `v0.1.1` (run 48100376536, spec p6/11 C9). The renamed check `version.no-ui` (kn-dev spec p4/16 C2 (d)) passes for every target
whose version ships no `ui`;
kn-campaigns' kit (0.45.0) still reported the old `version.ui` as skipped. A pin that moves a module moves its file, from that tag's report, in the same PR.
`kn-alerting`, `kn-support` and `kn-campaigns` are http modules, so they run like `kn-billing`,
against twins in the `conformance` profile that trust the kit's issuer and name no stack service;
the default `TARGETS` stays the first three, and the Phase 6 list runs each alone
(`TARGETS=kn-alerting`, `TARGETS=kn-support`, `TARGETS=kn-campaigns`). A target file's optional `kitArgs` go after the kit's own arguments, as the
module's own `conformance.yml` passes them: kn-support's `--skip auth.valid auth.replayed-jti
auth.unknown-kid-refetches`, three checks that need the inbound route to admit a call, which
answers `404` for every mailbox the kit's empty records API cannot hold (spec p6/05 C7). The kit
does not report a deselected check, so the file does not list it, and a report of one fails.
kn-support's twin gets no S3, SNS or egress host; its required `KN_SUPPORT_FILES_HOSTS` is a
filler nothing calls.

The `kn-files` target (`conformance-files.sh`) runs as kn-mcp's does, on the split gate stack
only, against `kn-files-conformance` (`compose/overlays/split.p6.gate.yaml`): the manifest is
`conformance/inputs/kn-files/` (kn-protocol's `modules/kn-files/` `kn-module.json`,
`kn-package.json` and `ui/`, byte for byte) and the fixtures `conformance/inputs/kn-files.json`
(`kn-files/crates/kn-files/kn-conformance.json`) with tenant A added (`TENANT_ID`, `TENANT_SLUG`).
Its expected outcomes (`conformance/kn-files.json`, no `moduleVersion`: kn-files is no module
pin) are the kit's in-process run in `kn-files`' `conformance_tests` at the platform commit:
38 pass, 19 skip (the settings, wasm, lifecycle, action, event, raw-body, SSE, WebSocket and
token checks, and `auth.unknown-install`).

## Invocation (slice p4/04)

`tests/invocation.spec.ts` installs a fixture module whose manifest declares `actions` and `jobs`
and whose package holds their `flow-tools` and `job-types` rows, keyed `<moduleId>.<key>`
([`support/invocation.ts`](support/invocation.ts): `publishInvocation`, `installInvocation`,
`toolRow`, `jobTypeRow`, `settingsFile`). An action call reaches the module at
`{base URL}/actions/{key}`, a job call at `{base URL}/jobs/{key}` and a health probe at
`{base URL}/health`, so a case serves those paths in its install's space and reads what arrived with
`actionCallsOf`, `jobCallsOf` and `healthCallsOf`; calls are verified with `support/module-call.ts`.
`runTask` creates a manual flow of one task of the module's tool, launches it and returns the final
run. The async cases answer `202`, wait until the run is `WAITING`, and complete the task as the
install's principal, with the `Kn-Access-Token` the action call carried (`principalOf`). The
credential cases create `github-token` credentials in tenant A (their secrets are run secrets) and
read them with the token of the `installed` notice. The breaker case relies on the default
`modules.breaker.failure-threshold` (5) and `modules.breaker.open-seconds` (30). They typecheck and
list; none has run, since slice p4/04 is not built. The isolation case needs `TENANT_B_*`.

## Module events (slice p4/05)

`tests/module-events.spec.ts` installs a fixture module whose manifest declares `subscriptions` and
whose package may hold `event-types` rows named `<moduleId>.<suffix>`
([`support/events.ts`](support/events.ts): `publishEvents`, `installEvents`, `eventTypeRow`). A
delivery reaches the module at `{base URL}/events/{key}` (spec p4/05 C11), so a case serves that path
in its install's space and reads what arrived with `deliveriesOf`; deliveries are verified with
`support/module-call.ts`. The record cases write records of a scratch collection with a `label` and
find their deliveries by it (`deliveriesLabelled`); a case that says something was not delivered
writes a marker record afterwards, waits for its delivery, then waits `SETTLE_MS` more. The
dead-letter cases answer `422`, which is dead-lettered at once (spec C13), so they need no short
backoff. The retry cases use the default `modules.events.backoff-seconds` (5 s, then 30 s and
later steps). The slow-module case records when the client abandons the delayed HTTP response and
checks that a later broker attempt delivers the same event and idempotency key. Credential or
admission failures before an HTTP call can spend an attempt (C13). `deadLettersOf`, `replayDeadLetter`
and `discardDeadLetter` are the admin's dead-letter
routes. The publish cases call `POST /api/module-events` with the token of the `installed` notice
(`publishEvent`) and read the runs of an event flow (`createEventFlow`, `awaitRuns`). They typecheck
and list; none has run, since slice p4/05 is not built. Besides p4/05 they need slices p4/01–p4/04.
The isolation case needs `TENANT_B_*`, the member case `MEMBER_TOKEN`.

## Ports (slice p4/07)

`tests/ports.spec.ts` installs fixture modules whose manifests declare `provides` and `requires`
([`support/ports.ts`](support/ports.ts): `publishPorts`, `installPorts`, `portOf`). A port call
reaches the provider at `{base URL}/ports/{port}/{op}` (spec p4/07 C7), so a case serves that path in
the provider's space (`servePort`) and reads what arrived with `portCallsOf`; each call is verified
with `support/module-call.ts`. The requirer calls `POST /api/port-calls` as its principal, with the
token of its `installed` notice (`principalFor`, `callPort`). The slow-provider case relies on the
operation's own `timeoutMs` (3000). The kn-notify cases make their own templates (`createTemplate`),
read kn-notify's email log (`messages`, `message`), and the cap case writes and removes the tenant
value of `notify.modules.max-sends-per-hour`. Slice p4/07 is built (kn-core v0.55.0, kn-notify
v2.0.0, kn-identity v0.8.0), and all 25 passed on a local all-in-one Phase 4 test stack
(`KN_PHASE=4 KN_SLICES=p4/01,p4/02,p4/03,p4/04,p4/07`, 2026-11-13). Besides p4/07 they need slices p4/01–p4/04; the isolation case needs
`TENANT_B_*`.

## Modules pages (slice p4/09)

`tests/modules-pages.spec.ts` checks the seeded rows of the modules pages (spec p4/09 Annex A: routes,
views, the `extensions` category, the blocks and actions of Annex B) and the two server additions
(a version's `package` member, C14; `ownership` on `config-items`, C15). Its browser cases sign in
through the shell and drive the pages by Annex B's test ids, with modules from the fixture and spec
p4/03's install helpers (`support/installs.ts`). The dead-letter case uses p4/05's helpers
(`support/events.ts`). They typecheck and list; none has run, since slice p4/09 is not built. Besides
p4/09 they need slices p4/01–p4/05.

## kn-billing (slice p4/12)

`tests/billing.spec.ts` registers kn-billing as the platform admin, through the module fixture's
proxy at `/kn-billing` (spec p4/10 C35), and installs it in tenant A
([`support/billing.ts`](support/billing.ts)). kn-billing runs beside the stack with `stripe-mock`
(spec p4/12 C25) and calls only `stripe-mock`. The cases read `KN_BILLING_URL` (kn-billing's own
address, for the proxy), `PLATFORM_*` and, for the portal case, `PORTAL_TOKEN`, and skip without
them. `stripe-mock` sends no webhooks, so
a case signs each Stripe event with the credential's `webhookSecret` as Stripe does and posts it to
the public route. The two redirect-answer cases use a fixture module and need neither. They
typecheck and list; none has run yet: slice p4/12 is built (kn-billing `v0.1.0`), but its kn-core
part is not in a kn-core release and no stack has run them. Besides p4/12 they need slices
p4/01–p4/06 and p4/10 (kn-billing is built on `kn-module`).

The buyer is tenant A's admin. kn-billing's package grants `KN_BILLING__MEMBER` to every
built-in profile but Guest (spec p4/12 C5, amended 2026-11-23), so the stack's `MEMBER_TOKEN` user
holds it too. The two cases that need a caller without it (the UI manifest's routes, checkout at
the edge) make an `INTERNAL` user on a custom profile with `API_ACCESS` only
(`support/billing.ts` `nonMember`) and deactivate it after.

What the cases take from the build (spec p4/12 → As built):

- **Setting keys are kebab-case** (`success-path`, `cancel-path`, `portal-return-path`,
  `webhook-tolerance-seconds`, `ledger-retention-days`): a module setting key holds no upper-case
  letter, so the settings-write refusal points at `/data/attributes/settings/success-path`.
- **The portal's `200` is not asserted against the stack.** `stripe-mock` answers a portal session
  with a URL on a `*.stripe.me` host, never `billing.stripe.com`, which is the only host the
  `portal-sessions` route declares. So after a checkout completed, the portal case expects core's
  `502 MODULE_ANSWER_REFUSED` with `meta.route: "portal-sessions"` (the module found the customer
  and core refused the mock's host, spec C19), and the account page's browser case expects the
  button's error (`module-route-button-error`) and no navigation. kn-billing's own tests prove the
  `200` with a `billing.stripe.com` URL against a scripted Stripe.
- **The install allows its destructive steps** (`allowDestructive: true`): a new collection with
  `ownerScope: PORTAL` or `writableBy: module` is an access step, and every access step is
  destructive (spec p2/31 R18, R21).
- **The event type is a package row.** The consent case reads the apply record's own `egress`,
  `credentials` and `capabilities`, and finds `kn-billing.subscription-changed` in `event-types`:
  the manifest has no `events` member.
- **The setup page lists `VIEW_SETUP` only and shows no webhook URL** (no catalog block renders a
  text paragraph; the URL is in kn-billing's README), so its case checks the four tabs and the
  ledger. Neither billing permission is setup-grade.
- **The ledger's fields** are `eventType` and `stripeCreatedAt`.
- **Error copy keys** are `module.kn-billing.error.<CODE with each "_" replaced by "-">`:
  `ui-messages` keys hold no underscore.

## Entitlements and member quotas (slice p4/13)

`tests/entitlements.spec.ts` has two serial groups ([`support/entitlements.ts`](support/entitlements.ts)).
The core group installs a fixture module by URL with consent to write `user-entitlements` (spec
p4/13 C3), takes its principal token from the `installed` notice, and counts rows of a scratch
collection owned by tenant A's admin against `member-quotas`. It needs slices p4/01–p4/05 and p4/13,
not kn-billing. The kn-billing group installs kn-billing as `billing.spec.ts` does and signs
payment-mode Checkout Sessions for passes. Its `beforeAll` turns the packaged
`kn-billing-maintenance` schedule off, and the cases run it now (`POST /api/job-runs`) instead of
waiting for its cron; `afterAll` turns it back on. The consent case reads the install's apply record as `tenant-module-apply.v1` has it: top-level `grants`, `capabilities` (`{kind: "port"|"job", key}`) and `allowDestructive`, not a `consent` member. The expiry case waits about 25 s for a pass to
end. In the core group every member quota counts only its case's own `label` (`where`). In the
kn-billing group the cases that need a member with no pass run first; passes last 30 days and
outlive their case, so each later case uses entitlement keys of its own. They typecheck and list; none has run, since slice p4/13 is not built.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/modules/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/modules/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/module-versions.spec.ts` | `core.modules.registry` |
| `tests/platform-registry.spec.ts` | `core.modules.registry` |
| `tests/service-principals.spec.ts` | `core.modules.signing-jwks`, `core.modules.service-principals` |
| `tests/install-consent.spec.ts` | `core.modules.install-plan`, `core.modules.registry` |
| `tests/wasm-runtime.spec.ts` | `core.modules.invocation` |
| `tests/no-ui-code.spec.ts` | `core.modules.ui-bundles`, `sdk.plugin-sdk` |
| `tests/module-routes.spec.ts` | `core.modules.invocation` |
| `tests/invocation.spec.ts` | `core.modules.invocation` |
| `tests/module-events.spec.ts` | `core.modules.event-delivery` |
| `tests/module-reports.spec.ts` | `core.reports.packages` |
| `tests/ports.spec.ts` | `notify.internal-email`, `notify.email-alert-action` |
| `tests/modules-pages.spec.ts` | `core.modules.registry` |
| `tests/billing.spec.ts` | `billing.plans-checkout`, `billing.stripe-webhook` |
| `tests/entitlements.spec.ts` | `billing.entitlements-passes` |
| `tests/packaged-flows.spec.ts` | `core.modules.install-plan` |

## The module SDK (slice p4/10)

`tests/module-sdk.spec.ts` installs kn-sdk-rust's conformance stub (`kn-module-stub`, a module on
`kn-module`) by URL and drives every capability it declares through the platform. The stub runs as
its own process; the stack reaches it through the module fixture's `proxy('/conformance-stub',
upstream)` (spec p4/10 C35), so core trusts no new name or CA. Start the stub with
`KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/conformance-stub`, its issuer, JWKS and API base pointed at
the stack, and set `CONFORMANCE_STUB_URL` to its own plain-HTTP address, the upstream the proxy
forwards to. A case installs the stub by URL from
`{MODULE_FIXTURE_ORIGIN}/conformance-stub/.well-known/kn-module.json`, so core reaches it through the
fixture's TLS, CA and egress entry and trusts nothing new. Without `CONFORMANCE_STUB_URL` every case
skips. What the stub was called with is read back from
its `conformance_stub_calls` records ([`support/stub.ts`](support/stub.ts)). The port case also needs
slice p4/07. They typecheck and list; none has run, since slice p4/10 is not built.

## P6.16 external billing return

The `billing-external-return` Phase 6 group requires kn-billing 0.6.0 or a reviewed compatible
later pin. It uses the existing Phase 4 billing fixture and the local-only
`STRIPE_CAPTURE_URL=http://127.0.0.1:12112` on the gate runner. The runner forwards the module's
Stripe API calls to stripe-mock; the dedicated suite records fixed session return fields and
hashed idempotency keys and emulates Stripe's duplicate-key behavior. No real payment or customer
app network request is made. A gate on a pre-0.6 billing pin cannot run this suite. For a separate
test stack use the same pinned module and capture proxy; run
`KN_PHASE=6 KN_SLICES=p6/16 npx playwright test --grep @p6-16` only with the fixture routed through
the capture endpoint. Phase 4/5 lists retain their existing gate scope.
