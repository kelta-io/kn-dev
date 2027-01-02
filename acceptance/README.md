# acceptance/ — Kelta Next's black-box suites and the phase gate

The acceptance tests of Kelta Next: what a client, a browser or an operator sees, tested from
outside against a running stack. They moved here from kelta-io/kn-acceptance at its commit
`fad5533` (spec [`ops/acceptance-in-kn-dev.md`](../specs/ops/acceptance-in-kn-dev.md)). Every case
runs on Kelta Next only: Kelta Next keeps no compatibility with today's Kelta (ROADMAP → Guiding
rule 1), so there is no `@contract` tag, no reference stack and no `E2E_STACK` switch.

| Suite | Tests |
|---|---|
| [`api/`](api/README.md) | tenants, users and `/api/me`; collections and fields; the record API (JSON:API) and its query grammar; the router goldens |
| [`auth/`](auth/README.md) | Phase 5 identity: password policy, history and lockout (p5/04), sign-in methods and tenant pages (p5/02), connected apps and `client_credentials` (p5/08); later recovery, MFA, federation, consent and portal sign-in (draft) |
| [`authz/`](authz/README.md) | profiles, grants and the permissions catalog (Phase 2) |
| [`automation/`](automation/README.md) | scheduled jobs, flows, approvals, the vault and the git connector (Phase 3, draft) |
| [`config/`](config/README.md) | plan and apply, bundles, the git workflow and managed by git (Phase 2, draft) |
| [`edge/`](edge/README.md) | the edge: tenant resolution, access tokens, the route check, routing, errors, headers, CORS, limits |
| [`identity/`](identity/README.md) | the OIDC provider, sign-in, direct login, claim links, refresh, revocation, end-session, password change |
| [`metadata-contract/`](metadata-contract/README.md) | the config read API and the reference guards (Phase 2) |
| [`modules/`](modules/README.md) | the module host: manifests and versions, the platform registry, install, invocation, events, routes, module UI, wasm, with the module fixture (Phase 4, draft) |
| [`operate/`](operate/README.md) | an operator's work on a running platform: upgrade, rollback, restore, copies in NATS (spec p8/44; not a gate suite, draft) |
| [`platform/`](platform/README.md) | events, streams, settings, realtime, and the probe scripts (`*.sh`) for what has no HTTP surface |
| [`platform-modules/`](platform-modules/README.md) | the platform modules: kn-notify's tenant relay, suppression and feedback, kn-mcp, kn-observability (Phase 5, draft) |
| [`quickstart/`](quickstart/README.md) | `./dev` on a fresh clone, and the website's command with no clone, to a signed-in browser (spec ops/dev-quickstart; not a gate suite) |
| [`ui/`](ui/README.md) | the shell and the catalog in a browser |
| [`gate/`](gate/README.md) | the phase gate: the gate list, fixtures, verdict, secret scan and runner image |

## How a suite is laid out

Each suite is its own Playwright package: `package.json` and `package-lock.json` (one pinned
`@playwright/test` across all of them, the gate image's version: `distribution.py check` compares
them), `playwright.config.ts`, `tsconfig.json`, `support/` and `tests/`. Its `README.md` lists the
variables it reads, how to run it against a stack, and its `## Inventory rows` table.

```bash
cd acceptance/api && npm ci && npx playwright test     # against a stack, with the README's variables
npm run typecheck                                      # tsc --noEmit, as the acceptance workflow runs it
```

The test stack is `compose.yaml` + `compose/overlays/test.yaml` (`.claude/docs/stacks.md` → Test stack); first access,
the refresh client and the stack origin come from `platform/identity-first-access.sh`,
`platform/identity-refresh-client.sh` and `scripts/stack-origin.sh`.

## Test ids

A case's id is its path from the kn-dev root and its title path:
`acceptance/api/tests/records.spec.ts › P1.08 record routes (Kelta Next) › …`. The gate list and
`gate.json` use these ids. The inventory names a test `kn-dev:acceptance/<suite>/<test>`:
`inventory/gen/extract_acceptance.py --sync-features` reads every suite's `## Inventory rows`
table into `inventory/sources/acceptance-tests.json` and the rows' `tests`.

## How a slice adds tests

1. The slice spec's test map names each black-box rule's case; the cases land in the suite of
   their area, in the slice's PR or one right before it.
2. A case of a later phase's slice declares it with `forSlice('p2/05')` from its suite's
   `support/slices.ts`, which re-exports [`support/slices.ts`](support/slices.ts), the one source
   ([`gate/README.md`](gate/README.md) → Later-phase cases): it is defined at
   every phase and skips until the slice is built.
3. The suite README gets the files, the variables and the `## Inventory rows` entries; the gate
   list (`gate/p1.yaml`, later `p<n>.yaml`) gets the suite's new `cases:` count, which `node
   gate/verdict.mjs counts` prints (each gate suite installed).
4. `.github/workflows/acceptance.yml` checks the gate tooling, the gate list, its counts against
   `playwright test --list` and every suite's types on the PR, under the required check
   `acceptance / Quality Gate`; the suites themselves run in the gate (`scripts/gate.sh`,
   `gate.yml`).
