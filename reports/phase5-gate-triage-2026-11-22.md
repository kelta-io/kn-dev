# Phase 5 gate — diagnostic 2 triage (2026-11-22)

Gate run [44772572476](https://github.com/kelta-io/kn-dev/actions/runs/44772572476) (one
diagnostic run per topology, spec p5/23 Q1), kn-dev `c0a5bf51`, distribution sha256
`f64ea82d…`. Nothing here is a gate pass. Diagnostic 1 is
[`phase5-gate-triage-2026-11-20.md`](phase5-gate-triage-2026-11-20.md); its fixes are in.

| Topology | Gate cases passed | Failed | Probe problems |
|---|---|---|---|
| split | 3055 of 3183 | 128 | conformance-notify 30/35 |
| all-in-one | none: the fixtures stopped at "first access for gate-a" | — | the whole run (F1) |

Serial files turn one failure into skips again: `modules/billing` (1 + 21), `modules/entitlements`
(1 + 12), `platform-modules/mcp` (1 + 6) and `platform-modules/mcp-config` (1 + 10). Those skipped
cases have still not run on a gate stack.

Most split failures are test slips of three Phase 5/6 PRs: #714 (the kn-auth client became the
refresh-cookie client `kelta-platform`, and the MFA guessing limits hidden from the tenant admin),
#709 (the entity decoding missed two raw-page matches) and #724 (`x-kn-principal-email`,
`MANAGE_SANDBOXES`).

## All-in-one

| # | Cause | Side | Fix |
|---|---|---|---|
| F1 | `fixtures-cause: claim-redemption 404`. kn's in-process core was starved by the settings-layers reload storm (287 `/internal/settings/layers` reads; `/internal/tenants/{id}: no answer within 2000 ms`). | product | kn-dev #747 (`e7f2b643`) coalesces the reloads. |
| F2 | The edge turns a core timeout while it learns a slug into `TenantNotFound`, a 404 with a body (`kn-edge-core/src/tenant.rs:242` `Err(_) => None`; `pipeline.rs:1203/1207`), which the fixture rightly treats as final. | product (kn-edge, security) | Three-way result: found, not found, unavailable; unavailable answers 503 with `Retry-After: 1`, like `EdgeError::PolicyUnavailable`. Another session. |
| F3 | `acceptance/platform/identity-first-access.sh` retried only a bodyless 404. | fixture | It also posts again after a 503 with `Retry-After` (1 to 5 s) until its deadline (this PR). |

## Split: test and fixture causes (fixed in this PR)

| # | Cases | Cause | Fix |
|---|---|---|---|
| S1 | auth ≈40: "The request's Origin is not allowed for this client." | #714 set kn-auth's `OIDC_CLIENT_ID=kelta-platform` (`acceptance/gate/env.sh`), a refresh-cookie client: its token requests need a listed `Origin` (kn-identity `oidc::token::checked_client`). The helpers sent none. | `appOrigin()`: the redirect URI's origin on every code redemption (`auth.ts signIn`, `mfa.ts redeem`, `federation.ts redeem`, `sandbox-admin.spec.ts`). |
| S2 | auth portal-sign-in "another tenant's link is unknown here" | `federation.ts authorization()` sent tenant A's redirect URI to tenant B's issuer; kn-identity's `origin-tenant-callback` rule refuses it, so the page had no methods. | `redirectUriFor(issuer)` in `sign-in.ts`, shared with `authorizeUrl`. |
| S3 | auth password-recovery 5 ("the expired page offers a new link"), sign-in-pages logo | Raw-page matches missed minijinja's `&#x2f;`, which #709 decoded only in `hrefOf`. | Match the `decodeEntities` text. |
| S4 | auth sign-in-pages "a label row translates the method's label" | The case wrote `area: 'identity'` on a key kn-identity's package does not ship: `messageAreaReserved` (`core-metadata/src/ui_messages.rs:69`). Label rows are identity copy whatever their area. | Drop `area`. |
| S5 | auth mfa "the MFA settings have their defaults and bounds" | The guessing limits are hidden from the tenant admin, so its write is 404 like its read (#714 changed the read). | Expect 404. |
| S6 | auth password-policy "a platform admin unlocks a user of another tenant" | core-2's `/internal/identity-security/admissions` answered 503 "core-authz database busy" while its authorization follower lagged (intermittent, product). | `claimPassword` mints again after a 503 with `Retry-After`, up to 30 s. |
| S7 | metadata-contract 4 | #724 added `x-kn-principal-email` to kn-protocol's vocabulary (`validate.mjs`), not to the suite's `KN_VOCABULARY`. | Add it. |
| S8 | conformance-notify `version.digests` | `inputs/kn-notify/kn-package.json` stale since #609. | Copy kn-protocol's file; `distribution.py check` now compares kn-notify's copy byte for byte, as kn-mcp's and kn-observability's. |
| S9 | conformance-notify `route.ui-claim` | `conformance/kn-notify.json` expected a pass; kn-notify has no HTTP route, so the kit skips it. | Expect `skipped`; `p5.yaml` 34 expected passes. |
| S10 | modules billing "a portal member lists and reads only their own subscription" (+21 skipped) | Spec p4/12 C5: the install grants no profile anything, so the gate's PORTAL user (Standard User) has no read on `kn_billing_subscriptions`. | The case grants its profile read for the case (`grantPortalRead`) and removes it after. |
| S11 | modules entitlements "a canceled subscription deletes the member's row…" (+12 skipped) | The cancel event's `created` was the create's second, so kn-billing treated it as no newer. | `cancel()` sends `created = now + 1` (entitlements and billing). |
| S12 | authz profiles "the seven built-in profiles hold their core grants" | Core's package grants System Administrator `MANAGE_SANDBOXES` (p6/03) and `MANAGE_EGRESS` (p6/10). | Expected list. |
| S13 | platform-modules cli-commands "records search finds a record by its display value" | The test collection had no searchable field; search indexes only searchable fields and the display field (p2/32 R5). | `title` is `searchable`. |
| S14 | platform-modules cli-commands "a platform admin creates a tenant…" | The audit row is written after the create answers; the case read once. | Poll 30 s. |
| S15 | platform-modules mcp "a record created through a tool is … in its history" (+6 skipped) | `scratchCollection` (`support/mcp.ts`) made the collection without `trackHistory`. | `trackHistory` for that scratch. |
| S16 | platform-modules tenant-relay-ui "the relay page is on the setup hub…" | Strict mode: two links match `/email relay/i`. | `getByTestId('setup-item-kn-notify.email-relay')`. |
| S17 | platform-modules config-items "an items apply creates…"; ui-runtime builder "history restores as a new version" | 503 `DATABASE_BUSY` "Authorization is converging" under load. | `whileBusy` (platform-modules) retries a 503 with `Retry-After` for 30 s, as the fixtures do (#433); the builder's `open` loads the page again after one. |

## Split: product causes (other sessions)

| # | Cases | Defect | Fix | Security path |
|---|---|---|---|---|
| P1 | conformance-notify `port.answer-shape`, `port.idempotent` | The kit's `TestPlatform::port_call` (`kn-module/src/testing.rs:1524`) sends no caller claim; kn-notify's `Call::parse` answers 400. | `port_call` signs a caller claim with `source: port`. | kn-sdk-rust kit |
| P2 | conformance-notify `job.idempotent` | The retention job's output `cutoff` is from now (`retention.rs:80`), so a repeat of a run id answers a different body. | Cutoff from the call's `dueAt`. | yes (kn-notify) |

## Undetermined (need a live stack)

| # | Cases | What is known | Next step |
|---|---|---|---|
| U1 | platform-modules observability request log 5 (diagnostic 1's U1/U2) | Rows found, `status` null, `filter[status]` matches nothing. The edge records the status on the entry span (`kn-edge/src/proxy.rs:356/409/681`). | Compare Tempo search `select()` with `/api/traces/<id>`. |
| U2 | modules isolated-ui "(browser) a frame that loads a second document is torn down…" (diagnostic 1's U3) | Retry inserts no frame. | Local trace. |
| U3 | config packages-page "export packs a bundle…" (diagnostic 1's U5) | The POST answers 200; no download. | Local repro. |
| U4 | platform-modules mcp-config "a flow applies inactive…" (+10 skipped) | `TREE_INVALID` on the first run; `core-config/src/tree.rs:557` gives no detail. | Log the validator's errors. |
