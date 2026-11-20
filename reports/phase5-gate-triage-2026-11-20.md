# Phase 5 gate — diagnostic 1 triage (2026-11-20)

Gate run [44630620541](https://github.com/kelta-io/kn-dev/actions/runs/44630620541) (push of
`distribution.yaml`, one diagnostic run per topology, spec p5/23 Q1). The images are those of
kn-dev `260643b5`, the tests of `943e1386` (it adds the pin and gate tooling only). Distribution
sha256 `c0d7ba7a…`. Nothing here is a gate pass.

| Topology | Gate cases passed | Failed | Probe problems |
|---|---|---|---|
| split | 2825 of 3080 | 255 | conformance-notify 0/35, conformance-p5 0/64, oidf 41/43, cli-smoke 1/8 |
| all-in-one | 2822 of 3076 | 254 | oidf, cli-smoke (same as split); its results never left the runner (T3) |

The split numbers by suite are from each suite's `results.json`. The all-in-one ones are from the
job log's first 50 failure locations, the only output that left the runner (T3). Every all-in-one
failure location is also a split failure except four (§ All-in-one only). The same causes are
assumed to hold there; diagnostic 2 checks that.

Serial files turn one failure into skips. Five heads account for 117 of the 255:
`api/jsonapi-conformance` (≈25), `modules/billing` (21), `modules/entitlements` (14 + 4),
`platform-modules/mcp` (26) and `platform-modules/mcp-config` (20). Those skipped cases have never
run on a gate stack, so fixing their head may reveal more failures.

## Gate tooling and probes (fixed)

| # | PR | Cases | Cause |
|---|---|---|---|
| T1 | kn-dev #706 | conformance-notify 35, conformance-p5 64 (split) | `conformance.sh` read the kit's image and the twins' tokens from `compose config`, which leaves out services of inactive profiles (`kit`, `conformance`). Reproduced on the split Phase 5 gate files. |
| T2 | kn-dev #707 | cli-smoke 7 (both) | The probe downloaded the CLI under `WORK_ROOT`, the runner's `/run/kn-gate` tmpfs, which docker mounts `noexec`: `auth login` exited 126. |
| T3 | kn-dev #708 | all-in-one's whole output | The secret scan ran under `verdict`'s 120 s and was killed at 120 s (split's took 115 s), so nothing of the all-in-one run left the runner. The list now takes `timeouts.scan`, 900 s in `p5.yaml`. |

## Needs a decision

| # | Cases | Finding | Options |
|---|---|---|---|
| N1 | oidf: logout › `oidcc-rp-initiated-logout-discovery-endpoint-verification`, config › `oidcc-discovery-endpoint-verification` (both topologies) | Spec p5/23 D2's anticipated finding. The suite 5.3.4 fails `CheckDiscEndpointIssuerIsValidUrl` (RFC 8414: the issuer must be `https`) and `CheckDiscEndpointAllEndpointsAreHttps` with FAILURE on the gate's `http` issuer. The other 41 modules pass. | D2's fallback is a TLS front in the gate overlays with a name in the test CA bundle (security path `compose/test-ca-bundle.test-only.pem`), and the issuer the suite sees becomes `https`. The other option is excluding the two modules from the gate, which needs Craig's OK. |
| N2 | platform-modules cli.spec: "the manifest names the served build…", "update with the served build installed…", "update from an origin no profile names needs --yes" | The pinned kn-cli image is an untagged build, `0.0.0-dev+260643b5…`. Spec p5/19 C28 says that is not a release, and C26 refuses to update to one. C28 assumes `v*` tags of kn-cli, which the monorepo's release model (one platform version) no longer has. | Stamp the platform version into the pinned kn-cli build, which is a kn-cli Dockerfile (security path) and spec p5/19 change. The alternative is excluding the three cases, which needs Craig's OK. |
| N3 | modules billing.spec (1 + 21 skipped), and entitlements' kn-billing describe once M2 is fixed | kn-billing v0.2.1 is built on kn-sdk-rust 0.37.3, whose `RouteClaim` is `deny_unknown_fields`. Core now signs `route.deadline` into every route call (spec p5/14 C18), so billing's router refuses every route call with 401 before its handler. Events and lifecycle calls carry no route claim and still work. | Release kn-sdk-rust (it has `deadline`), release kn-billing on it, and pin it in `distribution.yaml`. A push of that pin starts a gate run, so the orchestrator times it as diagnostic 2's pin. |

## Fixture and stack wiring

| # | Cases | Cause | Fix |
|---|---|---|---|
| W1 | auth portal-sign-in "a link opened in the same browser continues the pending sign-in" | The gate's `OIDC_CLIENT_ID` for kn-auth is a copy of `kelta-cli`, whose `idTokenClaims` is `[]`. The suite README says the SPA client. | `env.sh` kn-auth: the shell's platform client (`kelta-platform`) and its callback, as kn-authz does. |

## Test bugs

The spec decides each one. The test asserted a shape the spec does not, or one a later Phase 5
spec deliberately changed.

| # | PR | Cases | Cause |
|---|---|---|---|
| A1 | kn-dev #709 | auth: password-recovery 20, mfa 2, sign-in-pages 1 | Helpers decoded only `&amp;`; kn-identity's pages escape `/` as `&#x2f;` (`pages.rs:1353`), so links resolved to `…/gate-a/&`. |
| A2 | kn-dev #710 | auth: seat-limit cases of headless-portal, jit-provisioning, portal-sign-in; sign-in-pages logo | `PLATFORM_TOKEN` sent to tenant A's base; the gate's platform admin is the platform tenant's (edge: `credential refused reason:"iss"`). |
| A3 | kn-dev #711 | auth: connected-apps 2, consent 2, headless-portal 1 | `mintPat` sent no `expiresAt` (p2/01 rule 3: `nullable`). |
| A4 | | auth mfa "the MFA settings have their defaults and bounds" | `identity.mfa.totp.*` are platform-exposure settings; read them as the platform admin. |
| A5 | | auth connected-apps "impossible combinations…" | The code for JSON Schema `maximum` is `maxValue` (p1/04). |
| A6 | | auth delegated-tokens: "an acting route call carries…", "a delegated write is the caller's…", "the issue is audited…", "a delegated token cannot mint a PAT…" | `caller` is `{sub, user_type, source}` (p4/02 C8); `createdBy` and the audit `actor`/`actorVia` are relationships (p2/40 S1, `audit-event.v1`); the plain route is read before the fixture serves it. |
| A7 | | auth headless-portal "an app without signInLinks answers like an unknown client" | The comparison includes `meta.requestId`. |
| A8 | | auth oidc-federation "the only internal method may be a ready oidc method" | p5/10 C2/D1 shows every enabled method on one page; the p5/06 case still expects the PORTAL-only password section hidden. |
| A9 | | auth portal-sign-in "another tenant's link is unknown here" (split) | Reads the sign-in page once right after the method write, which reached the other core replica; poll as the sibling case does. |
| A10 | | auth portal-sign-in "an internal user's email cannot be reused…" | The validator answers `400 unique` (p2/05, p1/03 R15); 409 in p5/10 R4 came from the reference. Fix R4's wording too. |
| A11 | | platform-modules: cli-agent sdk types, cli-commands records 5 | `collectionId` sent as an attribute; a reference is a relationship (p2/40 rule 4, A4). These cases then reach P5. |
| A12 | | platform-modules mcp "a batch, malformed JSON and an empty body…" (+26 skipped) | Playwright sends a string `data` under a JSON content type as a JSON string, so the body was valid JSON and kn-mcp rightly answered -32600; send a `Buffer`. |
| A13 | | platform-modules mcp-config "an admin lists the eight config tools…" (+20 skipped) | `enumAt` reads `inputSchema.items` for the `items` property; the enum is at `properties.items.items.properties.configType` (p5/15 C4). |
| A14 | | platform-modules suppression 2 | The field codes are `unique` and `pattern` (p5/13 D14); reword D14's test-map titles. |
| A15 | | platform-modules tenant-relay-ui "the test send shows the relay…" | `getByRole('status')` also matches the shell's announcers; use the page's test id. |
| A16 | | modules entitlements "the writer's row sets the owner's cap…" (+4 skipped) | `user` sent as an attribute; it is a LOOKUP (p4/13, p2/40 A10). Phase 4 open. |
| A17 | | modules install-consent "a module permission outside its rules…" | p5/14 C7 now allows a package grant row of the package's own permission; grant one outside the namespace. |
| A18 | | modules isolated-ui "only an active install's pinned files are served…" | The edge answers dot segments `400 INVALID_PATH` (p1/10 Matching 6). Phase 4 open. |
| A19 | | modules isolated-ui "(browser) nothing the frame receives holds a token…", "(browser) the bridge calls only the module's own routes…" (split) | `sessionSecrets` decodes every three-part string as a JWT; split's issuer host `auth.app.localhost` has three parts. Phase 4 open. |
| A20 | | modules isolated-ui "(browser) the frame's network is closed…" | Probable: the case counts every `request` event, and Chromium emits one for a CSP-blocked load; count finished requests. |
| A21 | | api jsonapi-conformance getUiManifest (+≈25 skipped) | `ui-module-bundles` are not addressable records and have no `links` (p4/08); the native modules' UIs now put one in every manifest. Exempt the type from rule 4. |
| A22 | | api me "/api/me is the caller and includes its permissions" | p5/03 adds `emailVerifiedAt`. |
| A23 | | authz profiles "the seven built-in profiles hold their core grants" | System Administrator holds `KN_MCP__USE` (p5/14 C7) and `KN_OBSERVABILITY__READ` (p5/17 C24). |
| A24 | | automation credentials 2 | p5/12 C2 gives `smtp-login` the scopes tenant and platform; rebuild the platform-only case on a type that still is. |
| A25 | | identity invitation-eligibility portal × user-invitations | p5/10 lets user-invitations target PORTAL users: `409 MAGIC_LINK_NOT_OFFERED` without the method. |
| A26 | | identity oidc "discovery advertises exactly what is served", refresh "discovery advertises exactly the 09b additions" | p5/08 C11 adds `client_credentials` and the `api` scope to discovery. |
| A27 | | metadata-contract config-types, validator | p5/08's `connected-apps` config type has no builder (p2/08 → Adding a config type). |
| A28 | | metadata-contract collection-schemas (part) | `moduleVersion` is a polymorphic LOOKUP served as a relationship; the test counts it as an attribute. The other part is P7. |
| A29 | | ui-runtime routes "a portal caller gets only portal rows" | p5/10 C16: a portal route must show a portal view. |

## Product bugs

Every security-path fix waits for Craig's review.

| # | Cases | Defect | Fix | Security path |
|---|---|---|---|---|
| P1 | auth password-recovery `verify ›` 10, "a verification link never sets a password" (11) | kn-identity's package routes have no `POST /{slug}/email-verifications`, so the call falls into the public `identity.tenant /**` route with no assertion, and kn-identity answers 401. | Add the route to `kn-protocol/modules/kn-identity/package/routes.json`, regenerate, update the edge registry snapshot, and test that every assertion route has a package route. | yes (kn-edge, kn-identity) |
| P2 | auth portal-sign-in: "a link works once", "an expired link is refused", "a link is refused once the method is disabled" | `claim-link.redeem-failed` is audited with no `purpose` (p5/10 C17). | `kn-identity/src/audit/outcome.rs`: set `purpose` from the failed link. | yes |
| P3 | auth headless-portal "portal tokens refresh and the refresh rotates" | Refresh re-checks consent for the first-party portal app and revokes the family (`consent-missing`); p5/11 says it asks none. p5/09 C9 does not name the exemption. | Amend p5/09 C9, then `kn-identity/src/oidc/refresh.rs`. | yes |
| P4 | auth jit-provisioning "reapply also follows a user the provider did not create" | A linking sign-in (`Resolved::Link`) skips reapply (p5/07 C8, D4). | `kn-identity/src/federation/link.rs`. | yes |
| P5 | auth connected-apps "a machine app has a SERVICE principal…"; platform-modules cli-commands "an unknown collection exits 4", platform "a platform admin creates a tenant…" | (a) Deleting an app's principal answers `MANAGED_BY_MODULE`, not `MANAGED_BY_CONNECTED_APP` (p5/08 C14; `core-identity-data/src/users.rs`). (b) `collection-definitions` and the tenant list refuse sparse fieldsets (p5/21 C9, p2/40 rule 2; `core-authz/src/api.rs`). | kn-core. | yes |
| P6 | authz system-grants "grants are written by profile admins and read by data admins" | Phase 5 regression: p5/11's `SignupProfiles` validator declares a read of `connected-apps` under `profileId`, so a `MANAGE_USERS` caller without `MANAGE_CONNECTED_APPS` gets 403 at `/data/relationships/profileId`. | `core-authz/src/profiles.rs`: an invariant check, not a caller read. | yes |
| P7 | modules entitlements "billing's consent lists the entitlements port…" (+14 skipped); metadata-contract collection-schemas (part) | (a) The apply record writes a port capability's `key` from `key`, but a port has `port` (Phase 4 open; `core-modules/src/installs/api.rs`). (b) `tenant-modules` serves `resolvedSettings`, `health` and `deadLetters`, which its definition lacks. | kn-core. | (a) yes |
| P8 | api field-types "core entries are read-only" | The reference guard runs before the read-only guard. p5/13's `email-suppressions.address` is the first system use of `EMAIL`, so the delete answers 409 `IN_USE`, not 403. | `core-metadata`: guard order. | no |
| P9 | platform-modules metrics 23 | kn-observability's service never mounts its metrics routes; its package declares them, so core forwards and the router answers `404 {}`. Same on all-in-one. | `kn-observability/src/wiring.rs` plus `kn/src/serve.rs`'s route snapshot, and a test that every package route has a listener. | yes |
| P10 | platform-modules observability: "rows are newest first", `filter[method]`, page size, cursor (4) | The request list post-filters kn-observability's own calls out of a search capped at `(size+1)*2` traces, and the module's own 2,649 list calls fill it. | `query/tempo.rs`: exclude in TraceQL. | yes |

## Undetermined (next step named)

| # | Cases | What is known | Next step |
|---|---|---|---|
| U1 | platform-modules observability: listed by request id, refused request with its status, `filter[status]` (3) | Search rows carry no `status`, and the status filter matches nothing. The trace detail has it. | Compare Tempo search `select(span.http.response.status_code)` with `/api/traces/<id>` on a test stack. |
| U2 | platform-modules observability (browser) request log and log viewer (2) | The row click navigates, but kn-observability never receives the detail call. | Read the case's trace locally. |
| U3 | modules isolated-ui "(browser) resize and navigate…", "(browser) a frame that loads a second document…" | Navigate never reached `/m/<id>/page`; Retry inserted no frame. `kn-shell/src/boot/isolated/` unchanged since p4/14. Phase 4 open. | Local trace (kn-shell, security path). |
| U4 | config bundles "the CLI imports a bundle" | `kn config apply` got core 503 after 1.3 s, consistent with `SCHEMA_BUSY`. | Rerun; capture the CLI's stderr. |
| U5 | config packages-page "export packs a bundle…" (both), and all-in-one "…" at `packages-page.spec.ts:147` | The export POST answered 200; no download fired. | Local repro; read the toast. |

## All-in-one only

From code only (T3 kept their output in the runner): `api/audit-events.spec.ts:893` (sign-in
flood), `platform/lost-event.spec.ts:223` (the pre-kill batch came short; probably the previous
kill's recovery), `ui/admin/generated-admin-workflows.spec.ts:130` (a setting row missing from
`/settings`, likely its paging with every module's settings) and `config/packages-page.spec.ts:147`.
With T3 merged, diagnostic 2 brings their logs.

## Not a cause here

- No case is a flake by evidence. A9 shows only on split, from the two cores.
- No case should leave the gate list, except those N1 and N2 may move with Craig's OK.
- kn-edge logged 420 `tenant policy snapshot unusable … route check errored; denied` lines, mostly
  on `core.api`. No failed case traces to them. They are worth a look of their own.
- kn-mcp-smoke passed (6/6), as did kn-conformance (108), kn-edge, kn-ui, kn-ui-runtime-admin,
  kn-authz-runtime and kn-identity-direct-login-off.
