# acceptance/modules/ — Kelta Next module host, black-box

Playwright specs for Phase 4 (Module host v2 + SDKs, [`specs/p4/README.md`](../../specs/p4/README.md)):
module manifests and versions, the platform registry, install and consent, invocation, events,
module routes, module UI and the wasm sandbox. Kelta Next only. Every case is declared with
`forSlice('p4/NN')` (`support/slices.ts`, the same file as every suite's), so it is tagged `@p4-NN`
and skips until the stack under test has built that slice.

**Status (2026-11-11):** the suite's scaffold and its module fixture. No case is written yet: the
slice extractors (p4/01, p4/02, p4/11 first) add theirs to `tests/`. The suite is in no gate list:
earlier phases' gates leave later-phase cases out by rule, and slice p4/15 adds it to
`acceptance/gate/p4.yaml` (with the gate runner image's `npm ci` of this suite and `env.sh`'s
`kn-modules` variables).

## Environment

As [`support/api.ts`](support/api.ts) documents: `API_BASE_URL` and `API_TOKEN` (a tenant A admin
without the platform-admin grant), optionally `MEMBER_TOKEN`, `TENANT_B_BASE_URL` with
`TENANT_B_TOKEN`, `PLATFORM_BASE_URL` with `PLATFORM_TOKEN` (a platform admin's session), and
`KN_PHASE` / `KN_SLICES` (`support/slices.ts`). The module fixture reads `MODULE_FIXTURE_ORIGIN`,
`MODULE_FIXTURE_PORT` and `MODULE_FIXTURE_BIND` (below).

**Run secrets (spec p3/16 C2).** Every secret a case mints or reads back is registered with the gate
run's secret inventory through [`support/run-secrets.ts`](support/run-secrets.ts), as in
`acceptance/automation/`: every bearer token a client sends (`call` in `support/api.ts`) already is.

## The module fixture

[`support/module-fixture.mjs`](support/module-fixture.mjs) is a small HTTPS server in the Playwright
worker's own process. It serves the files of the module versions the cases make (a manifest, a
package, a UI bundle, a wasm component, any file) at URLs the stack fetches, and records every
request it receives, so a case can check what the stack sent and how often. Slices p4/01, p4/02 and
p4/11 share it; no case reaches the internet.

- **Use it** through the worker fixture `moduleFixture` of [`support/test.ts`](support/test.ts): a
  case takes `moduleFixture.space('<label>')`, a path prefix no other case or run uses, and serves
  files (`FixtureResponse`) or handlers below it. A response can also carry a fault: a status, a
  content type (or none), a redirect, a delay, a trickled body, a body of any size that is never
  held in memory, a missing `Content-Length`. Every other path answers `404`. Types:
  [`support/module-fixture.d.mts`](support/module-fixture.d.mts).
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
  p3/05 C22), as they add the GitHub stand-in. Slice p4/01 builds this wiring; until then a case that
  fetches from the fixture cannot run.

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

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/modules/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/modules/<test>`.

| Test | Inventory rows |
|---|---|
