# acceptance/auth/ — Kelta Next's Phase 5 identity, black-box

Playwright specs for the Phase 5 identity slices p5/01–p5/11 (kn-dev
[`specs/p5/README.md`](../../specs/p5/README.md) → Definition of done: these cases never go into a
suite that a Phase 1–4 gate lists). Kelta Next only, through the edge. Each case is tagged with its
slice by `forSlice('p5/NN')` (`support/slices.ts`) and skips until the stack under test has built
it. No gate lists this suite before slice p5/23 (`acceptance/gate/p5.yaml`).

**Status (2026-11-14):** draft. The cases of slice p5/04 typecheck and list; they have not run
against a stack, since the slice is not built.

This suite has its own helpers (`support/auth.ts`). It never imports another suite's Playwright
helpers: they import `@playwright/test` from that suite's `node_modules`, and a second copy of it
fails at load time.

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

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](../../inventory/features.yaml). Test paths are
relative to `acceptance/auth/`; kn-dev's `extract_acceptance.py` reads this table as
`kn-dev:acceptance/auth/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/password-policy.spec.ts` | `core.identity-data.password-policy` |
