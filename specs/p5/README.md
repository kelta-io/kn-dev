# Phase 5 — Platform modules

Scope and gate: `ROADMAP.md` → Phases → Phase 5. Every slice below gets its spec from
[`../_template.md`](../_template.md) just before it is built (extractor ≠ implementer). Inventory
rows are the 47 `target.phase: 5` rows of `inventory/features.yaml`. Each maps to exactly one slice
below, or is moved out with its reason (→ Rows moved out). Each row's `planned: slice p5/<n>`
note names its slice. The two rows moved out (Q2, Q3) are `later` rows.

**Status (2026-12-30):** ✅ Complete. Slices 01–23 are built; the [formal gate](https://github.com/kelta-io/kn-dev/actions/runs/52630593919)
passed both fresh runs on each topology. See the [gate evidence](../../reports/p5-gate.json)
and [parity report](../../reports/p5-parity.md) for the exact tested release and 169 green rows per topology. Slice list approved by Craig (2026-11-14), with Q1–Q6 decided as recommended
(→ Decisions). Craig's instruction of 2026-11-17,
"approve everything and continue on the plan", approves the Phase 5 specs as they are written
(each spec's status line quotes it). Security PRs still follow rule 10 as written (Q5): Craig's
GitHub review, never auto-merge. Legend of the Spec column: ⚪ not specced, 🟡 spec reviewed,
🔵 building, ✅ built (the merged PRs).

**Scope.** Today's platform-module jobs, each with the simplest design that does the job:

- **Sign-in, complete.** Tenants choose their sign-in methods. Users sign in with an external
  OIDC identity provider and are provisioned on first sign-in. Users recover a forgotten
  password and verify their email. Tenants set a password policy. Users enrol a second factor.
  Portal users sign in with a magic link, on the hosted page or from the tenant's own frontend,
  and may sign themselves up. Tenants register connected apps, which get tokens by
  `client_credentials` or by the code flow with a consent screen.
- **kn-notify, complete.** A tenant sends through its own mail relay. Recipients unsubscribe in
  one click. Bounces and complaints suppress an address.
- **kn-mcp.** An agent operates a tenant through MCP: records, schema and configuration, flows,
  approvals, search and module actions. Its tools are generated from metadata.
- **kn-observability.** A tenant admin reads their tenant's request log, logs, metrics and error
  and performance dashboards.
- **kn-cli.** A developer or agent operates a tenant from the terminal, with the same generated
  surface.

Phase 5 builds on what exists:

- kn-identity's OP (specs p1/09a, p1/09b): the code flow with PKCE, refresh rotation, revocation,
  sessions, claim links, its outbox, and the OIDF plans that run nightly.
- Invites and admin resets (spec p2/17).
- The credentials vault (spec p3/05).
- The v2 module host (specs p4/01–p4/14): service principals, signed calls, module routes with
  SSE, module UI, `kn-module` and `kn-conformance`.
- kn-notify on v2 (spec p4/07).

**What production uses** (inventory `usage`, prod aggregates):

| Job | Usage |
|---|---|
| OIDC federation | 28 tenants, 29 providers |
| JIT provisioning | 36,303 identity lookups in 30 days |
| MCP | 3,006 requests in 30 days |
| Metrics API | 7,505 requests in 30 days |
| Request log, log viewer | 71 and 26 requests in 30 days |
| Connected apps | 4 tenants, 325 rows |
| Magic-link portal sign-in | 5 tenants, 183 tokens |
| Headless portal API | 80 requests in 30 days |
| Password policy | 1 tenant |
| MFA, SMS OTP, consent, SAML | 0 enrolled users, 0 codes, 0 consents, 0 SAML IdPs |

The draft-decided rows (`decisionSource: draft`: MFA, MFA admin, SMS OTP, consent, forgot
password, email verification, bot challenge, password policy, SAML logout) carry "Security
baseline: Craig re-decides it". Q3 and Q2 are that decision.

**Gate:** every Phase 1–4 suite again, plus:

- the new suites `acceptance/auth/` (Phase 5 identity) and `acceptance/platform-modules/`
  (kn-notify, kn-mcp, kn-observability);
- OIDF conformance against the gate stack's issuer: the code flow with PKCE, refresh,
  RP-initiated logout and configuration plans;
- `client_credentials` cases (the OIDF OP plans have none);
- `kn-conformance` against kn-mcp and kn-observability;
- `kn-cli` and `kn-mcp` smoke probes.

All of it green twice in a row on **both** topologies, from fresh volumes, on one pinned
`distribution.yaml` (→ The gate). SAML interop is in the gate only if Q2 keeps SAML.

## Slices

| # | Slice | Repo | Inventory rows | Depends on | Spec |
|---|---|---|---|---|---|
| 01 | Delegated tokens (security): a module acts for the calling user only through a delegated token. Core asks kn-identity for it with a grant request, as for principal tokens (spec p4/02 C22). The token is short-lived and has the RFC 8693 shape: `sub` is the user, and `act.sub` is the install's service principal. Its authority is the user's grants intersected with the install's consented grants. A module route declares `actsFor: caller` in `module-routes.json`, and the install's consent shows it. The edge and core accept the token, and audit names both actors. The user's revocation ends it. `kn-module` hands the token to the handler. The user's own token never reaches the module (spec p4/06 R5). | kn-identity, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev | — (kn-mcp needs it; design call 7) | — | [✅ Built](01-delegated-tokens.md) ([#631](https://github.com/kelta-io/kn-dev/pull/631)). Amendment C22–C28 (2026-12-13, 🟡 built in [#1066](https://github.com/kelta-io/kn-dev/pull/1066), awaiting review; review findings R1–R11 adopted): an acting `http` route that declares `principal: true` also gets the install's principal token (`Kn-Principal-Token`, bound by `pth`, `RouteCall::principal()` in kn-sdk-rust `v0.47.0`), Craig's decision for p9/11 R42–R43 |
| 02 | Sign-in methods and tenant sign-in pages (security). `auth-methods` becomes a tenant config type: which methods a tenant offers (password, magic link, each OIDC provider), in what order, and the MFA rule per profile. kn-identity renders the sign-in page from it, themed with the tenant's theme (spec p2/23), with the identity message templates per tenant (reset, verification, magic link, MFA). Today's page has fixed buttons and no tenant branding. | kn-identity, kn-core, kn-protocol, kn-notify, kn-dev | — (foundation for 03, 05, 06, 10; ROADMAP → Catalogs) | — | [✅ Built](02-sign-in-methods.md) ([kn-protocol#230](https://github.com/kelta-io/kn-protocol/pull/230), [kn-protocol#231](https://github.com/kelta-io/kn-protocol/pull/231), [kn-core#266](https://github.com/kelta-io/kn-core/pull/266), [kn-identity#89](https://github.com/kelta-io/kn-identity/pull/89), [kn-notify#67](https://github.com/kelta-io/kn-notify/pull/67), [kn-sdk-rust#90](https://github.com/kelta-io/kn-sdk-rust/pull/90)) |
| 03 | Password recovery and email verification (security). Forgot password: `202` whatever the address, a one-time link mailed through the notify port (spec p4/07), reset under the password rules, and the user's other sessions end with their refresh tokens revoked (spec p1/09b). Email verification links. Both use the one link machinery (design call 3). | kn-identity, kn-core, kn-notify, kn-shell, kn-protocol, kn-dev | `identity.forgot-password`, `identity.email-verification` | 02 | [✅ Built](03-password-recovery.md) ([#666](https://github.com/kelta-io/kn-dev/pull/666)) |
| 04 | Password policy, history and lockout (security). The policy becomes tenant settings `identity.password.*` (complexity, history depth, expiry), replacing the `password_policy` table. Password history lives in identity's schema. Lockout counters, an admin unlock action, and the policy page as a seeded view. | kn-identity, kn-core, kn-protocol, kn-dev | `core.identity-data.password-policy` | — | [✅ Built](04-password-policy.md) ([#646](https://github.com/kelta-io/kn-dev/pull/646)) |
| 05 | MFA (security): TOTP enrolment and challenge, recovery codes. The step at sign-in, and direct login's `mfa_required` (spec p1/09a finding 24). Which users must enrol comes from 02's per-profile rule. An admin sees each user's MFA status and resets it. Audit entries (spec p2/11). | kn-identity, kn-core, kn-protocol, kn-shell, kn-dev | `identity.mfa`, `identity.mfa-admin` | 02, 04 | [✅ Built](05-mfa.md) ([#668](https://github.com/kelta-io/kn-dev/pull/668)) |
| 06 | OIDC federation (security). `oidc-providers` becomes a tenant config type: the client secret is a vault credential, and discovery is fetched through `kn-egress` on save. The broker flow: code flow with PKCE and nonce to the external IdP, then the ID token checks. A federated identity links to an existing user only on a verified email and the provider's link rule. Sign-in buttons come from 02. Keycloak is the test IdP. | kn-identity, kn-core, kn-protocol, kn-dev | `identity.oidc-federation` | 02 | [✅ Built](06-oidc-federation.md) ([#644](https://github.com/kelta-io/kn-dev/pull/644)) |
| 07 | JIT provisioning (security). A federated first sign-in creates the user. Mapping rules are data on the provider: claims to profile and groups, `PENDING_ACTIVATION` or active. Identity reaches core through the internal contract (`kn-protocol/internal/`), and the mapping is re-applied at each sign-in when the provider says so. | kn-identity, kn-core, kn-protocol, kn-dev | `identity.jit-provisioning` | 06 | [✅ Built](07-jit-provisioning.md) ([#651](https://github.com/kelta-io/kn-dev/pull/651)) |
| 08 | Connected apps and `client_credentials` (security). `connected-apps` becomes a tenant config type. Its secret is hashed (`Secret<T>`) and shown once; a migrated bcrypt secret keeps its verifier (spec p1/09a). Identity resolves connected apps beside `identity.clients`, live (rule 3). `client_credentials` issues a token for the app's own `SERVICE` principal (spec p4/02), whose grants are the app's. `scope` and `aud` gate what an app's token reaches (spec p1/10 Q12). Each issued token is audited, and an admin lists and revokes them. Also: the expired-grant retention job (`job-types`, spec p3/04). | kn-identity, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-shell, kn-dev | `core.identity-data.connected-apps`, `identity.connected-app-oauth`, `identity.authorization-retention` | — | [✅ Built](08-connected-apps.md) ([#641](https://github.com/kelta-io/kn-dev/pull/641)) |
| 09 | Consent for third-party apps (security). The consent screen in the code flow for a connected app that requires it. Consents are stored per user, app and scope, and asked again when scopes widen. A user lists and withdraws their consents, and a withdrawal revokes that app's grants. | kn-identity, kn-core, kn-protocol, kn-shell, kn-dev | `identity.consent` | 02, 08 | [✅ Built](09-consent.md) ([#680](https://github.com/kelta-io/kn-dev/pull/680)) |
| 10 | Portal sign-in: invites and magic links (security, kn-shell `src/auth/**`). `PORTAL` users and portal invites, seat-capped by the `maxPortalUsers` quota (spec p2/06). Magic-link sign-in as an `auth-methods` entry, on the hosted page. The portal's shell sign-in, and the `public` route area (spec p2/33). Audit entries. | kn-identity, kn-core, kn-shell, kn-dev | `core.identity-data.portal-users`, `identity.magic-link-login` | 02 | [✅ Built](10-portal-sign-in.md) ([#665](https://github.com/kelta-io/kn-dev/pull/665)) |
| 11 | Headless portal and self-signup (security). A tenant's own frontend is a public connected app (08). Its magic link lands on the app's registered redirect URI with a one-time code, which the app redeems at the token endpoint with PKCE (design call 4). Portal tokens then refresh and revoke like every other token, which closes today's gaps. The allowlist is the app's redirect URIs. Self-signup: off by default, always `202`, seat-capped, email-verified (03), behind a proof-of-work challenge. | kn-identity, kn-core, kn-dev | `identity.headless-portal-auth`, `identity.portal-signup`, `identity.bot-challenge` | 03, 08, 10 | [✅ Built](11-headless-portal.md) ([#682](https://github.com/kelta-io/kn-dev/pull/682)) |
| 12 | [Tenant mail relay](12-tenant-mail-relay.md). A tenant's own SMTP relay: tenant settings `notify.relay.*` and an `smtp-login` credential in the vault (spec p3/05), a test send, and the page as a seeded view. Without it, mail falls back to the platform relay. | kn-notify, kn-core, kn-sdk-rust, kn-shell, kn-protocol, kn-dev | `notify.tenant-email-settings` | — | [✅ Built](12-tenant-mail-relay.md) ([#625](https://github.com/kelta-io/kn-dev/pull/625), [#627](https://github.com/kelta-io/kn-dev/pull/627)) |
| 13 | [Suppression, unsubscribe and bounce feedback](13-suppression-unsubscribe-feedback.md). `email-suppressions` is a system collection in core's package that kn-notify writes through core (spec D7). Non-transactional mail (a template's `transactional: false`) checks it, sends `List-Unsubscribe` and `List-Unsubscribe-Post` (RFC 8058), and logs `SUPPRESSED`. One-click unsubscribe is a public route of kn-notify's package with a sealed token. Bounces and complaints from SES arrive on another public route of it, where kn-notify checks the tenant's listed SNS topics and verifies the SNS signature, then suppresses the address. (Spec D1: kn-notify's own edge routes, not spec p4/06 module routes, which a native distribution module cannot have.) | kn-notify, kn-core, kn-protocol, kn-dev | `notify.suppression-unsubscribe`, `notify.ses-feedback` | — | [✅ Built](13-suppression-unsubscribe-feedback.md) ([#637](https://github.com/kelta-io/kn-dev/pull/637)) |
| 14 | kn-mcp: server, record and schema tools, resources (security: route request headers, delegated user-collection grants, native routes for an install). A new directory `kn-mcp/` of kn-dev on `kn-module`: a tenant-tier distribution module a tenant installs, served native by `kn`. MCP Streamable HTTP (revision 2025-11-25), stateless, on an acting SSE module route through 01. PAT and access-token bearers. Seven generic record and schema tools whose collection enums are built per request from the caller's view of the collection schemas. Resources: the authoring docs and the collection schemas. | kn-mcp, kn-core, kn-edge, kn-sdk-rust, kn-protocol, kn-dev | `mcp.transport`, `mcp.user-record-tools`, `mcp.resources` | 01 | [✅ Built](14-mcp.md) ([#653](https://github.com/kelta-io/kn-dev/pull/653)) |
| 15 | kn-mcp configuration and package tools. `list`, `get`, `apply` and `delete` per config type, generated from `GET /api/admin/config/types/{type}` (spec p2/08). This covers collections, fields, picklists, rules, layouts, list views, menus, views and flows. Export, plan and apply go through the plan/apply API (spec p2/31). Seed records. | kn-mcp, kn-dev | `mcp.admin-schema-tools`, `mcp.admin-ui-tools`, `mcp.admin-flow-tools`, `mcp.admin-package-tools` | 14 | [✅ Built](15-mcp-config-tools.md) ([#679](https://github.com/kelta-io/kn-dev/pull/679)) |
| 16 | kn-mcp automation, search and module actions. Run a flow and read its run. Submit for approval and list approvals. Full-text search (spec p2/32). A module action with `direct: true` becomes a tool under the caller's permissions (spec p4 → Not in Phase 4; spec p5/16 D1). | kn-mcp, kn-core, kn-protocol, kn-dev | `mcp.user-automation-tools`, `mcp.user-search-tools` | 14 | [✅ Built](16-mcp-automation-tools.md) ([#681](https://github.com/kelta-io/kn-dev/pull/681)) |
| 17 | kn-observability: tenant telemetry, request log, logs (security review: tenant isolation of telemetry reads). Every span and log line carries the tenant id, stamped by the service that resolved the tenant (kn-sdk-rust `kn-telemetry`, kn-edge, kn-core); metrics carry no tenant label, and per-tenant rates come from the entry spans (spec 17 C8). A new directory `kn-observability/` on `kn-module`, a platform module, with a telemetry query port over Tempo and Loki. The port adds the tenant matcher on the server, so query text never picks the tenant. The request log, the request detail and the log viewer are seeded views. | kn-observability, kn-sdk-rust, kn-edge, kn-core, kn-protocol, kn-dev | `observability.request-log`, `observability.log-viewer`, `observability.platform-telemetry` | — | [✅ Built](17-observability.md) ([#643](https://github.com/kelta-io/kn-dev/pull/643)) |
| 18 | kn-observability: metrics and dashboards. The metrics API over Mimir through 17's port. The overview, endpoint performance and error dashboards are seeded views, and chart components come in the module's UI bundle (spec p4/08). The module's settings replace `observability_settings`. | kn-observability, kn-dev | `observability.metrics-api`, `observability.overview`, `observability.endpoint-performance`, `observability.error-dashboard`, `observability.settings` | 17 | [✅ Built](18-metrics-dashboards.md) ([#677](https://github.com/kelta-io/kn-dev/pull/677)) |
| 19 | kn-cli foundation (security review: the CLI's token store). A new repo, TypeScript on Bun, on `@kn/sdk` (spec p2/10). Sign-in with the code flow through a loopback redirect, PKCE and the `kelta-cli` client. Profiles, and tokens kept in the OS keychain or a `0600` file. The raw `api` command. Binaries the platform serves, with self-update checked against the distribution's pin (Q6). | kn-cli, kn-dev | `cli.auth-profiles`, `cli.distribution` | — | [✅ Built](19-kn-cli-foundation.md) ([#593](https://github.com/kelta-io/kn-dev/pull/593), [kn-cli#1](https://github.com/kelta-io/kn-cli/pull/1)) |
| 20 | kn-cli configuration commands: `kelta config <type> list`, `get`, `schema`, `apply` and `delete`, generated from the config-type list and schemas at run time. Every write is a plan and an apply through the engine's new items form (one-item trees the server places, and merge deletes), which slice 15 reuses. Whole trees stay `kn config` (spec D1: one tree client, no `kelta metadata`). | kn-cli, kn-core, kn-protocol, kn-dev | `cli.schema-commands`, `cli.ui-commands`, `cli.metadata-commands` | 19 | [✅ Built](20-cli-config-commands.md) ([#652](https://github.com/kelta-io/kn-dev/pull/652)) |
| 21 | kn-cli records, flows and admin commands: records (from collection schemas), flow runs, users and invites, tokens, quotas, tenants (platform admin) and audit, all as API calls. | kn-cli, kn-dev | `cli.record-commands`, `cli.flow-commands`, `cli.admin-commands` | 19 | [✅ Built](21-cli-records-flows-admin.md) ([#654](https://github.com/kelta-io/kn-dev/pull/654)) |
| 22 | kn-cli agent ergonomics. A command manifest with examples, and `docs`. `mcp install` writes a client's config for the tenant's kn-mcp. `mcp serve` is a stdio proxy to kn-mcp. `sdk types` runs `@kn/sdk/codegen` with the CLI's session (spec p2/10). The created-token dialog's "use with" snippet (spec p2/01). | kn-cli, kn-shell, kn-protocol, kn-dev | `cli.agent-ergonomics` | 14, 20 | [✅ Built](22-cli-agent-ergonomics.md) ([#678](https://github.com/kelta-io/kn-dev/pull/678)) |
| 23 | Gate run: `acceptance/gate/p5.yaml`, the Phase 1–5 suites on both topologies, twice in a row. Parity report v5. kn-mcp, kn-observability, Keycloak and the telemetry backends in the gate stacks. The OIDF plans, `kn-conformance` and the CLI and MCP smoke probes. | kn-dev | — | all | [✅ Built; formal gate passed](23-gate-run.md) |

**Security slices:** 01–11. They touch rule 10 paths: kn-identity, kn-edge, kn-core's authz and
module-host paths, and kn-shell `src/auth/**`. Each spec gets the reviewer bot before Craig's
review, and each code PR names the security paths it touches. Slices 13, 17 and 19 also get the
reviewer bot on their specs, and their PRs add these paths to rule 10:

- kn-notify's feedback-signature verifier and unsubscribe token, and kn-core's internal module-record routes (13);
- kn-observability's telemetry query port (17);
- kn-cli's token store (19).

Each kn-identity slice also moves its ASVS requirements in `docs/asvs.json` from `planned` to
tests.

### Platform modules: v2 module or service

| Repo | Kind | Why |
|---|---|---|
| kn-identity | **System service** (`tier: system`, spec p4/01 C21), extended in place; not on `kn-module` | It is the issuer the edge and every module trust. A module call cannot be authenticated before identity runs. It needs NATS KV, its own outbox and the internal contract, which tenant and platform modules never get (ROADMAP → Trust tiers). |
| kn-notify | **v2 platform module** (spec p4/07), completed in place | It is already on v2. Its new routes (unsubscribe, SES feedback) are module routes (spec p4/06), and the relay credential is a manifest credential read (spec p3/05). |
| kn-mcp | **Tenant-tier distribution module** on `kn-module` (directory `kn-mcp/` of kn-dev, served native by `kn`) | It needs nothing beyond the public API: it reads metadata and calls the API as the caller. Module routes already carry SSE, and install consent already exists. Acting for the caller (slice 01) needs an install's principal, so a tenant installs it (spec p5/14 C1). Slice 14 adds the generic pieces it lacks: route request headers, delegated user-collection grants and native routes for an install. |
| kn-observability | **v2 platform module** on `kn-module` (the directory `kn-observability/`) | Its data is the telemetry backends, reached directly (spec 17 C19) with a platform credential, never tenant tables. Its admin routes are module routes with a declared permission. Its pages are views, and its charts are module components. |
| kn-cli | **Neither**: a client of the public API (new repo, TypeScript on Bun) | It runs on the user's machine with the user's session, like the shell. |

Each platform module repo also exposes `service()`, and `kn::services()` lists it, as kn-notify
does (CLAUDE.md → All-in-one binary). `kn` runs every platform module on its loopback listener,
and the split stack runs each one's image. The seeded registry row's `baseUrl` is a platform
setting.

## Order and waves

All builds start after the Phase 4 gate. Specs may be written before it.

**kn-identity is one lane.** Slices 02, 03, 05, 06, 07, 10 and 11 all change the sign-in flow
and its pages in one crate. Two writers never touch the same files, so these are built one at a
time in this order, by usage: 02 → 06 → 07 → 10 → 03 → 11 → 05. Slice 03 comes before 11,
because self-signup verifies email. Slices 04, 08 and 09 touch
other parts of identity (policy, clients, consent) and may run beside that lane, one at a time.
Their specs can all be written in parallel.

| Wave | Slices | Can start when |
|---|---|---|
| 1 | 01, 02, 04, 08, 12, 13, 17, 19 | the Phase 4 gate has passed |
| 2 | 06 (02), 14 (01), 18 (17), 20 (19), 21 (19), 09 (02, 08) | as soon as its slices in brackets are built |
| 3 | 07 (06), 10 (02), 15 (14), 16 (14), 22 (14, 20) | as above, and the identity lane is free |
| 4 | 03 (02) | as above |
| 5 | 11 (03, 08, 10), 05 (02) | as above |
| 6 | 23 | every other slice built |

The longest path is the identity lane: 02 → 06 → 07 → 10 → 03 → 11 → 05. Start it first. The
modules (12–22) need nothing from that lane, only 01, so they run beside it.

## Definition of done (every slice)

Phase 4's (→ [`../p4/README.md`](../p4/README.md#definition-of-done-every-slice)) applies. Phase 5
adds:

- **Every identity flow has its negative cases**: wrong tenant, replay, expiry, a revoked or
  suspended user, and a disabled method. Each is a black-box case, and each sign-in outcome is an
  audit entry (spec p2/11).
- **Every new tenant config type joins the metadata contract**: `auth-methods`, `oidc-providers`
  and `connected-apps` get their schema, plan/apply round trip and history (spec p2 →
  Definition of done). A secret is a vault credential, never a field (rule 5).
- **Every platform module passes `kn-conformance`** in its own CI, through `module-conformance.yml`
  (spec p4/10 C32).
- **Black-box cases** go in `acceptance/auth/` (slices 01–11) or `acceptance/platform-modules/`
  (12–18, and the CLI's API-level cases), tagged `forSlice('p5/NN')`. They never go into a
  suite that the Phase 1–4 gates list with a fixed `cases:` count. The CLI's own command tests
  run in kn-cli's CI.

## Design calls made by this plan

The slice specs inherit these. An extractor who finds one wrong changes it in its spec, with the
reason.

1. **Identity configuration is tenant data; identity is the mechanism.** Sign-in methods, OIDC
   providers, JIT mapping rules, connected apps and the password policy are core config types or
   settings. That gives them plan/apply, git, history and the generated admin editors (spec
   p2/19). kn-identity reads them over the internal contract, and they change only through
   `ConfigChanged` (rule 3). Provider secrets are vault credentials (spec p3/05); a connected
   app's client secret is a verifier kn-identity keeps, never opened again (spec p5/08 C5).
   kn-identity keeps operational state only: grants, sessions, TOTP secrets, recovery-code
   hashes, password history and lockout counters (ROADMAP → Data rule).
2. **One sign-in method catalog** (ROADMAP → Catalogs, `auth-methods`). The sign-in page lists a
   tenant's entries in order, and the MFA rule per profile lives on the same rows. There is no
   flag per feature, and a method no code serves cannot be saved (Phase 2 design call 3).
3. **One link machinery for every mailed link.** Reset, email verification, magic link and
   portal invite are purpose-bound one-time links. They reuse the claim links (spec p1/09a) and
   the delivery work (spec p2/17), and are mailed through the notify port. Each has a TTL
   setting and a seeded `message-templates` row. There is no second token table.
4. **Every token comes from the one token endpoint.** Magic links, the headless portal,
   connected apps and delegated tokens all end in a grant type of `/oauth2/token`:
   `authorization_code` with PKCE, `refresh_token`, `client_credentials`, or kn-identity's
   internal delegation grant (01). Rotation, revocation, `KN_REVOCATIONS` markers and audit
   therefore apply to all of them. Today's headless API mints its own JWTs, which do not refresh
   and cannot be revoked; that shape goes (Guiding rule 1).
5. **A connected app's `client_credentials` token is a `SERVICE` principal's token.** The app
   gets a principal like a module install (spec p4/02), and its grants are the app's permissions
   in the ordinary Cedar bundle. Field security, owner scope and audit apply as to any caller.
6. **Federation links accounts only on proof.** An external identity joins an existing user only
   when the IdP asserts a verified email and the provider's link rule allows it. Otherwise JIT
   creates the user, or the sign-in is refused, as the provider is configured. Discovery and JWKS
   are fetched through `kn-egress` (the SSRF guard) and cached with the provider's config.
7. **A module acts for a user only with a delegated token** (01). The token is the user's grants
   intersected with the install's consent, short-lived, and carries an `act` claim, so audit
   shows "user via module". The user's own token never reaches a module (spec p4/06 R5). It is
   declared per route and shown in consent, so an admin knows which modules can act as their
   users. kn-mcp uses it in Phase 5, and kn-ai's agents later.
8. **MCP and CLI are generated from core's descriptors at run time.** The sources are config-type
   schemas (spec p2/08), collection schemas, exposed flows and module actions with `direct: true`
   (spec p5/16 D1: a core caller path for every client, not an MCP flag).
   Hand-written code covers only meta operations: export, plan and apply. (Spec p5/20 D1: the
   CLI's are the per-item verbs over the plan/apply engine; whole-tree export, plan and apply stay
   `kn config`.) Because tools follow
   the caller's permissions, one MCP endpoint serves a tenant, with no admin and user profiles.
   (Amended by [spec p8/41](../p8/41-mcp-small-tool-list.md) R14: two endpoints, one for everyday work
   and one for setup, because one list no longer fits a model's context. Each is still the caller's.)
   Today's tool names get no aliases (Guiding rule 1): MCP clients list tools. The server is
   stateless streamable HTTP, so there is no session store (`PatSessionStore.evictIdle` goes).
9. **Observability reads the telemetry backends; it never copies telemetry into Postgres.** The
   service that resolved the tenant stamps its id on every signal. The query port adds the
   tenant matcher on the server; it offers no query language, so no query text can name a tenant
   (spec 17 C12). Backend addresses are platform settings (spec p1/04, `observability.*`),
   reached directly, not through `kn-egress`, since they are the platform's own infrastructure
   (spec 17 C19), and the backends' credential is a platform vault credential. The extractor of 18 reads prod's 9 `observability_settings`
   rows. Per-tenant OTLP export is built only if a row uses it.
10. **A tenant mail relay is a setting and a credential, not a `providers` catalog.** SMTP is the
    one provider kind: SES is reached through its SMTP interface, and the `providers` catalog
    waits for a second kind (spec p2 → Cut or merged). A per-template credential is dropped:
    the relay is per tenant (spec p2/07).
11. **Test stand-ins are real software, pinned by digest**, in Phase 5 overlays marked
    `x-kn-phase: 5`: Keycloak as the external IdP (federation, JIT), one Grafana LGTM image as
    the telemetry backends, and the existing Mailpit. TOTP codes are computed by the tests. No
    case reaches the internet.
12. **kn-cli binaries are served by the platform.** The `kn-*` repos are private and the CLI must
    match the platform's API, so the distribution pins the CLI build. The platform serves its
    files, and self-update reads the pinned version and checks the file's digest. Promotion and
    sandbox commands belong to kn-environments (Phase 6).

## Rows moved out

| Row | Moved to | Why |
|---|---|---|
| `identity.sms-otp` | `later` (Q3) | 0 codes, 0 tenants. SMS is the weakest factor (SIM swap), and its provider costs money per message. TOTP and recovery codes (05) do the job. |
| `identity.saml-slo` | `later` (Q2) | It needs SAML SSO, which is `later`: 0 SAML IdPs configured. |
| Part of `mcp.user-automation-tools`: `list_notifications`, `mark_notification_read` | with `notify.in-app-notifications` (`later`) | 0 notifications exist. |
| Part of `mcp.user-search-tools`: `semantic_search`; part of `cli.record-commands`: `records semantic-search` | with `ai.semantic-search` (`later`, Q1) | Embeddings are kn-ai's; kn-ai is not planned (2026-11-17), so these parts are not built. |
| Part of `cli.metadata-commands`: `promote *`, `sandbox *` | kn-environments (Phase 6) | Promotion and sandboxes are that module's job. |
| Part of `cli.record-commands`: `records bulk` | with `core.query.atomic-operations` (`later`) | All-or-nothing writes need the atomic operations endpoint (spec p2/40 D9); a loop of single writes would not be atomic (spec p5/21 §4). |
| Part of `cli.admin-commands`: `users portal-invite` | 10 → existing commands | Spec p5/10 C12: there is no portal-invite route. A portal user is `records create users` with `userType` `PORTAL`, and its invite is `users invite` (spec p5/21 R4, C22). |
| Part of `cli.admin-commands`: `notifications list` | with `notify.in-app-notifications` (`later`) | 0 notifications exist, as for the MCP tools above. |
| Part of `mcp.resources`: `openapi.json` | with `core.query.openapi` (`later`) | There is no per-tenant OpenAPI yet. |
| Part of `identity.connected-app-oauth`: `POST /oauth2/introspect` | not built | No caller (spec p1/09a §4). Resource servers verify tokens against the JWKS. |

## Not in Phase 5

Each item is one slice when its first tenant or module needs it. The seam that keeps it cheap is
named.

| Item | First consumer | Seam kept |
|---|---|---|
| kn-files (attachments, file serving, notes files, media fields, image transforms) | the first moving tenant with attachments (2 tenants, 22 files), Q1 | spec p4/01's `ModuleBlobs` port, a v2 platform module with credential reads and event subscriptions |
| kn-ai (**not planned, Craig 2026-11-17**; was: chat, proposals, agents, embeddings, semantic search, `AI_*` tools) | a tenant that uses AI (0 requests), Q1 | 01's delegated tokens, `flow-tools` of kind `module`, the `vector` storage type |
| kn-webhooks (outbound webhooks) | a tenant that uses them (8 requests), Q1 | spec p4/05's delivery consumer and dead letter |
| SAML SSO and SLO; `identity.cookie-same-site: None` | a tenant with a SAML IdP, Q2 | 02's `auth-methods` and 06's broker |
| SMS OTP; passkeys | a tenant that asks, Q3 | 02's `auth-methods` and 05's MFA step |
| OAuth discovery for MCP clients (RFC 9728, client registration) | an MCP client that cannot send a PAT | 14's bearer check and kn-identity's RFC 8414 metadata |
| A module frame opening an `sse` route (spec p4/14 X4) | a module that needs it | spec p4/14's bridge |
| Observability user activity, browser traces, legacy redirects | `later` rows | 17's query port |
| SCIM, delegated admin, custom domains | `later` rows (kn-scim, Phase 6) | spec p1/09b's revoke procedure |

## Carried from earlier phases

| Deferred | Slice |
|---|---|
| Phase 5's list in spec p1/09a (MFA, consent, connected apps and `client_credentials`, federation and JIT, magic links and portal, password policy and history, forgot password, bot challenge, themed identity templates, introspection) | 02–11; introspection is not built (→ Rows moved out) |
| Direct login refuses an MFA user with `mfa_required` (spec p1/09a finding 24) | 05 |
| Migrated connected apps keep their bcrypt verifier (spec p1/09a) | 08 |
| The grant cleanup job; password history and expiry (spec p1/09b) | 08; 04 |
| `aud` or `scope` gating for connected apps (spec p1/10 Q12) | 08 |
| Portal sign-in; JIT sets `PENDING_ACTIVATION` (spec p1/06) | 10; 07 |
| Branded sign-in (spec p2/23) | 02 |
| The `public` route area (spec p2/33) | 10 |
| Portal invite, passwordless sign-in, self-signup, the seat-limit `429` (spec p2/25) | 10, 11 |
| MFA, federation and portal sign-in audit entries (spec p2/11) | 05, 06, 10 |
| Public forgot password (spec p2/17) | 03 |
| Federation-link routes (spec p2/01) | 06 |
| kn-cli OAuth sign-in and `token create` (spec p2/01 C2); the "use with" snippet | 19; 22 |
| `kelta sdk types` (spec p2/10) | 22 |
| Tenant relay; per-template credential; suppression and `List-Unsubscribe`; MFA and verification templates (spec p2/07) | 12; 12 (dropped, design call 10); 13; 03, 05 |
| `transactional: false`, the suppression check, the `SUPPRESSED` status (spec p3/10) | 13 |
| The tenant `smtp` credential (spec p3/05) | 12 |
| The expired authorization sweep (spec p3/04) | 08 |
| MCP and CLI authors read `GET /api/components` and the config schemas (specs p2/08, p2/09) | 15, 20 |
| The MCP search tool (spec p2/32) | 16 |
| MCP exposure of module actions (spec p4 → Not in Phase 4) | 16 |
| `observability.*` settings and `observability_settings` (spec p1/04 Q17) | 17, 18 |
| Formal OIDF certification as "the Phase 5 gate" (spec p1/09a Q2) | 23 (Q4) |
| Module blobs in kn-files (specs p4/01, p4/08) | not in Phase 5 (Q1) |
| `aiEnabled` moves to kn-ai (spec p2/06) | not in Phase 5 (Q1) |

## The gate

Slice 23 reuses the phase-generalized runner (specs p2/39, p3/16, p4/15). Only what Phase 5 adds
is new:

- **The gate list** `acceptance/gate/p5.yaml`, with `env: { KN_PHASE: "5" }`: every Phase 4
  entry again, then the new suites `acceptance/auth/` and `acceptance/platform-modules/`.
- **Later-phase cases by rule** (Craig, 2026-11-02): a case tagged `forSlice('p6/…')` or later is
  out of the Phase 5 gate.
- **The stacks**: Phase 5 overlays (`compose/overlays/p5.yaml`, `compose/overlays/p5.test.yaml`,
  `compose/overlays/split.p5.yaml`, `compose/overlays/split.p5.test.yaml`, and the gate overlays
  `compose/overlays/p5.gate.yaml` and `compose/overlays/split.p5.gate.yaml`, each `x-kn-phase: 5`; spec p5/23 C5,
  C6) add the following, each by digest in `distribution.yaml`:
  - kn-mcp and kn-observability (in `kn` for all-in-one, their own images for split);
  - Keycloak, as the test IdP;
  - the LGTM image, as the telemetry backends.
  The distribution also pins the kn-cli build.
- **Probes**, as gate entries with their own timeouts:
  - the OIDF plans against the stack's issuer, through the runner's loopback: Basic OP with
    PKCE, Config OP, RP-Initiated Logout (`acceptance/identity/oidf.sh`, spec p5/23 C8); formal
    certification is Q4;
  - `kn-conformance` against kn-mcp and kn-observability;
  - a kn-cli smoke: the pinned binary signs in, then runs a command of each kind
    (`acceptance/platform-modules/cli-smoke.sh`, spec p5/23 C10);
  - an MCP smoke: an MCP client lists the tools and calls one, then a delegated call is refused
    after the user is suspended (`acceptance/platform-modules/mcp-smoke.sh`, spec p5/23 C11).
- **Exit**: both topologies pass twice in a row on one `distribution.yaml` hash and one kn-dev
  commit. Then:
  - commit `reports/p5-gate.json` and `reports/p5-parity.md`;
  - tag `phase-5`;
  - update ROADMAP's Phase 5 status.

  After this gate, tenants that use federation, portal sign-in, connected apps or MCP can move
  (ROADMAP → Phase 7).

## Questions for Craig

Product calls only, each with a recommendation. Everything else above is a design call made by
this plan. Craig decided all six on 2026-11-14 (→ Decisions).

> kn-ai is not planned (Craig, 2026-11-17): everything below that says `later` for kn-ai means never built.

- **Q1. kn-files, kn-ai and kn-webhooks: in Phase 5, or `later`?** ROADMAP's Phase 5 lists all
  three. The inventory's draft decisions put all of their rows at `later`:
  - kn-files: 2 tenants, 22 attachments, 0 requests in 30 days;
  - kn-ai: 0 requests on every row;
  - kn-webhooks: 8 requests.

  *Recommendation:* `later` for all three. Each becomes one wave of slices on the v2 host when a
  tenant due to move in Phase 7 uses it, and kn-files first, since two tenants have files.
  ROADMAP's Phase 5 line changes to match. If you want kn-files in Phase 5, it adds two slices:
  storage with presigned upload and download (security: `kn-files` presign), then serving and
  cleanup on record delete. Image transforms and media fields stay `later` either way.
- **Q2. SAML: keep it in Phase 5?** ROADMAP's Phase 5 names SAML and its gate names SAML interop.
  The inventory has SAML SSO at `later` (0 SAML IdPs configured; the 36 requests find none) and
  SAML logout at `port` (draft). *Recommendation:* both `later`, and the gate drops SAML interop.
  The seams are 02's `auth-methods` and 06's broker. Keeping SAML adds one security slice (SSO
  and SLO with `samael`, Keycloak as the IdP, `SameSite=None` cookies) and the interop probe.
- **Q3. The identity security baseline.** These rows are draft decisions with no use today.
  *Recommendation:*
  - build MFA (TOTP, recovery codes, the admin policy and reset);
  - build forgot password, email verification, the bot challenge, the password policy with
    history and lockout, and the consent screen;
  - move SMS OTP to `later`.

  ASVS L2, which Phase 7's external review checks, expects MFA and recovery, and the portal and
  connected apps need verification, the bot challenge and consent. SMS is the weakest factor and
  costs money per message. Passkeys are not in Phase 5, though they fit as a second
  `auth-methods` factor after 05 if you want phishing-resistant MFA soon.
- **Q4. Formal OpenID certification?** Spec p1/09a Q2 said formal certification (the hosted
  suite, a published listing, the OpenID Foundation's fee) "is the Phase 5 gate".
  *Recommendation:* the gate runs the same OIDF plans ourselves, against the gate stack, with no
  certification in Phase 5. Certify before the first tenant that asks for it; the plans and their
  results carry over.
- **Q5. How do Phase 5 security PRs merge?** You review every Phase 5 spec. Slices 01–11 are
  kn-identity and kn-edge work: MFA, federation, delegation and portal tokens.
  *Recommendation:* CLAUDE.md rule 10 as written. Security PRs need your review and never
  auto-merge, and `allow_auto_merge` goes off for kn-identity and kn-edge at the Phase 4 gate.
  Other Phase 5 PRs merge on green once their spec is reviewed. The alternative is the Phase 4
  terms (merge on green, reviewer bot only), which would put the identity code in front of
  Phase 7's external review without a human having read it.
- **Q6. kn-cli platforms and signing.** Today's binaries are unsigned, and the Windows binary has
  never been executed in CI. CI runs only on the homelab's Linux runners (no hosted runners).
  *Recommendation:*
  - Linux x64 and arm64, built and executed in CI;
  - macOS arm64, built but not executed;
  - each file's SHA-256 pinned in `distribution.yaml` and served by the platform over TLS, which
    self-update checks (GitHub artifact attestations need GitHub Enterprise on private repos);
  - no Apple notarization or Windows signing, which need paid accounts;
  - Windows `later`.

## Decisions

Craig approved this plan on 2026-11-14 ("approved"), with every question decided as recommended.
The slices above follow these decisions.

- **Q1. kn-files, kn-ai and kn-webhooks are `later`.** Each becomes one wave of slices on the v2
  host when a tenant due to move in Phase 7 uses it, and kn-files comes first. ROADMAP's Phase 5
  line no longer lists them.
- **Q2. SAML is `later`**, SSO and SLO both (`identity.saml-slo` moves to `later`). The gate has
  no SAML interop probe.
- **Q3. The identity baseline is built as recommended**: MFA (TOTP, recovery codes, the admin
  policy and reset), forgot password, email verification, the bot challenge, the password policy
  with history and lockout, and consent. `identity.sms-otp` moves to `later`. Passkeys are not in
  Phase 5.
- **Q4. No formal OpenID certification in Phase 5.** The gate runs the OIDF plans itself.
- **Q5. Security PRs follow CLAUDE.md rule 10 as written**: Craig reviews them, and they never
  auto-merge. `allow_auto_merge` goes off for kn-identity and kn-edge when the Phase 4 gate passes.
  Other Phase 5 PRs merge on green once their spec is reviewed.
- **Q6. kn-cli ships for Linux x64 and arm64, built and executed in CI, and for macOS arm64, built
  only.** Each file's SHA-256 is pinned in `distribution.yaml` and the platform serves it. There is
  no notarization or code signing, and Windows is `later`.
