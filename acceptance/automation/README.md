# acceptance/automation/ — Kelta Next automation, black-box

Playwright specs for Phase 3 (Automation, [`specs/p3/README.md`](../../specs/p3/README.md)): scheduled
jobs, flows, approvals, the vault and the git connector. Kelta Next only. Every case is declared
with `forSlice('p3/NN')` (`support/slices.ts`, a re-export of `../support/slices.ts`), so it is tagged
`@p3-NN` and skips until the stack under test has built that slice.

**Status (2026-11-09):** written with specs p3/01–15. Slices p3/01 to p3/14 are built. p3/01's 16 cases (`tests/scheduled-jobs.spec.ts`) passed with `KN_PHASE=3` on a local
all-in-one stack. p3/05's 23 cases (`tests/credentials.spec.ts`) passed twice on a local all-in-one
test stack (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`; fixtures from
`../gate/fixtures.sh` with `KN_PHASE=2`, variables from `../gate/env.sh kn-api`, run with
`KN_PHASE=3 KN_SLICES=p3/05`). p3/02's 16 cases (`tests/flow-definitions.spec.ts`) ran the same way
with `KN_PHASE=3`: 15 passed, and the wait case skipped until p3/08; with p3/08 built it expects
the wait to save, and all 16 passed. p3/03's 25 cases (`tests/flow-runs.spec.ts`) passed twice on
the same kind of stack, run with `KN_PHASE=3 KN_SLICES=p3/01,p3/02,p3/03`; in that run all 57
selected cases of the suite passed. p3/04's 10 cases (`tests/retention.spec.ts`) passed twice the
same way, run with `KN_PHASE=3 KN_SLICES=p3/01,p3/02,p3/03,p3/04`, and a run of the whole suite with
`KN_SLICES` naming p3/01 to p3/05 passed all 90 selected cases. p3/08's 21 cases
(`tests/wait-resume.spec.ts`) passed twice on the same kind of stack built from the slice's kn-core
branch, run with `KN_PHASE=3 KN_SLICES=p3/01,p3/02,p3/03,p3/08`, with `flow-definitions`,
`flow-runs` and `scheduled-jobs` green beside them. p3/07's 10 cases (`tests/record-triggers.spec.ts`) passed
twice on the same kind of stack built from the slice's kn-core source, the first time with
`KN_PHASE=3 KN_SLICES=p3/07`, the second beside `event-triggers`, `flow-definitions`, `flow-runs`
and `wait-resume`, all green. p3/13's 18 browser cases
(`tests/flow-designer.spec.ts`) passed twice with `KN_PHASE=3` on a local all-in-one test stack
built from the slice's kn-core and kn-shell branches, with the `UI_*` variables of tenant A's admin.
p3/09's 10 cases (`tests/event-triggers.spec.ts`) passed with `KN_PHASE=3` on a local all-in-one
test stack (with `compose/overlays/p3.test.yaml`) of the `kn` pin on kn-core v0.43.0, run with `--grep @p3-09`;
`acceptance/platform/tests/streams.spec.ts` passed beside them with `KELTA_EVENTS` due.
p3/06's 17 cases (`tests/record-tools.spec.ts`) passed with `KN_PHASE=3` on a local all-in-one
test stack (with `compose/overlays/p3.test.yaml`) of the `kn` pin on kn-core v0.45.0, run with `KN_SLICES`
naming p3/01 to p3/03 and p3/06, and again in a run of the whole suite with `KN_SLICES` naming p3/01
to p3/06, p3/08 and p3/09: 138 passed, none failed.
p3/11's 23 cases (`tests/approvals.spec.ts`) passed twice with `KN_PHASE=3` on a local all-in-one
test stack (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`; fixtures with `KN_PHASE=3`) built
from the slice's kn-core branch.
p3/14's 11 cases (`tests/webhooks.spec.ts`) passed twice with `KN_PHASE=3` on a local all-in-one
test stack (`compose.yaml`, `compose/overlays/test.yaml`, `compose/overlays/p2.yaml`; fixtures and variables as for
p3/05) whose `kn` was built with kn-core v0.46.0.
p3/12's 20 cases (`tests/approvals-ui.spec.ts`: API cases, and browser cases with the `UI_*`
variables of tenant A's admin) passed twice with `KN_PHASE=3` on a local all-in-one test stack
(fixtures and variables as for p3/05) built from kn-core `main` with the slice's two PRs and kn-shell
with the record-route fix on kn-sdk-web v0.8.1.
p3/10's 11 cases (`tests/email-step.spec.ts`) passed twice on a local all-in-one test stack built
from the slice's kn-core branch and kn-notify v0.4.0, with `MAILPIT_URL` the stack's Mailpit API,
run with `KN_PHASE=3 KN_SLICES=p3/10`; the record-trigger case skips until p3/07. A run of the whole
suite on that stack with `KN_SLICES` naming p3/01 to p3/05 and p3/10 passed all 101 selected cases.
From slice p4/07 the email step's tool is `kn-notify.email` and the retention job type
`kn-notify.email-log.retention` (`support/mail.ts`, `support/retention.ts`): the email-step and
retention cases passed with `KN_PHASE=4 KN_SLICES=p4/07` on a local all-in-one Phase 4 test stack
(2026-11-13). The other slices' cases have not run. The suite is in no gate list yet: the Phase 1 and Phase 2
gates leave later-phase cases out by rule, and this suite is new, so their `cases:` counts are
unchanged. Slice p3/16 adds it to `acceptance/gate/p3.yaml`.

## Environment

As [`support/api.ts`](support/api.ts) documents: `API_BASE_URL` and `API_TOKEN` (a tenant A admin
without the platform-admin grant), optionally `MEMBER_TOKEN`, `TENANT_B_BASE_URL` with
`TENANT_B_TOKEN`, `PLATFORM_BASE_URL` with `PLATFORM_TOKEN` (a platform admin's session), `RUN_WAIT_MS`, and `KN_PHASE` / `KN_SLICES` (`support/slices.ts`).
The git connector cases (spec p3/15) also read, as [`support/git.ts`](support/git.ts) documents,
`GIT_TENANT_BASE_URL` with `GIT_TENANT_TOKEN` (a tenant no other case writes), the optional
`GIT_TENANT_PAT` (its administrator's PAT; the PAT case skips without it) and the GitHub
stand-in's `GITHUB_STAND_IN_URL` (its admin API) and `GITHUB_STAND_IN_API`; no case reaches
github.com. The email-step cases (spec p3/10) read the stack's Mailpit API at `MAILPIT_URL`, which
they require (they fail without it, never skip), and the optional `MAIL_TIMEOUT_MS`
([`support/mail.ts`](support/mail.ts)).
The browser cases of the flow designer (spec p3/13) and of approvals in the app (spec p3/12, which
also need `MEMBER_TOKEN`) also read, as [`support/browser.ts`](support/browser.ts)
documents, `UI_BASE_URL` (the edge's origin), `UI_TENANT_SLUG` (tenant A's slug), `UI_USERNAME` and
`UI_PASSWORD` (the `API_TOKEN` user, signing in through the shell), `UI_MEMBER_USERNAME` and
`UI_MEMBER_PASSWORD` (the `MEMBER_TOKEN` user, and `SECOND_ADMIN_USERNAME`, an approver who is neither, for the approval strip's reader case) and, as `acceptance/ui-runtime/`
does, `UI_SECURE_ORIGINS`. They run with traces and screenshots off, so no sign-in is recorded, and take
`test` from `support/browser.ts`, whose browser context registers every authentication secret it
sends or receives (the authorization code, the access, ID and refresh tokens, the session cookies),
as `acceptance/ui-runtime/`'s does.

**Run secrets (spec p3/16 C2).** Every secret a case mints or reads back is registered with the gate
run's secret inventory through [`support/run-secrets.ts`](support/run-secrets.ts) (with its URL-,
form- and JSON-encoded forms), so the gate's scan (`../gate/scan-secrets.sh`) finds it in any
retained output, as for `acceptance/api/`: each vault credential's value (`canary`, the stand-in's
repository tokens and the git cases' wrong token), each webhook signing secret and its key
(`newSecret`), an encrypted field's value, the sign-in password, every bearer token a client sends
(`call`, so `API_TOKEN`, `MEMBER_TOKEN`, `TENANT_B_TOKEN`, `PLATFORM_TOKEN`, `GIT_TENANT_TOKEN` and
`GIT_TENANT_PAT` too) and every token a browser context receives. A new case that makes or reads a
secret registers it the same way. Outside a gate run (`KN_GATE_SECRETS` unset) registration does
nothing.

```bash
cd acceptance/automation && npm ci
KN_PHASE=3 API_BASE_URL=http://localhost:8080/dev API_TOKEN=… npx playwright test
npm run typecheck
```

Two cases wait for a once-a-minute schedule to fire (up to three minutes each). The wait and resume
cases wait a few seconds each; the event-trigger, record-trigger and webhook cases wait for each
run, then five seconds more to see that no other run starts. The record-trigger chain case waits
for seven runs in a row (up to three times `RUN_WAIT_MS`). The webhook cases sign their own
deliveries (`support/webhooks.ts`) and post them to `<API_BASE_URL>/hooks/<flow>` without a token.

| File | Kind | Spec rows (§6) |
|---|---|---|
| `support/api.ts` | environment, clients, JSON:API calls, scratch collections (with field attributes) | — |
| `support/approvals.ts` | approval processes, records, member grants, submits, decisions and recalls (specs p3/11, p3/12) | — |
| `support/browser.ts` | the UI environment, setup route URLs, the admin's sign-in through the shell, `test` whose context captures authentication secrets | — |
| `support/documents.ts` | document templates and assets, the block tree's builders, generation, previews, the PDF and page downloads, hidden fields, protected tenant settings written by the platform admin and restored from a snapshot, asserting cleanup in dependency order (spec p6/12) | — |
| `support/forms.ts` | the form template paths and `formPdf`, a small PDF with an AcroForm written as text (spec p6/17) | — |
| `support/flows.ts` | scheduled jobs, job runs, flows and flow runs | — |
| `support/git.ts` | the git tenant, the GitHub stand-in's admin API, the connection, pushes, the export as a save commits it | — |
| `support/mail.ts` | message templates, the email log, Mailpit, the one-step email flow | — |
| `support/mcp.ts` | kn-mcp's endpoint as a user's agent: whether it is installed, `tools/list`, `tools/call` (spec p8/19) | — |
| `support/retention.ts` | retention types, their seeded rows, effective and tenant setting values | — |
| `support/run-secrets.ts` | `registerSecret`: the gate run's secret inventory (spec p3/16 C2) | — |
| `support/slices.ts` | `forSlice` (../gate/README.md → Later-phase cases) | — |
| `support/vault.ts` | credentials, platform credentials, credential tests, leak checks | — |
| `support/waits.ts` | waiting runs and children, cancel, signals, time-wait and signal-wait flows | — |
| `support/webhooks.ts` | Standard Webhooks secrets and signatures, deliveries to the receiver | — |
| `tests/scheduled-jobs.spec.ts` | Playwright `request` spec | spec p3/01 §6 |
| `tests/flow-definitions.spec.ts` | Playwright `request` spec | spec p3/02 §6 |
| `tests/flow-runs.spec.ts` | Playwright `request` spec | spec p3/03 §6 |
| `tests/retention.spec.ts` | Playwright `request` spec | spec p3/04 §6 |
| `tests/credentials.spec.ts` | Playwright `request` spec | spec p3/05 §6 |
| `tests/record-tools.spec.ts` | Playwright `request` spec | spec p3/06 §6 |
| `tests/record-transaction.spec.ts` | Playwright `request` spec, kn-dev spec p10/02 (every case `forSlice('p10/02')`); written with the slice, not run on a stack yet | spec p10/02 R25, R26 |
| `tests/calendars.spec.ts` | Playwright `request` spec, kn-dev spec p10/20 (every case `forSlice('p10/20')`); written with the slice, not run on a stack yet | spec p10/20 R1–R24 |
| `tests/calculation-runs.spec.ts` | Playwright `request` spec, kn-dev spec p10/06. Set `CALC_ACCEPTANCE_KIND` and `CALC_ACCEPTANCE_SUBJECT` to a kind with a deterministic installed engine, a snapshot spec, and a readable subject's prefixed ID. The kind must allow an omitted as-of date and produce one result for that subject. Set `CALC_ACCEPTANCE_RESULT_COLLECTION` to its result collection with `run` and `person` lookups for the derived-row case. Set `CALC_ACCEPTANCE_DELETE_PIN=1` on a disposable tenant with `snapshots.min-age-before-delete-days=0` to check that a closed run holds its snapshot. | spec p10/06 R1, R5–R7, R10–R14, R21, R25, R30, R35 |
| `tests/record-triggers.spec.ts` | Playwright `request` spec | spec p3/07 §6 |
| `tests/wait-resume.spec.ts` | Playwright `request` spec | spec p3/08 §6 |
| `tests/event-triggers.spec.ts` | Playwright `request` spec | spec p3/09 §6 |
| `tests/email-step.spec.ts` | Playwright `request` spec | spec p3/10 §6 |
| `tests/notify-attachments.spec.ts` | Playwright `request` spec: `› P11.05 a report file by mail` (2 cases; `MAILPIT_URL`) | spec p11/05 R20–R26 |
| `tests/report-delivery.spec.ts` | Playwright `request` spec: `› P11.06 a report that arrives by itself` (4 cases; `MAILPIT_URL`, `MEMBER_TOKEN`) | spec p11/06 R7, R9, R13, R17–R19, R21, R22, R25 |
| `tests/report-tools.spec.ts` | Playwright `request` spec: `› P11.07 reports in flows` (5 cases; `MAILPIT_URL`, `MEMBER_TOKEN`) | spec p11/07 R2, R15–R18 |
| `tests/approvals.spec.ts` | Playwright `request` spec | spec p3/11 §6 |
| `tests/approvals-ui.spec.ts` | Playwright `request` and browser spec | spec p3/12 §6 |
| `tests/flow-designer.spec.ts` | Playwright browser spec (with `request` fixtures) | spec p3/13 §6 |
| `tests/script-step.spec.ts` | Playwright `request` and browser spec | spec p8/42 §6 (`forSlice('p8/42')`): the JavaScript step, its trial and its editor; one case needs `MEMBER_TOKEN`, one skips unless kn-mcp is installed in tenant A, two need `UI_*` |
| `tests/webhooks.spec.ts` | Playwright `request` spec | spec p3/14 §6 |
| `tests/git-connector.spec.ts` | Playwright `request` spec | spec p3/15 §6 |
| `tests/member-flow-launch.spec.ts` | Playwright `request` spec | spec p8/19 §6; makes its own profiles, users and PATs, so needs no `MEMBER_TOKEN`; its two kn-mcp cases skip unless kn-mcp is installed in tenant A (`../gate/fixtures.sh` from Phase 5) |
| `tests/documents.spec.ts` | Playwright `request` spec | spec p6/12 §6, and spec p6/18 §6 part A (seven cases, `forSlice('p6/18')`); relies on `acceptance/gate/fixtures.sh` and `scripts/stack-origin.sh` writing high platform values of `documents.generate.max-per-user-per-hour`, `…-per-tenant-per-hour` and `…-flow-per-tenant-per-hour` (spec p6/12 §7) |
| `tests/document-template-new.spec.ts` | Playwright browser spec | spec p6/17 R36, the document half (`forSlice('p6/12')`): the New page of document templates; needs `UI_*` |
| `tests/form-documents.spec.ts` | Playwright `request` spec | spec p6/17 §6 (`forSlice('p6/17')`): form documents through the public API; the signer is `MEMBER_TOKEN`; the limit cases also need `PLATFORM_TOKEN`; its `layouts` group (`forSlice('p8/45')`, spec p6/18 §6 part B) is the forms designed from scratch; leaves one kept record in a collection of its own behind each run (nothing shortens a kept document). The same high platform rates as `documents.spec.ts` |
| `tests/form-template-setup.spec.ts` | Playwright browser spec | spec p6/17 R36–R38 (`forSlice('p6/17')`): a PDF form made on the New page, and the editor's preview of a protected value; a form designed from scratch opens in its editor (`forSlice('p8/45')`); needs `UI_*` and the search index |

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/automation/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/automation/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/scheduled-jobs.spec.ts` | `core.flows.scheduled-jobs` |
| `tests/flow-definitions.spec.ts` | `core.flows.definitions`, `core.flows.step-catalog` |
| `tests/flow-runs.spec.ts` | `core.flows.engine`, `core.flows.executions`, `core.flows.schedule-triggers` |
| `tests/retention.spec.ts` | `core.flows.log-retention`, `identity.authorization-retention` |
| `tests/record-transition-tool.spec.ts` | `core.flows.record-transition` |
| `tests/credentials.spec.ts` | `core.tenancy.credentials-vault` |
| `tests/record-tools.spec.ts` | `core.flows.record-actions`, `core.flows.sql-query` |
| `tests/record-transaction.spec.ts` | `core.flows.record-transaction` |
| `tests/calendars.spec.ts` | `core.calendars.data`, `core.calendars.evaluate`, `core.calendars.schedules` |
| `tests/calculation-runs.spec.ts` | `core.calculations.runs`, `core.calculations.kinds` |
| `tests/record-triggers.spec.ts` | `core.flows.record-triggers` |
| `tests/wait-resume.spec.ts` | `core.flows.wait-resume` |
| `tests/event-triggers.spec.ts` | `core.flows.nats-triggers` |
| `tests/email-step.spec.ts` | `notify.email-alert-action` |
| `tests/notify-attachments.spec.ts` | `notify.email-attachments`, `core.reports.files` |
| `tests/report-delivery.spec.ts` | `core.reports.schedules`, `core.reports.copies`, `core.reports.alerts` |
| `tests/report-tools.spec.ts` | `core.reports.flow-tools` |
| `tests/approvals.spec.ts` | `core.approvals.processes`, `core.approvals.runtime` |
| `tests/approvals-ui.spec.ts` | `core.approvals.inbox` |
| `tests/flow-designer.spec.ts` | `core.flows.designer` |
| `tests/script-step.spec.ts` | `core.scripts.invoke-script-action` |
| `tests/webhooks.spec.ts` | `core.flows.webhook-triggers` |
| `tests/git-connector.spec.ts` | — |
| `tests/api-operations.spec.ts` | `external-data.call-api` |
| `tests/connectors.spec.ts` | `connectors.framework`, `connectors.oauth2-credential`, `connectors.request-log` |
| `tests/connectors-inbound.spec.ts` | `connectors.inbound` |
| `tests/bulk-jobs.spec.ts` | `dataops.bulk-jobs`, `dataops.csv-import`, `core.metadata.range-keys`, `dataops.mass-edit` |
| `tests/member-flow-launch.spec.ts` | `core.flows.member-launchable`, `mcp.user-automation-tools` |
| `tests/documents.spec.ts` | `documents.pdf-rendering`, `documents.templates`, `documents.template-editor`, `documents.generation`, `documents.layout-blocks` |
| `tests/document-template-new.spec.ts` | `documents.template-editor` |
| `tests/form-documents.spec.ts` | `documents.forms`, `documents.form-layouts`, `documents.e-signature` |
| `tests/form-template-setup.spec.ts` | `documents.forms`, `documents.form-layouts` |
