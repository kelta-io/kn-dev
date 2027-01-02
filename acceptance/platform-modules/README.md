# acceptance/platform-modules/ — Kelta Next platform modules, black-box

Playwright specs for Phase 5's platform modules ([`specs/p5/README.md`](../../specs/p5/README.md),
slices 12–18): kn-notify's tenant relay, suppression and feedback, kn-mcp and kn-observability, and
the CLI's API-level cases. Kelta Next only. Every case is declared with `forSlice('p5/NN')`
(`support/slices.ts`, a re-export of `../support/slices.ts`), so it is tagged `@p5-NN` and skips
until the stack under test has built that slice.

**Status (2026-11-17):** new with spec p5/17; slice p5/17 is built (its LGTM backends are in both
Phase 5 test overlays, `compose/lgtm.yaml`); slices p5/12's, p5/13's, p5/14's, p5/16's, p5/18's, p5/19's, p5/20's and p5/22's cases
were written with their specs. Slice p5/12 is built: its relay stand-in is in the all-in-one Phase 5
test stack (`compose/mailpit-relay.yaml`) and `../gate/env.sh kn-platform-modules` gives its cases
their variables; its cases have not run in a gate. Slice p5/14 is built (2026-11-18): kn-mcp is composed into `kn`, and `../gate/fixtures.sh` installs it on tenant A from `KN_PHASE=5` (on a split stack only once its image is pinned); its cases have not run in a gate. Slice p5/15 is built (2026-11-19, in review): kn-mcp's config tools on kn-core's delegated config engine; `mcp-config.spec.ts` has not run in a gate. Slice p5/16 is built (2026-11-19, in review): kn-mcp 1.2.0 adds the flow, approval, search and module-action tools, `fixtures.sh` upgrades an older install to the newest version, and the automation cases upgrade it too (`ensureLatest`). The Phase 5 gate lists it as
`kn-platform-modules` (`acceptance/gate/p5.yaml`, spec p5/23); no earlier gate does, so no earlier
gate's `cases:` count changes. `../gate/env.sh kn-platform-modules` gives every case its variables.

| File | Spec |
|---|---|
| `tests/files.spec.ts` | [p6/04](../../specs/p6/04-files-attachments.md) §6: kn-files attachments: create, presigned upload, complete, list, download link and delete; the parent's read and edit access; the tenant's size limit, allow-list and byte budget; cleanup on record and collection delete (28 cases) |
| `tests/public-media.spec.ts` | [p6/15](../../specs/p6/15-privacy-projections-public-media.md) B1–B9: native Guest admission, immutable upload proof, bounded sanitized derivatives, policy/generation fences, quotas, moderation and revocation; three browser cases verify the authorized review page, member denial and per-image batch decisions (14 cases). |
| `tests/observability.spec.ts` | p5/17: the request log, the request detail and the logs; tenant isolation of every telemetry read; the backends' `424`; four browser cases (35 cases) |
| `tests/metrics.spec.ts` | [p5/18](../../specs/p5/18-metrics-dashboards.md) §6: the metrics summary, series and endpoints over span metrics; tenant isolation of metric reads; the metrics store's `424`; the module's platform settings; five browser cases on the seeded dashboards (30 cases) |
| `tests/tenant-relay.spec.ts` | [p5/12](../../specs/p5/12-tenant-mail-relay.md) §6: the relay settings and login, which relay carries a tenant's mail, its failure codes, the login test (19 cases) |
| `tests/tenant-relay-ui.spec.ts` | p5/12: the relay page and its test send, in a browser (2 cases) |
| `tests/suppression.spec.ts` | [p5/13](../../specs/p5/13-suppression-unsubscribe-feedback.md) §6: the suppression list, the `SUPPRESSED` status and RFC 8058 one-click unsubscribe (16 cases) |
| `tests/ses-feedback.spec.ts` | [p5/13](../../specs/p5/13-suppression-unsubscribe-feedback.md) §6: SES bounce and complaint feedback through the SNS fixture (21 cases) |
| `tests/mcp.spec.ts` | [p5/14](../../specs/p5/14-mcp.md) §6: kn-mcp's Streamable HTTP transport, bearer tokens and the install, the record and schema tools as the caller, the docs and collection resources (31 cases); and `› OAuth` ([p8/07](../../specs/p8/07-mcp-oauth-discovery.md) §6, `forSlice('p8/07')`): the endpoint's challenge, its protected-resource metadata and a URL client's resource token calling tools (6 cases); and `› 2026-07-28` ([p8/12](../../specs/p8/12-mcp-2026-07-28.md) §6, `forSlice('p8/12')`): the 2026 protocol era beside the 2025 one: the era decision, the envelope checks, `server/discover`, the result envelope, `subscriptions/listen`, and an install held at an earlier version (17 cases; its `beforeAll` upgrades the install to the newest version, and the held-install case skips unless a version before 1.11.0 is listed for tenant B); and `› load bounds` ([p8/21](../../specs/p8/21-mcp-load-bounds.md) §6, `forSlice('p8/21')`): one caller past `max-in-flight-per-caller` is `429` with `Retry-After` (1 case) |
| `tests/mcp-automation.spec.ts` | [p5/16](../../specs/p5/16-mcp-automation-tools.md) §6: kn-mcp's flow, approval, search and module-action tools as the caller, and the direct action call's refusals (20 cases) |
| `tests/mcp-view.spec.ts` | [p8/08](../../specs/p8/08-mcp-view-app.md) §6: kn-mcp's view app over the API: `show_view` and `view_request` in the catalog, the definition check (R3), the result (R4), the resource `ui://kn-mcp/view`, and the relay's admission, answers and bounds (R13–R16; 43 cases), and [p8/11](../../specs/p8/11-view-check-gaps.md)'s three `show_view` refusals (R1–R3, `forSlice('p8/11')`); and `› P11.03 kn-mcp shows reports` ([p11/03](../../specs/p11/03-ai.md) R6–R8, `forSlice('p11/03')`, 1 case) |
| `tests/mcp-saved-views.spec.ts` | [p8/10](../../specs/p8/10-mcp-saved-views.md) §6: saved views and record pages over JSON-RPC: `show_view {view}`'s listing (R9) and answers (R10, R11), `show_record` (R12), and a delegated token's `renderUiView` (K3) through the module fixture (17 cases) |
| `tests/mcp-saved-views-ui.spec.ts` | [p8/10](../../specs/p8/10-mcp-saved-views.md) §6: the View in p8/08's test host draws a record page read-only, its tabs, links through `ui/open-link`, the read-only toast and the caption (R12, R14–R19; 12 cases) |
| `tests/mcp-view-authoring.spec.ts` | [p8/17](../../specs/p8/17-mcp-view-authoring.md) §6: kn-mcp view authoring over JSON-RPC: `describe_config_type ui-views` answers the view language (R1), a missing member named at its pointer (R3), `describe_view_components` and `kn://components` / `kn://components/{key}` by catalog and caller (R4, R5), a model's `kn.record-list` refused its row actions (R18), and `show_record {…, definition}`'s draft: the result, its bounds, its check and its reads (R19–R22, K5) (20 cases; the max-result-bytes case skips when the tenant's index is not over the setting's 64 KiB minimum, and the member cases without `MEMBER_TOKEN`) |
| `tests/mcp-view-authoring-ui.spec.ts` | [p8/17](../../specs/p8/17-mcp-view-authoring.md) §6: the View in p8/08's test host draws `kn.record-list` read-only, links its rows on a saved view only, and draws a draft inert and unlinked under its own caption and toast (R17, R21; 6 cases) |
| `tests/mcp-fast-path.spec.ts` | [p8/37](../../specs/p8/37-mcp-fast-path.md) §6 (`forSlice('p8/37')`): what a call sees with a kept catalog (names filtered by permission, two callers in turn, a new collection, a revoked read), `view_open`'s listing, bounds, checks and answers, and the compact `describe_collection` (16 cases; the member cases skip without `MEMBER_TOKEN`) |
| `tests/mcp-fast-path-ui.spec.ts` | [p8/37](../../specs/p8/37-mcp-fast-path.md) §6 R19a, R19b: the View in p8/08's test host draws a 12-source view from one `view_open`, and through relays with `max-view-open-reads` 0 (2 cases) |
| `tests/mcp-tool-list.spec.ts` | [p8/41](../../specs/p8/41-mcp-small-tool-list.md) §6 (`forSlice('p8/41')`): kn-mcp's two addresses, their tools and refusals, the size of a listed tool, `describe_tool`, a refused argument's pointers, and the 48 KB bound on what a model reads (20 cases; the member cases skip without `MEMBER_TOKEN`) |
| `tests/mcp-view-ui.spec.ts` | [p8/08](../../specs/p8/08-mcp-view-app.md) §6 R23: the view app in a test page that plays the MCP Apps host under the recorded Claude Desktop policy: it draws, refuses a tool without `app` visibility, shows its error state, and the extension's default CSP; and `› P8.21` ([p8/21](../../specs/p8/21-mcp-load-bounds.md) §6, `forSlice('p8/21')`): a View whose host echoes its size changes opens once (1 case) |
| `tests/mcp-admin.spec.ts` | [p8/06](../../specs/p8/06-mcp-admin-read-plan.md) §6: kn-mcp's admin reads through read-only delegated permissions (system collections, kn-identity's grant and delivery-work reads), the delegated refusals, plan-tier drafts and the consent (13 cases, two of them R7's kn-observability reads through `delegatedCallers` routes) |
| `tests/cli-approve.spec.ts` | [p8/06](../../specs/p8/06-mcp-admin-read-plan.md) §6: a person carries out an operation plan with `Kn-Operation-Plan` on their session: module and config bases, the sandbox refresh, every `PLAN_MISMATCH` reason, kn-identity's reported outcome, the audit, and the person's own authority (11 cases) |
| `tests/mcp-operations.spec.ts` | [p8/05](../../specs/p8/05-mcp-operation-tools.md) §6: kn-mcp's generated operation tools as the caller: the catalog by toolset and gate, record history, revert and aggregate, approval decisions, flow cancel and signals, documents and checks, the member's own rows, and the toolsets setting (17 cases, three of them C9's kn-files reads through `delegatedCallers` routes); and `› P8.09 kn-mcp metrics toolset` ([p8/09](../../specs/p8/09-metrics.md) §6, `forSlice('p8/09')`): the four metric tools, results and definitions as the caller and under the delegated meet, `list_records` on `metrics`, a stored `operation-toolsets` value and `kn://docs/metrics` (7 cases); and `› P11.01 kn-mcp reports toolset` ([p11/01](../../specs/p11/01-report-engine.md) R47, `forSlice('p11/01')`, 1 case); and `› P11.03 kn-mcp makes reports` ([p11/03](../../specs/p11/03-ai.md) R1, R2, R4, R5, K3, `forSlice('p11/03')`, 3 cases) |
| `tests/mcp-config.spec.ts` | [p5/15](../../specs/p5/15-mcp-config-tools.md) §6: kn-mcp's configuration tools as the caller: config types and items, plan and apply, the delegated engine's refusals and approvals, tenant isolation, export, seed records and the configuration docs (22 cases); and `› P8.09 metrics through the config tools` ([p8/09](../../specs/p8/09-metrics.md) R5, `forSlice('p8/09')`): `plan_config` shows `METRIC_INVALID` with pointers (1 case) |
| `tests/cli.spec.ts` | [p5/19](../../specs/p5/19-kn-cli-foundation.md) §6: sign-in, profiles, the credential store, refresh, sign-out, the `api` command, the served binaries and self-update (32 cases) |
| `tests/cli-commands.spec.ts` | [p5/21](../../specs/p5/21-cli-records-flows-admin.md) §6: the record commands generated from collection definitions, flow runs, tokens, users, quotas, audit, platform commands and the shared refusals (21 cases) |
| `tests/cli-reports.spec.ts` | [p11/07](../../specs/p11/07-everywhere.md) §6: `kelta reports list`, `run`, `export` and `check` through the served binary, and the exit codes (2 cases) |
| `tests/config-items.spec.ts` | [p5/20](../../specs/p5/20-cli-config-commands.md) §6: the plan/apply engine's items form and merge deletes (17 cases) |
| `tests/cli-config.spec.ts` | [p5/20](../../specs/p5/20-cli-config-commands.md) §6: `kelta config <type> list\|get\|schema\|apply\|delete` through the served binary (15 cases) |
| `tests/cli-agent.spec.ts` | [p5/22](../../specs/p5/22-cli-agent-ergonomics.md) §6: `manifest`, `docs`, `mcp serve`, `mcp install` and `sdk types` through the served binary (20 cases); and [p8/41](../../specs/p8/41-mcp-small-tool-list.md) R29's `mcp serve --admin` (1 case) |
| `tests/token-snippet.spec.ts` | [p5/22](../../specs/p5/22-cli-agent-ergonomics.md) §6: the created-token dialog's "use with an MCP client" snippet, in a browser (2 cases) |

## Environment

As [`support/api.ts`](support/api.ts) documents: `API_BASE_URL` and `API_TOKEN` (a tenant A admin
without the platform-admin grant), optionally `MEMBER_TOKEN` and `API_PAT` (that admin's PAT; the PAT cases skip without it), and
`KN_PHASE` / `KN_SLICES` (`support/slices.ts`).

The tenant relay cases (spec p5/12) also read, as [`support/relay.ts`](support/relay.ts)
documents:

- `RELAY_TENANT_BASE_URL` and `RELAY_TENANT_TOKEN`: a tenant no other case writes (the gate's
  `gate-relay`, bootstrapped by `../gate/fixtures.sh` from `KN_PHASE=5`) and its admin. The cases
  set and clear its relay settings in order, and clear them at the end.
- `MAILPIT_URL`: the platform relay's Mailpit API. `RELAY_MAILPIT_URL`: the relay stand-in's
  (`mailpit-relay`, spec p5/12 → The relay stand-in), with `RELAY_USERNAME` and `RELAY_PASSWORD`,
  its test-only login, and optionally `RELAY_HOST`, `RELAY_PORT`, `RELAY_BLOCKED_HOST` and
  `MAIL_TIMEOUT_MS`. A case fails without a required variable, never skips.

The observability cases (spec p5/17) and the metrics cases (spec p5/18, [`support/metrics.ts`](support/metrics.ts): they wait up to 150 s for span metrics, and set `observability.metrics.query-url` in the backend case) also read, as
[`support/observability.ts`](support/observability.ts) documents:

- `TENANT_B_BASE_URL` and `TENANT_B_TOKEN` (a second tenant's admin): the cross-tenant cases skip
  without both.
- `PLATFORM_BASE_URL` and `PLATFORM_TOKEN` (a platform admin's session): the backend case writes
  the platform settings `observability.traces.query-url` and `observability.logs.query-url`,
  restores them, and skips without both.

The stack's services export to the LGTM backends of the Phase 5 test overlays
(`compose/overlays/p5.test.yaml`, `compose/overlays/split.p5.test.yaml`, both including `compose/lgtm.yaml`), and
`scripts/stack-origin.sh` with `KN_PHASE=5` (which `../gate/fixtures.sh` runs) sets the backend
URLs (spec p5/17 C32). A case finds its own request by the `X-Request-Id`
the edge answered with and waits up to 90 s for its telemetry.

The suppression and SES feedback cases (spec p5/13) read `TENANT_B_BASE_URL` and `TENANT_B_TOKEN`
as above (their cross-tenant cases skip without both), and, as [`support/mail.ts`](support/mail.ts)
documents, `MAILPIT_URL` (the stack's Mailpit API, required by the mail cases) and `MAIL_TIMEOUT_MS`.
The feedback cases run the SNS fixture ([`support/sns-fixture.ts`](support/sns-fixture.ts)):
`SNS_FIXTURE_HOST` (default `sns-fixture`), `SNS_FIXTURE_PORT` (default `8444`), `SNS_FIXTURE_BIND`
and `SNS_FIXTURE_CERTS`. The stack must reach the worker by that name and trust the fixture's
test-only CA, and its platform settings must list the fixture (`net.egress.allowed-hosts`,
`notify.feedback.ses.cert-hosts`, `notify.feedback.ses.cert-subjects`): spec p5/13 Annex B has the
Phase 5 test overlays and `fixtures.sh` (`KN_PHASE=5`) do that, and the implementer adds the
certificates.

The browser cases read, as [`support/browser.ts`](support/browser.ts) documents, `UI_BASE_URL`,
`UI_TENANT_SLUG`, `UI_USERNAME` and `UI_PASSWORD` (the `API_TOKEN` user) and `UI_SECURE_ORIGINS`,
and take `test` from `support/browser.ts`, whose context registers every authentication secret it
sends or receives.

The CLI cases (spec p5/19; [`support/cli.ts`](support/cli.ts) documents each variable) read
`API_BASE_URL` (tenant A's base URL, `<edge origin>/<slug>`), `UI_USERNAME` and `UI_PASSWORD`
(tenant A's admin, ACTIVE, INTERNAL, with a password, no platform-admin grant; the cases sign them in
on the issuer's own page), `OIDC_ISSUER_BASE` (the stack's `KELTA_AUTH_ISSUER_URI`) and, optionally,
`KN_CLI_PINNED_FILES` (the distribution's pin of the CLI files as JSON,
`python3 scripts/distribution.py get services.kn-cli.files`; its one case skips without it). They
download the binary for the runner's target from the stack's `/cli/` and run it, so they test the
build the stack serves. The runner must reach the issuer as the CLI does, and the browser's redirect
to `127.0.0.1:<port>` must reach the CLI on the same machine. Each case uses its own config
directory with `KN_CREDENTIAL_STORE=file`; no case touches your own `kelta` profiles. Every token the
CLI stores and every PAT a case mints is registered with the run's secret inventory too.

The kn-mcp OAuth cases (spec p8/07, `tests/mcp.spec.ts › OAuth`, [`support/mcp-oauth.ts`](support/mcp-oauth.ts))
read `API_BASE_URL` and `API_TOKEN`, `OIDC_ISSUER_BASE` (tenant A's issuer is `<base>/<slug>`) and
`UI_USERNAME` / `UI_PASSWORD` (the `API_TOKEN` user, who signs in with a URL client). Their
`beforeAll` upgrades tenant A's kn-mcp install to 1.6.0 or later (its route sets `oauthResource`)
through the admin's plan and apply when it is older; one case disables and enables the install. The
URL client's document comes from the client document host `client-docs.test`
(`compose/overlays/p8.test.yaml`; acceptance/auth's README lists its documents), which the stack lists in
`identity.client-metadata-documents.private-hosts`. Run them with
`KN_PHASE=8 KN_SLICES=p8/07 npx playwright test tests/mcp.spec.ts` on a Phase 5 or 6 test stack
with `compose/overlays/p8.test.yaml` layered last.

The CLI command cases (spec p5/21) read the same variables, and also `API_TOKEN` (tenant A's admin,
which makes their collection, flow and user fixtures and connects through `KN_BASE_URL` and
`KN_API_TOKEN`), `MEMBER_TOKEN` and `TENANT_B_BASE_URL` / `TENANT_B_TOKEN` (their refusal cases
skip without them), and `PLATFORM_BASE_URL` / `PLATFORM_TOKEN` as the observability cases do (the
platform case skips without both; it creates a tenant and decommissions it at the end).

The `kelta config` cases (spec p5/20, `tests/cli-config.spec.ts`) read the same variables and share
one browser sign-in per worker. The items-form cases (`tests/config-items.spec.ts`) read `API_BASE_URL`
and `API_TOKEN` (a session, so a destructive apply needs no approval), and optionally `API_PAT` (its
case skips without it). The member case makes its own user: a profile with `API_ACCESS` and
`VIEW_SETUP` only, a user on it and a PAT the admin mints for it; it deactivates the user and removes
the profile at the end. The package-row case deletes one of core's seeded profiles, which every tenant
has. Both write global picklists, collections and the tenant setting `edge.cors.allowed-origin-patterns`
named or valued for the run, and remove them.

The agent-ergonomics cases (spec p5/22, `tests/cli-agent.spec.ts`) read the same variables as the CLI
command cases and give each run its own `HOME` (a temporary directory), so `kelta mcp install` never
writes a real MCP client's configuration; one case puts a stand-in `claude` on `PATH`. Its MCP cases,
and the browser snippet cases (`tests/token-snippet.spec.ts`, which read the `UI_*` variables), install
kn-mcp on tenant A as the kn-mcp cases do; the snippet cases revoke the tokens they mint.

**Run secrets (spec p3/16 C2).** Every bearer token, the sign-in password, the relay login's password
and the observability cases' query-string canary are registered with the gate run's secret inventory through
[`support/run-secrets.ts`](support/run-secrets.ts), so the gate's scan finds any of them in the
run's retained output.

The kn-mcp cases (spec p5/14) read `API_TOKEN`, `MEMBER_TOKEN` (a Standard User; the member cases
skip without it) and `TENANT_B_BASE_URL` / `TENANT_B_TOKEN` (the cross-tenant cases skip without
them). They mint and revoke their own personal access tokens, install kn-mcp on tenant A when
`fixtures.sh` has not, and restore the install's enabled flag and settings when they change them.
The configuration cases (spec p5/15) upgrade that install to the newest kn-mcp version first (its
setup grants are a consent widening) and remove every item they write.

kn-mcp has two addresses (spec p8/41): the suites call a setup tool with `onAdmin(…)` of
[`support/mcp.ts`](support/mcp.ts), and everything else at the user address.

The kn-mcp automation cases (spec p5/16) upgrade the install to the newest kn-mcp version first (its `MANAGE_WORKFLOWS` and `directActions` grants are a consent widening), read `API_TOKEN` and `MEMBER_TOKEN` (a Standard User; the
member cases skip without it, and the approval cases then use a self-approved process). They make
their own flows, approval process and searchable scratch collection, cancel their approval requests
and remove all of them at the end, and restore the install's settings.

```bash
cd acceptance/platform-modules && npm ci && KN_PHASE=5 KN_SLICES=p5/17 npx playwright test
KN_PHASE=5 KN_SLICES=p5/14 npx playwright test tests/mcp.spec.ts
KN_PHASE=5 KN_SLICES=p5/16 npx playwright test tests/mcp-automation.spec.ts
KN_PHASE=8 KN_SLICES=p8/05 npx playwright test tests/mcp-operations.spec.ts
KN_PHASE=8 KN_SLICES=p8/08 npx playwright test tests/mcp-view.spec.ts tests/mcp-view-ui.spec.ts
KN_PHASE=8 KN_SLICES=p8/10 npx playwright test tests/mcp-saved-views.spec.ts tests/mcp-saved-views-ui.spec.ts
KN_PHASE=8 KN_SLICES=p8/17 npx playwright test tests/mcp-view-authoring.spec.ts tests/mcp-view-authoring-ui.spec.ts
KN_PHASE=8 npx playwright test --workers=1 --grep "@p8-08|@p8-10|@p8-11|@p8-17|@p8-37"   # gate list p8.yaml, kn-mcp-views
KN_PHASE=8 npx playwright test --workers=1 --grep @p8-12                          # gate list p8.yaml, kn-mcp-transport
KN_PHASE=8 npx playwright test --workers=1 --grep "@p8-05|@p8-09"                # gate list p8.yaml, kn-mcp-operations
KN_PHASE=8 npx playwright test --workers=1 --grep @p8-06                          # gate list p8.yaml, kn-mcp-admin
KN_PHASE=8 npx playwright test --workers=1 --grep @p8-07                          # gate list p8.yaml, kn-mcp-oauth
KN_PHASE=8 KN_SLICES=p8/09 npx playwright test tests/mcp-operations.spec.ts tests/mcp-config.spec.ts --grep @p8-09
KN_PHASE=8 KN_SLICES=p8/05,p8/06 OIDC_ISSUER_BASE=http://localhost:8080/auth npx playwright test tests/mcp-admin.spec.ts tests/cli-approve.spec.ts
KN_PHASE=8 KN_SLICES=p8/41 npx playwright test tests/mcp-tool-list.spec.ts
KN_PHASE=5 KN_SLICES=p5/14,p5/15 npx playwright test tests/mcp-config.spec.ts
KN_PHASE=5 KN_SLICES=p5/13 MAILPIT_URL=http://localhost:8025 npx playwright test tests/suppression.spec.ts tests/ses-feedback.spec.ts
npx playwright install chromium   # the CLI cases' sign-in browser
KN_PHASE=5 KN_SLICES=p5/19 OIDC_ISSUER_BASE=http://localhost:8080/auth npx playwright test tests/cli.spec.ts
KN_PHASE=6 KN_SLICES=p6/04 npx playwright test tests/files.spec.ts --workers=1
npm run typecheck
```

The kn-mcp admin and plan cases (spec p8/06, `tests/mcp-admin.spec.ts`, `tests/cli-approve.spec.ts`) read
`API_TOKEN` (a session: a plan is carried out only on `amr: oidc`), `MEMBER_TOKEN` (a Standard User's session;
the actor and own-authority cases skip without it) and `OIDC_ISSUER_BASE` (kn-identity's routes on tenant A's
issuer, [`support/plans.ts`](support/plans.ts)). A raw delegated token, where kn-mcp makes no call a case needs, comes
from a fixture module installed in tenant A ([`support/delegated.ts`](support/delegated.ts), acceptance/modules'
module fixture: `MODULE_FIXTURE_*`, the fixture's test-only CA trusted and `module-fixture:8443` in
`net.egress.allowed-hosts`, as `../gate/fixtures.sh` sets from `KN_PHASE=4`). The cases make and remove their own
users, connected app, scratch collection, profile, fixture modules and sandbox; one grants Standard User
`MANAGE_USERS` for the length of the case and removes it. `kelta approve` itself needs a terminal (spec R13), so the
cases send what it sends after its confirmation; its own steps are kn-cli's unit tests.

The kn-files cases (spec p6/04) run against a Phase 6 test stack (`compose/overlays/p6.test.yaml` or
`compose/overlays/split.p6.test.yaml`, [`stacks.md`](../../.claude/docs/stacks.md)) whose store is MinIO
(`compose/minio.yaml`), after `../gate/fixtures.sh` with `KN_PHASE=6` has written the
`files.store.*` settings, the store's platform credential and tenant A's `kn-files-sweep` every
minute. They read `API_BASE_URL` and `API_TOKEN` (tenant A's admin), `MEMBER_TOKEN` (a Standard User; the
access cases skip without it), `TENANT_B_BASE_URL` / `TENANT_B_TOKEN` (the cross-tenant case) and
`PLATFORM_BASE_URL` / `PLATFORM_TOKEN` (the ceiling, budget and link-lifetime cases change platform
settings and restore them). The upload and download links go straight to the store's public
endpoint, `http://store.localhost:9000` on this machine, so the runner must reach it. The file
changes platform settings: run it alone (`--workers=1`). The cleanup cases wait up to 200 s each
for the record-delete consumer or the sweep.

The p6/15 group uses the same disposable store with a separate opt-in public-media policy and
isolated synthetic PNG uploads. It restores protected tenant settings and deletes its synthetic
collections. The three review cases use the standard administrator and member browser fixtures;
`UI_MEMBER_USERNAME` and `UI_MEMBER_PASSWORD` are supplied by the gate. The checked group runs
only once the candidate includes the approved native Files manifest. Every paired run also includes
the Files prerequisite group.

## Smoke probes (kn-dev spec p5/23 C10, C11)

Two gate probes, not Playwright cases, run the shipped clients against the gate stack
(`../gate/p5.yaml`: `kn-cli-smoke` 8, `kn-mcp-smoke` 6; `../gate/env.sh` gives their variables):

- **`cli-smoke.sh`**: downloads `kelta-linux-x64` from the stack's `/cli/` (the edge's route to
  `kn-cli`), checks its size and SHA-256 against `KN_CLI_PINNED_FILES` (the pin, by content),
  signs in with `auth login --with-token` (`CLI_PAT`, registered as a secret first, given on stdin),
  with `KN_CREDENTIAL_STORE=file` and its own `HOME` under `WORK_ROOT`, then runs `config permissions
  list`, `records list users`, `flow-runs list`, `audit events` and `docs` with `--output json`, and
  `auth logout`. One `PASS` per step.
- **`mcp-smoke.sh`** (`mcp-smoke.mjs`, the official `@modelcontextprotocol/sdk`, pinned in this
  package's lockfile): over Streamable HTTP at `$API_BASE_URL/modules/kn-mcp` as tenant A's admin,
  `initialize` (revision 2025-11-25), `tools/list` (`list_collections`), `tools/call
  list_collections`, `resources/list` (`kn://collections`); then as its own disposable Standard
  User (`MCP_SMOKE_TOKEN`, fixtures.sh's `gate-mcp-smoke` user, never kn-auth's session user) a
  delegated `tools/call`, the admin sets that user `INACTIVE`, and a second call is refused. One
  `PASS` per step.

The gate tooling tests stub both (`../gate/test/cli-smoke.test.mjs`, `mcp-smoke.test.mjs`);
`../gate`'s `npm test` installs this package first when the SDK is missing (its `pretest`).

## Inventory rows

Row ids from [`kn-dev/inventory/features.yaml`](https://github.com/kelta-io/kn-dev/blob/main/inventory/features.yaml)
on main. Test paths are relative to `acceptance/platform-modules/`; kn-dev's `extract_acceptance.py`
reads this table as `kn-dev:acceptance/platform-modules/<test>`.

| Test | Inventory rows |
|---|---|
| `tests/public-media.spec.ts` | `files.public-media` |
| `tests/files.spec.ts` | `files.attachments` |
| `tests/files-store-loss.spec.ts` | `files.attachments` |
| `tests/observability.spec.ts` | `observability.request-log`, `observability.log-viewer`, `observability.platform-telemetry` |
| `tests/metrics.spec.ts` | `observability.metrics-api`, `observability.overview`, `observability.endpoint-performance`, `observability.error-dashboard`, `observability.settings` |
| `tests/suppression.spec.ts` | `notify.suppression-unsubscribe` |
| `tests/ses-feedback.spec.ts` | `notify.ses-feedback`, `notify.suppression-unsubscribe` |
| `tests/cli.spec.ts` | `cli.auth-profiles`, `cli.distribution` |
| `tests/mcp.spec.ts` | `mcp.transport`, `mcp.user-record-tools`, `mcp.resources`, `mcp.oauth-discovery`, `mcp.view-app` |
| `tests/mcp-automation.spec.ts` | `mcp.user-automation-tools`, `mcp.user-search-tools` |
| `tests/mcp-fast-path.spec.ts` | `mcp.transport`, `mcp.user-record-tools`, `mcp.operation-tools`, `mcp.user-automation-tools`, `mcp.user-search-tools`, `mcp.view-app` |
| `tests/mcp-fast-path-ui.spec.ts` | `mcp.view-app` |
| `tests/mcp-operations.spec.ts` | `mcp.operation-tools` |
| `tests/mcp-tool-list.spec.ts` | `mcp.operation-tools`, `mcp.view-app`, `mcp.admin-read`, `mcp.admin-package-tools`, `mcp.user-record-tools` |
| `tests/mcp-view.spec.ts` | `mcp.view-app` |
| `tests/mcp-view-ui.spec.ts` | `mcp.view-app` |
| `tests/mcp-saved-views.spec.ts` | `mcp.view-app` |
| `tests/mcp-saved-views-ui.spec.ts` | `mcp.view-app` |
| `tests/mcp-view-authoring.spec.ts` | `mcp.view-app` |
| `tests/mcp-view-authoring-ui.spec.ts` | `mcp.view-app` |
| `tests/mcp-operations.spec.ts` › P8.09 kn-mcp metrics toolset | `core.query.metrics`, `mcp.agent-parity` |
| `tests/mcp-operations.spec.ts` › P11.01 kn-mcp reports toolset | `core.query.reports`, `mcp.agent-parity` |
| `tests/mcp-operations.spec.ts` › P11.02 kn-mcp saved reports | `core.reports.sharing`, `mcp.agent-parity` |
| `tests/mcp-operations.spec.ts` › P11.06 kn-mcp drafts a schedule | `core.reports.schedules`, `mcp.reports`, `mcp.agent-parity` |
| `tests/mcp-config.spec.ts` › P8.09 metrics through the config tools | `core.query.metrics` |
| `tests/mcp-admin.spec.ts` | `mcp.admin-read`, `identity.delegated-read`, `mcp.operation-plans`, `mcp.agent-parity` |
| `tests/cli-approve.spec.ts` | `mcp.operation-plans` |
| `tests/mcp-config.spec.ts` | `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`, `mcp.admin-package-tools` |
| `tests/cli-commands.spec.ts` | `cli.record-commands`, `cli.flow-commands`, `cli.admin-commands` |
| `tests/cli-reports.spec.ts` | `cli.reports` |
| `tests/config-items.spec.ts` | `cli.schema-commands`, `cli.ui-commands` |
| `tests/cli-config.spec.ts` | `cli.schema-commands`, `cli.ui-commands` |
| `tests/cli-agent.spec.ts` | `cli.agent-ergonomics` |
| `tests/token-snippet.spec.ts` | `cli.agent-ergonomics` |
| `tests/tenant-relay.spec.ts` | `notify.tenant-email-settings` |
| `tests/tenant-relay-ui.spec.ts` | `notify.tenant-email-settings` |
