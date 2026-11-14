# acceptance/auth/ — Kelta Next's Phase 5 identity, black-box

Playwright specs for the Phase 5 identity slices p5/01–p5/11 (kn-dev
[`specs/p5/README.md`](../../specs/p5/README.md) → Definition of done: these cases never go into a
suite that a Phase 1–4 gate lists). Kelta Next only, through the edge. Each case is tagged with its
slice by `forSlice('p5/NN')` (`support/slices.ts`) and skips until the stack under test has built
it. No gate lists this suite before slice p5/23 (`acceptance/gate/p5.yaml`).

**Status (2026-11-14):** draft. The cases of slices p5/01 (17, `tests/delegated-tokens.spec.ts`:
acting module routes, their consent, the delegated token a module receives, what it reaches, who a
write and an audit entry name, what it cannot do, an acting `sse` route with a PAT, and every way it
ends) and p5/04 typecheck and list; they have not run against a stack, since neither slice is
built.

This suite has its own helpers (`support/auth.ts` for p5/04; `support/api.ts`,
`support/delegation.ts` and `support/test.ts` for p5/01). It never imports another suite's
Playwright helpers: they import `@playwright/test` from that suite's `node_modules`, and a second
copy of it fails at load time. p5/01 imports only framework-free files of `acceptance/modules`: the
module fixture `support/module-fixture.mjs` (a worker fixture in `support/test.ts`) and the
run-secret inventory `support/run-secrets.ts`.

## Environment

| Variable | Meaning |
|---|---|
| `OIDC_ISSUER` | tenant A's issuer, `<issuer base>/<slug>` |
| `OIDC_CLIENT_ID`, `OIDC_REDIRECT_URI` | a public code-flow client of tenant A (the SPA client) |
| `API_BASE_URL`, `API_TOKEN` | tenant A's API base and its admin's access token (`MANAGE_USERS`) |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | optional: the platform admin, for the cases that need another tenant |
| `ALLOW_MUTATION=1` | the cases create users and change tenant A's settings, and put the settings back |
| `KN_PHASE`, `KN_SLICES` | which slices the stack has built (`KN_PHASE=5 KN_SLICES=p5/04`) |
| `SETTLE_MS` | optional: how long a settings change takes to reach every replica (default 2000) |
| `AUTH_INSECURE_TLS=1` | optional: accept the stack's self-signed certificate |
| `MEMBER_TOKEN` | optional (p5/01): a Standard User's access token; `the delegated token reaches only what the caller may do` skips without it |
| `SESSION_TOKEN`, `SESSION_CLIENT_ID` | optional (p5/01): a disposable tenant A user's fresh access token and its public client. The session case revokes that grant and deactivates the user, so never point it at a user you need; it skips without them and `OIDC_ISSUER` |
| `MODULE_FIXTURE_*` | p5/01: the module fixture the stack fetches modules from, as in `acceptance/modules` ([`../modules/support/module-fixture.mjs`](../modules/support/module-fixture.mjs)) |

Run on kn-dev's Phase 5 test stack (`compose.p5.test.yaml`, slice p5/23) after
`acceptance/platform/identity-first-access.sh` and `scripts/stack-origin.sh`:

```bash
npm ci && KN_PHASE=5 KN_SLICES=p5/04 ALLOW_MUTATION=1 npx playwright test
```

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/auth.ts` | shared environment, API client, settings, users, the issuer's browser flow, audit reads | — |
| `support/slices.ts` | the one `forSlice`, re-exported from `../support/slices.ts` | — |
| `tests/password-policy.spec.ts` | Playwright `request` spec (p5/04) | R1, R2, R4–R10, R12, R13, C1–C3, C6–C14 |
| `support/api.ts`, `support/delegation.ts`, `support/test.ts` | p5/01's environment, JSON:API client, fixture modules and installs, route calls, the module fixture as a worker fixture | — |
| `tests/delegated-tokens.spec.ts` | Playwright `request` spec (p5/01) | R1, R3–R5, C1–C3, C5, C7, C9–C18 |

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](../../inventory/features.yaml). Test paths are
relative to `acceptance/auth/`; kn-dev's `extract_acceptance.py` reads this table as
`kn-dev:acceptance/auth/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/password-policy.spec.ts` | `core.identity-data.password-policy` |
| `tests/delegated-tokens.spec.ts` | — (p5/01 maps no row: it is the mechanism the MCP slices build on, spec p5/01 §1) |
