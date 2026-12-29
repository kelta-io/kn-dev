# acceptance/tenant-modules

Black-box specs for Kelta Next's Phase 6 tenant modules (kn-dev `specs/p6/README.md`), one folder
per module, each run against the real module beside the stack. Kelta Next only: there is no
reference stack (Guiding rule 1).

| Folder | Module | Spec |
|---|---|---|
| `kn-alerting/` | kn-alerting: targets, watches, member watches, the watch cap, packaged rules, the pages; the ingest route, matching, dispatch, entitlement gating and the summary event; the push channel | `specs/p6/01-alerting-watches.md`, `specs/p6/02-alerting-dispatch.md`, `specs/p6/14-browser-push-alerting.md` R17–R19 |
| `kn-campaigns/` | kn-campaigns: campaigns, sends and recipients; send now, schedule, test send and cancel; the daily quota, suppression, one-click unsubscribe, delivery states and counts; the pages | `specs/p6/08-campaigns.md` |
| `kn-support/` | kn-support: mailboxes, the inbound route (SES through SNS, the HMAC sender), the ledger and its dedupe, MIME parsing, the sanitizer, attachments and the raw copy, threading, the redrive job, the setup page; the console's direct actions (claim, assign, status, reply), replies through kn-notify, the console pages and the sandboxed mail body; SLA due times and escalation, reply templates and auto-reply | `specs/p6/05-support-inbound.md`, `specs/p6/06-support-console.md`, `specs/p6/07-support-sla-auto-reply.md` |

Each case is declared with `forSlice('p6/NN')` (`support/slices.ts`) and skips until its slice is
built. The Phase 6 gate list `acceptance/gate/p6.yaml` runs it as four entries, `kn-alerting`
(`@p6-01|@p6-02|@p6-13`, group `alerting`), `kn-alerting-push` (`@p6-14`, group `browser-push`), `kn-support` (`@p6-05|@p6-06|@p6-07`, group `support`) and
`kn-campaigns` (`@p6-08`, group `campaigns`, spec p6/11 C9),
with `testDir: "."` and the fixture mapping `kn-tenant-modules` (`acceptance/gate/env.sh`, spec
p6/11 C4). In the gate the modules' addresses are their service names (`http://kn-alerting:8080`,
`http://kn-alerting-previous:8080`, `http://kn-support:8080`, `http://kn-campaigns:8080`), `MINIO_URL` is `http://minio:9000`
and the runner is `sns-fixture` and `module-fixture` on the stack's network.

## Running

```bash
npm ci
KN_PHASE=6 npx playwright test
```

The stack is a Phase 4 (or later) test stack started with `--profile tenant-modules`, which runs
kn-alerting, kn-support and kn-campaigns from their repos (`compose/modules.yaml`, `.claude/docs/stacks.md` → The module
services). The suite runs one worker: the module fixture
(`acceptance/modules/support/module-fixture.mjs`) listens on the one port the stack fetches from.

## Environment

| Variable | Required | Meaning |
|---|---|---|
| `API_BASE_URL` | yes | Tenant A's base URL up to, not including, `/api`: `<edge>/<tenant A slug>` |
| `API_TOKEN` | yes | A tenant A System Administrator (holds `MODIFY_ALL_DATA`), without the platform-admin grant |
| `PLATFORM_BASE_URL`, `PLATFORM_TOKEN` | yes | A platform admin: a tenant module is a registered version. Every case skips without both |
| `KN_ALERTING_URL` | yes | kn-alerting's own address (`http://localhost:${KN_DEV_ALERTING_PORT:-8093}`), the upstream of the fixture's `/kn-alerting` proxy. Every kn-alerting case skips without it |
| `KN_SUPPORT_URL` | p6/05 | kn-support's own address (`http://localhost:${KN_DEV_SUPPORT_PORT:-8094}`), the upstream of the fixture's `/kn-support` proxy. Every kn-support case skips without it |
| `KN_CAMPAIGNS_URL` | p6/08 | kn-campaigns' own address (`http://localhost:${KN_DEV_CAMPAIGNS_PORT:-8096}`), the upstream of the fixture's `/kn-campaigns` proxy. Every kn-campaigns case skips without it |
| `MINIO_URL` | no | The Phase 6 test overlay's MinIO as this machine reaches it (`http://localhost:${KN_DEV_MINIO_PORT:-9000}`): the kn-support cases that put SES mail into the bucket `ses-inbound` skip without it |
| `SNS_FIXTURE_HOST`, `SNS_FIXTURE_PORT`, `SNS_FIXTURE_BIND`, `SNS_FIXTURE_CERTS` | no | The kn-support cases' SNS fixture (`support/sns-fixture.ts`, a copy of spec p5/13 Annex B's with its certificates): default `sns-fixture`, 8444, `0.0.0.0`, `support/certs` |
| `TENANT_B_BASE_URL`, `TENANT_B_TOKEN` | no | Tenant B and its admin: the C1 plan cases and the cross-tenant case skip without both |
| `OIDC_ISSUER` | p6/02 | Tenant A's issuer (`<issuer base>/<slug>`), where the poller's connected-app secret is minted and its machine token issued (spec p5/08). Every p6/02 case skips without it |
| `TENANT_B_ISSUER` | no | Tenant B's issuer: the cross-tenant poller cases skip without it and tenant B |
| `AUTH_BASE_URL` | no | Reaches the issuer's origin through another origin, as in acceptance/auth |
| `MAILPIT_URL`, `MAIL_TIMEOUT_MS` | no | The stack's Mailpit API and how long a case waits for a mail (default 60000): the mail cases skip without `MAILPIT_URL` |
| `PUSH_STAND_IN_URL` | p6/14 | The push service stand-in's admin API (`compose/push-stand-in.yaml`, `http://localhost:${KN_DEV_PUSH_STAND_IN_PORT:-8034}`). The 5 cases of `kn-alerting/push.spec.ts` also need `OIDC_ISSUER`, `MAILPIT_URL` and `KN_BILLING_URL`. They fail without any of them and never skip for it |
| `KN_BILLING_URL` | no | kn-billing's own address (the stack's `modules` profile): the entitlement cases with kn-billing installed skip without it |
| `KN_ALERTING_P6_13` | no | `1` runs the 11 cases of `kn-alerting/wins-target-resolution.spec.ts`; they skip without it. The gate sets `1` |
| `KN_ALERTING_MEMBER_ROUTES` | no | `1` declares the 7 cases of `kn-alerting/member-routes.spec.ts` (specs p6/13 §7, p6/02 C4a), which need kn-alerting 0.4.0 or later, `OIDC_ISSUER` and `MAILPIT_URL`. The gate sets `1` |
| `KN_ALERTING_UPGRADE` | no | `1` declares the upgrade case of `kn-alerting/dispatch.spec.ts`, which needs `KN_ALERTING_PREVIOUS_URL` at 0.3.1 or later: no earlier release has the `idPrefix` core requires, so none installs. The gate sets `1` |
| `KN_ALERTING_PREVIOUS_URL` | no | kn-alerting's previous release, with `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-alerting-previous`, for the upgrade case |
| `MODULE_FIXTURE_*` | no | As in `acceptance/modules/support/module-fixture.mjs` |
| `UI_BASE_URL`, `UI_TENANT_SLUG`, `UI_USERNAME`, `UI_PASSWORD` | no | The browser cases (`support/browser.ts`); they skip without them |
| `UI_PORTAL_USER_ID` | no | The id of a tenant A `PORTAL` user with an email. A portal user holds no password (spec p5/10), so the case offers tenant A's `magic-link` method to `PORTAL` users for its duration, asks for a link on the sign-in page and opens the one `MAILPIT_URL` receives; the suite grants the user's profile C10's member grants for the case. The portal member cases skip without it or `MAILPIT_URL` |
| `KN_PHASE`, `KN_SLICES` | no | As in `acceptance/support/slices.ts` |

The suite makes its own callers: two portal members and a staff user (`INTERNAL`, `VIEW_ALL_DATA`)
with admin-minted PATs (spec p2/25 design call 8), on profiles it creates. The p6/02 suites also
create a connected app `poller` with `client_credentials` and `KN_ALERTING__INGEST`, pause the
packaged `kn-alerting-fan-out` schedule and start job runs themselves. It deactivates them
and uninstalls kn-alerting with `removeData` in `afterAll`.

The P6/13 cases (`kn-alerting/wins-target-resolution.spec.ts`, 11 cases) require `KN_ALERTING_P6_13=1`, `KN_PHASE=6`, `KN_SLICES=p6/13`
(for a focused run), `KN_ALERTING_URL`, platform and both tenant fixtures. The suite verifies the
registered version is exactly 0.5.0, creates tenant-owned member profiles with an explicit wins
read grant and both route permissions, and removes synthetic module data on uninstall. The Phase 6 alerting group selects 88 cases (27 watches, 17 ingest, 26 dispatch, these 11 and 7 member routes), plus 45 expected conformance passes, on the pinned 0.5.0 image. P6/13 production gate evidence requires the actual paired runs.

The push cases (spec p6/14 R17–R19, `kn-alerting/push.spec.ts`, 5 cases) make a portal app with a
VAPID key, sign each case's member in through it by a mailed link and enroll a browser that the
push stand-in plays. The stand-in is the stack's whole provider list, so no case reaches a real push
service.

The kn-support cases (spec p6/05 §6) install kn-support in tenants A and B, create its three
credentials (`inbound-hmac`, `reply-token`, `ses-s3`: MinIO's read-only key of `ses-inbound`)
through core's credentials API, an agent (`INTERNAL`, read on mailboxes, threads and messages, and
`KN_FILES__USE`) and a user without the support grants. They post SES deliveries signed by the SNS
fixture (inline, or after putting the raw mail into MinIO with its root login) and HMAC deliveries
signed with the `Inbound-Signature` header; raw mails are the files in `kn-support/fixtures/`. The
two redrive cases run last and wait until their deliveries are two minutes idle, so
`kn-support/inbound.spec.ts` takes several minutes.

The console cases (spec p6/06 §6, `kn-support/console.spec.ts`) also create a manager (the agent's
grants plus `KN_SUPPORT__MANAGER`; the agent holds `KN_SUPPORT__AGENT`), a user holding
`KN_SUPPORT__AGENT` without read on threads, and a portal and an inactive user as refused assignees.
They call the actions through `POST /api/module-action-calls`, read replies in Mailpit, add
`BOUNCE` and `UNSUBSCRIBE` suppressions (deleted in `afterAll`), and edit the packaged
`kn_support.reply` template for one case (restored after it).

The SLA and auto-reply cases (spec p6/07 §6, `kn-support/sla-auto-reply.spec.ts`) pause the packaged
schedules `kn-support-sla` and `kn-support-auto-reply` for the run and start job runs themselves.
SLA mailboxes promise one and two minutes, so several cases wait for a due time to pass, and the
file takes several minutes; each escalation case makes its own mailbox and contacts so Mailpit
counts only its mail. The auto-reply cases post SES mail through the SNS fixture with every verdict
`PASS`, and create their own message templates (deleted in `afterAll`).

The kn-campaigns cases (spec p6/08 §6, `kn-campaigns/campaigns.spec.ts`) install kn-campaigns in
tenants A and B, pause the packaged schedule `kn-campaigns-run` for the run and start job runs
themselves. They make a scratch collection (`email`, `firstName`, `lang`), put each case's records
in a segment of their own, create bulk message templates (deleted in `afterAll`), add
`UNSUBSCRIBE` suppressions (deleted in `afterAll`), and, as the platform admin, set tenant A's
value of `kn-campaigns.quota.emails-per-day` for the quota case (removed after it). The delivery
case waits a minute for the delivery states (spec C14).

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
| `kn-alerting/push.spec.ts` | `alerting.availability-matcher` |
| `kn-alerting/wins-target-resolution.spec.ts` | `alerting.wins` |
| `kn-campaigns/campaigns.spec.ts` | `campaigns.campaigns`, `campaigns.suppressions` |
| `kn-support/mailboxes.spec.ts` | `support.mailbox-admin` |
| `kn-support/inbound.spec.ts` | `support.inbound-ingest` |
| `kn-support/console.spec.ts` | `support.console` |
| `kn-support/sla-auto-reply.spec.ts` | `support.sla-escalation`, `support.auto-reply` |
