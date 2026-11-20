# acceptance/tenant-modules

Black-box specs for Kelta Next's Phase 6 tenant modules (kn-dev `specs/p6/README.md`), one folder
per module, each run against the real module beside the stack. Kelta Next only: there is no
reference stack (Guiding rule 1).

| Folder | Module | Spec |
|---|---|---|
| `kn-alerting/` | kn-alerting: targets, watches, member watches, the watch cap, packaged rules, the pages; the ingest route, matching, dispatch, entitlement gating and the summary event | `specs/p6/01-alerting-watches.md`, `specs/p6/02-alerting-dispatch.md` |

Each case is declared with `forSlice('p6/NN')` (`support/slices.ts`) and skips until its slice is
built. No gate list names this suite until spec p6/11.

## Running

```bash
npm ci
KN_PHASE=6 npx playwright test
```

The stack is a Phase 4 (or later) test stack started with `--profile tenant-modules`, which runs
kn-alerting from its repo (`compose/modules.yaml`, `.claude/docs/stacks.md` → The module
services). The suite runs one worker: the module fixture
(`acceptance/modules/support/module-fixture.mjs`) listens on the one port the stack fetches from.

## Environment

| Variable | Required | Meaning |
|---|---|---|
| `API_BASE_URL` | yes | Tenant A's base URL up to, not including, `/api`: `<edge>/<tenant A slug>` |
| `API_TOKEN` | yes | A tenant A System Administrator (holds `MODIFY_ALL_DATA`), without the platform-admin grant |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | yes | A platform admin: a tenant module is a registered version. Every case skips without both |
| `KN_ALERTING_URL` | yes | kn-alerting's own address (`http://localhost:${KN_DEV_ALERTING_PORT:-8093}`), the upstream of the fixture's `/kn-alerting` proxy. Every kn-alerting case skips without it |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | no | Tenant B and its admin: the C1 plan cases and the cross-tenant case skip without both |
| `OIDC_ISSUER` | p6/02 | Tenant A's issuer (`<issuer base>/<slug>`), where the poller's connected-app secret is minted and its machine token issued (spec p5/08). Every p6/02 case skips without it |
| `TENANT_B_ISSUER` | no | Tenant B's issuer: the cross-tenant poller cases skip without it and tenant B |
| `AUTH_BASE_URL` | no | Reaches the issuer's origin through another origin, as in acceptance/auth |
| `MAILPIT_URL`, `MAIL_TIMEOUT_MS` | no | The stack's Mailpit API and how long a case waits for a mail (default 60000): the mail cases skip without `MAILPIT_URL` |
| `KN_BILLING_URL` | no | kn-billing's own address (the stack's `modules` profile): the entitlement cases with kn-billing installed skip without it |
| `KN_ALERTING_PREVIOUS_URL` | no | kn-alerting at slice p6/01's version, with `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-alerting-previous`: the upgrade case skips without it |
| `MODULE_FIXTURE_*` | no | As in `acceptance/modules/support/module-fixture.mjs` |
| `UI_BASE_URL`, `UI_TENANT_SLUG`, `UI_USERNAME`, `UI_PASSWORD` | no | The browser cases (`support/browser.ts`); they skip without them |
| `UI_MEMBER_USERNAME`, `UI_MEMBER_PASSWORD` | no | A tenant A `PORTAL` user who signs in with a password; the suite grants its profile C10's member grants for the case. The portal member cases skip without both |
| `KN_PHASE`, `KN_SLICES` | no | As in `acceptance/support/slices.ts` |

The suite makes its own callers: two portal members and a staff user (`INTERNAL`, `VIEW_ALL_DATA`)
with admin-minted PATs (spec p2/25 design call 8), on profiles it creates. The p6/02 suites also
create a connected app `poller` with `client_credentials` and `KN_ALERTING__INGEST`, pause the
packaged `kn-alerting-fan-out` schedule and start job runs themselves. It deactivates them
and uninstalls kn-alerting with `removeData` in `afterAll`.

A suite never imports another suite's Playwright files (two `@playwright/test` instances break
the run), so `support/api.ts` and `support/browser.ts` are lean copies of acceptance/modules'.
Only framework-free files of other folders are imported: the module fixture, the run secrets and
the auth secret capture.

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/tenant-modules/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/tenant-modules/<test>`.

| Test | Inventory rows |
|---|---|
| `kn-alerting/watches.spec.ts` | `alerting.watch-model`, `alerting.member-watches` |
| `kn-alerting/ingest.spec.ts` | `alerting.availability-matcher` |
| `kn-alerting/dispatch.spec.ts` | `alerting.availability-matcher` |
