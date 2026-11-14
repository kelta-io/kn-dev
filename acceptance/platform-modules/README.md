# acceptance/platform-modules/ — Kelta Next platform modules, black-box

Playwright specs for Phase 5's platform modules ([`specs/p5/README.md`](../../specs/p5/README.md),
slices 12–18): kn-notify's tenant relay, suppression and feedback, kn-mcp and kn-observability, and
the CLI's API-level cases. Kelta Next only. Every case is declared with `forSlice('p5/NN')`
(`support/slices.ts`, a re-export of `../support/slices.ts`), so it is tagged `@p5-NN` and skips
until the stack under test has built that slice.

**Status (2026-11-14):** new with spec p5/17 (draft). No slice is built and no case has run. The
suite is in no gate list: slice p5/23 adds it to `acceptance/gate/p5.yaml`, so no earlier gate's
`cases:` count changes.

| File | Spec |
|---|---|
| `tests/observability.spec.ts` | p5/17: the request log, the request detail and the logs; tenant isolation of every telemetry read; the backends' `503`; three browser cases (30 cases) |

## Environment

As [`support/api.ts`](support/api.ts) documents: `API_BASE_URL` and `API_TOKEN` (a tenant A admin
without the platform-admin grant), optionally `MEMBER_TOKEN`, and `KN_PHASE` / `KN_SLICES`
(`support/slices.ts`).

The observability cases (spec p5/17) also read, as
[`support/observability.ts`](support/observability.ts) documents:

- `TENANT_B_BASE_URL` and `TENANT_B_TOKEN` (a second tenant's admin): the cross-tenant cases skip
  without both.
- `PLATFORM_BASE_URL` and `PLATFORM_TOKEN` (a platform admin's session): the backend case writes
  the platform settings `observability.traces.query-url` and `observability.logs.query-url`,
  restores them, and skips without both.

The stack's services export to the LGTM backends of the Phase 5 test overlays, and `KN_PHASE=5`
fixtures set the backend URLs (spec p5/17 C32). A case finds its own request by the `X-Request-Id`
the edge answered with and waits up to 90 s for its telemetry.

The browser cases read, as [`support/browser.ts`](support/browser.ts) documents, `UI_BASE_URL`,
`UI_TENANT_SLUG`, `UI_USERNAME` and `UI_PASSWORD` (the `API_TOKEN` user) and `UI_SECURE_ORIGINS`,
and take `test` from `support/browser.ts`, whose context registers every authentication secret it
sends or receives.

**Run secrets (spec p3/16 C2).** Every bearer token, the sign-in password and the observability
cases' query-string canary are registered with the gate run's secret inventory through
[`support/run-secrets.ts`](support/run-secrets.ts), so the gate's scan finds any of them in the
run's retained output.

```bash
cd acceptance/platform-modules && npm ci && KN_PHASE=5 KN_SLICES=p5/17 npx playwright test
npm run typecheck
```

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/platform-modules/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/platform-modules/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/observability.spec.ts` | `observability.request-log`, `observability.log-viewer`, `observability.platform-telemetry` |
