# P6.16 — Billing checkout and portal return to an approved customer app (security)

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [billing external return gate evidence](../../reports/p6-billing-external-return-gate.json), billing v0.6.2). Design approved by Craig on 2026-12-25.
> **Repos:** kn-billing, kn-dev (acceptance, inventory), kn-protocol (if a shared schema is required).
> **Reference:** Legacy billing module `allowedReturnOrigins` and `successUrl`, `cancelUrl`, `returnUrl`; deliberately omitted by spec p4/12 C8/C14/C33. Current `kn-billing/crates/kn-billing/src/routes/{mod,checkout,portal}.rs`, `module/package/module-settings.json`; KN p10/15 external customer app, p4/06 redirect answer and settings claim, p5/08 connected apps.

## 1. Scope

An external customer app sells a tenant's plans via existing Stripe hosted checkout and portal.
A person completes or abandons checkout or changes a payment method and returns to the app,
without a caller-selected redirect host. This is required where the customer app owns its billing
account experience; otherwise the existing KN shell landing/link can be the reviewed destination.
Keep existing shell defaults for existing callers and avoid recreating caller-controlled absolute
URLs from the source contract.

## 2. Rules and contracts

| # | Rule | Design |
|---|---|---|
| R1 | No configured external return profile → current shell return URLs exactly as p4/12 C8. Requests with no selector continue unchanged. A selection of missing/disabled profile fails `422 BILLING_RETURN_PROFILE_UNKNOWN` before creating a Stripe session, without reflecting input. | Preserve existing `success-path`, `cancel-path`, `portal-return-path` joined to signed `route.ui`. Max one initial external return profile prevents unnecessary configuration complexity. |
| R2 | A setup administrator explicitly configures one named external profile with exact registered HTTPS origin (ASCII lower-case DNS, default port, no wildcard, path, query, fragment, userinfo, IP, trailing dot or ambiguous encoding), fixed relative plain paths `successPath`, `cancelPath`, `portalPath` following existing `plain_path`, module settings validated at write. Cannot allow caller-supplied absolute URLs, `Origin`, `Referer`, return-path fragment or query. No scheme-relative, `%` encoded, dot-segment, backslash, `//` or URL authority confusion. | `external-return` module install setting, default null. Signed `route.settings` read per call, never client headers. Admin must validate exact origin is one of tenant's active public connected-app redirect origins (p5/08 C16) at configuration and review. Existing module settings generic validation cannot query another config collection; choose the narrow registered origin verification below or explicit reviewed operator approval contract; no broad app registry read for module. |
| R3 | Customer app selects the single configured destination by closed `returnProfile: "external"` member in JSON:API command attributes. Existing requests without it retain shell. For checkout, `{data:{type:"checkout-sessions",attributes:{plan:<record-id>,returnProfile:"external"}}}`; for portal `{data:{type:"portal-sessions",attributes:{returnProfile:"external"}}}`. Reject unknown values and all legacy `successUrl`/`cancelUrl`/`returnUrl` rather than allowing them to influence host. | Extend checkout/portal route document schema and contract tests; only add selection to existing routes. Default shell behavior remains compatible; ensure existing documented envelope with no `attributes` for portal still works. |
| R4 | External return join uses URL parser exact normalized origin and existing `plain_path`; verify resulting scheme/host/port matches setting. The success/cancel/portal paths point to distinct routes if required by app; add status banner via route paths, not caller-provided query parameters. Session provider still Stripe. Never place customer id, user id, auth token, secret or untrusted data in configured return URL. | Refactor `return_url` to accept chosen approved profile only. Existing provider idempotency key per install/person/call; ensure same key + different plan/profile fails or same provider session response, no second charge. |
| R5 | Only billable member with existing `KN_BILLING__MEMBER` starts checkout/portal; provider response must use existing redirect answer HTTPS `checkout.stripe.com` / `billing.stripe.com`, host allowlist and no open redirect. Invalid or missing config fails closed before calling Stripe. | Existing p4/12 C6 C7 C19. The profile is a destination selection, never new permissions or payment method access. |
| R6 | External profile add/change/removal is audited and requires explicit setup approval/signoff. Removing profile stops new external redirects immediately (after existing config invalidation). Existing already issued Stripe sessions may return to their originally approved URL, so owner should maintain old safe route until session expiry. Destination app origin must be controlled by tenant. Neither CORS nor external origin permission widens as a side effect; no broad change to connected app policy. | Existing module setting admin and route setting claim, p4/03 consent widening if generic settings support this class. If setting consent cannot classify return host changes, add narrow billing-config validation/review rather than bypassing. |

### Registered-origin verification choices (decide before implementation)

**A (recommended for minimal surface):** an external return profile stores one exact owner-approved
HTTPS app origin and its three safe paths under setup-only module settings. Existing app registry
and module settings are reconciled in the deployment/approval checklist; the authenticated
administrator explicitly confirms the exact app registration in the same reviewed configuration
change. Core does not give the billing module `MANAGE_CONNECTED_APPS` or any access to auth app
secret/config records. The security boundary is a trusted setup admin publishing the exact origin,
server-side signed settings, and strict runtime URL policy. A user's request cannot select any URL
outside that trusted profile. A disabled external app requires the operator to remove its linked
return profile in the same change. Cutover preflight verifies the registration and profile.

**B (stronger automated binding, if reviewer deems necessary):** add a narrow read-only capability
that returns only whether a concrete exact origin is registered to a currently active public code
flow connected app of the route's signed tenant. No list, client secrets, redirect URIs or user
selection. Core evaluates on signed route/settings, or a scoped billing module capability with
current install consent; cache/invalidation fails closed. Then disable/delete the app invalidates
new external checkouts without operator action. This touches security paths and needs a core
contract/reviewer. Do not introduce app-context JWT claim, full connected-app object read, or
browser-trusted Origin merely to implement this job. One approved app-to-module relation is enough.

## 3. Review decisions

Craig approved a single exact admin-approved external return origin (choice A) with registered-origin preflight and path-only status convention on 2026-12-25. Rehearsal will establish exact routes and session lifetime.

- Q1: Does the external app need direct Stripe return after success/cancel/customer portal? If the
  shell landing with fixed link to app is acceptable and tested, keep p4/12 unchanged. Recommend
  direct approved profile because the customer's existing account experience is outside the shell.
- Q2: choose A exact admin-approved profile with registered-origin preflight (recommended minimal
  security surface), or B automated core origin verification if strict app lifecycle coupling
  required. No caller-supplied absolute URI accepted. Confirm path-only status convention.
- Q3: confirm config-change approval, rollback/session lifetime and test app profile. No live
  checkout or customer payment needed in rehearsal.

## 4. Test map and gate

The Phase 6 gate group `billing-external-return` is selected only after the independently reviewed
kn-billing 0.6.0 (or later compatible) release is pinned. Its seven black-box cases in
`acceptance/modules/tests/billing-external-return.spec.ts` exercise the exact installed version,
schema, module settings audit, default shell and external member routes, permission and cross-tenant
refusals, provider form fields, idempotent retries and profile/app retirement. The group also
runs the 53 expected billing conformance checks against the isolated conformance twin. The gate-only runner
capture proxy forwards billing's Stripe operations to the existing stripe-mock. It is transparent
unless the suite arms it, then records only session return URL fields and a digest of the checkout
idempotency key; for the test it models Stripe's same-key replay and different-parameters refusal
in front of the stateless mock. The pinned mock's successful portal session uses a canned
`*.dev.stripe.me` URL with a literal session-secret placeholder. The armed proxy adapts only
that exact fixture answer to a synthetic `billing.stripe.com` URL, allowing the unchanged Core
provider-host check to exercise its positive case. Unarmed proxy calls retain the original mock
answer, including the Phase 4/5 portal-host refusal. It has no production route, upstream selection,
or raw credential evidence. The Phase 4/5 lists count the new cases as later-phase cases and exclude them by rule.
The Phase 5 matching-release prerequisite remains unchanged. A passing module or synthetic proxy
test does not count as a production-rehearsal or external customer-browser gate.


| Rules | Proposed tests |
|---|---|
| R1/R2/R3 | `kn_billing::routes::tests::{shell_defaults_unchanged,approved_external_profile,unknown_or_disabled_profile,invalid_origin_or_plain_path,legacy_absolute_url_rejected}` incl. port/userinfo/IP/path/encoded/authority/wildcards, unknown setting keys, no signed claim, settings change. Package settings schema tests. |
| R4/R5 | `acceptance/modules/tests/billing-external-return.spec.ts`: Stripe-mock records exact success/cancel/portal return targets, default unchanged, explicit external selector, invalid selection no Stripe call, wrong member permission and cross tenant denied, duplicate idempotency key no second session, provider answer host still constrained and existing checkout/portal/webhook behavior preserved. |
| R6 / B if chosen | Setting approval and audit, removal after config convergence, disabled/app mismatch refused after fresh route claim; if B unit/integration core capability refuses nonbilling install, foreign tenant/app, inactive app, malformed origin and returns only bool. |
| R1–R6 | Staged external customer browser test with synthetic member and Stripe stand-in: checkout success/cancel return and portal/account return preserve app session safely, no auth token or payment/PII in URL, shell path regression; no live charges. Formal Phase 6 billing dependency/module conformance + Phase 5 pair on exact pin. |

Docs: update p4/12 C8, billing README/setup instructions, app profile example, module settings
schema/package and acceptance list; preserve historical gate evidence. Security review of module
routes and any new core check before implementation. Report actual test results only.
