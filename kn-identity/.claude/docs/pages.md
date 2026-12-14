# Tenant pages: sign-in methods, theme and copy

Spec: kn-dev `specs/p5/02-sign-in-methods.md`. Code: `crates/kn-identity/src/pages.rs`,
`pages/read.rs`, `pages/theme.rs`, `pages/copy.rs`, `core_client/sign_in.rs`, `templates/`.

## The sign-in data read

`core_client::sign_in::read` calls core's
`GET /internal/identity/sign-in/{tenantId}?locales=…[&orgNode=…]` with `KN_INTERNAL_TOKEN`, bounded by `identity.core-call.timeout-ms` and a 256 KiB body cap. The
answer carries the enabled `auth-methods` rows, the tenant-scope theme and the identity copy.

- It is read on every render and every password check. Nothing is cached (rule 3), so nothing
  needs invalidating.
- The answers map as follows:
  - `404` with `{"reason":"tenant-not-active"}`: `TenantNotActive`.
  - Any other `404`: `RouteMissing`. This is a core older than p5/02, so deploy core first.
  - `400`: `LocalesRefused`. This is a kn-identity bug.
  - Anything else: `Unavailable`.
  - An answer for another tenant id is also `Unavailable`.
- `pages::read::sign_in_data` logs each failure once per tenant and event per minute
  (`Throttle`, `Identity::sign_in_log`):
  - `WARN sign-in-data.unavailable`
  - `ERROR sign-in-data.route-missing`
  - `ERROR sign-in-data.locales-refused`
  - `INFO sign-in-data.tenant-not-active`
  - `ERROR sign-in-data.unseeded`, for data with `seeded: false`
- The locales sent come from `copy::locales`: the pending request's `ui_locales` (read from its
  `authorize_url`) first, then `Accept-Language` by `q`. Every tag is lower-cased and checked
  against the `ui-messages` pattern. `*` and duplicates are dropped, and at most 8 tags are sent.
  A request's input can change which copy shows. It can never stop the page from rendering.
- The stub core (`testing::StubCore`) answers per `SignInStub`: `Seeded` (default), `Data`,
  `Fail`, `Hang`, `NotActive` or `RouteMissing`. `sign_in_reads()` lists the reads.

## The branding node

Spec: kn-dev `specs/p9/08-node-settings-and-branding.md` R14–R17, C8. Code: `pages/branding.rs`,
`delivery/node.rs`.

- A page is branded by one org node, picked by `pages::branding_node` in kn-dev spec p9/10
  R30's order (08's R15 with the custom host's node):
  1. (a) the picked assignment's node (`Pending.org_node`, set by the picker's step-up; the
     consent request's `assignment.pick.node`), for the consent page and the sign-in and MFA
     steps after the pick;
  2. (b) the request's hint: `kn_org_node` on the original authorize URL, read from the pending
     state's `authorize_url` as `ui_locales` is (`Pending::branding`), when the authorization
     has no host node, or when the hint names the host node or a node below it
     (`Grant.host_hint`, judged once at authorize; `Branding::of_grant`);
  3. (b′) the host node (`Grant.host_node`, the node of the custom host the redirect URI names);
  4. (c) outside an authorization only, the page's own `kn_org_node` query parameter:
     forgot-password, magic-link, claim and verify-email;
  5. (d) the root.

  Test: `pages::branding::tests::branding_node_order`.
- A hint counts only as one UUID other than the root (`Uuid::try_parse` on a single
  `kn_org_node`). Anything else, an external key included, is no hint and never an error.
- A node other than the root goes to core's read as `orgNode`. Core answers `orgNodeId` (the
  node it resolved, `null` for the root or a node it does not hold) and `brandName` (sign-in data
  v1.5; both read as `null` from an older core). The pages carry `orgNodeId` on: a form's action
  keeps `kn_org_node=<orgNodeId>` (`branding::with_node`), so the post's answer is branded alike.
- R16: the node only brands. It never picks or preselects an assignment, never changes the
  methods or a credential check, and never reaches a code, a grant, a token or the audit log.
  Sign-out pages and the error pages before a request is proven stay at the root, except that a
  sign-out whose checked post-logout URI is on a custom host is branded by that host's node
  (kn-dev spec p9/10 R29, `Branding::host`).
- The `<title>`, the logo's `alt`, the name shown without a logo and every `{tenant}` of the copy
  take `brandName` (re-checked: 1–100 characters, not blank, no control or format character),
  else the tenant's name. The theme is handled as before.
- Mail (R17, C8): `delivery::node::of_recipient` takes the recipient's default node (02 R15's
  rule over the live assignments, read in the queueing transaction under the user lock). It is
  frozen on the intent (`org_node_id`), sent to kn-notify as `orgNode`, and every mailed link to
  an identity page carries it as `kn_org_node`; never the root, and never the asking page's node.
- The stub core records each read's node (`sign_in_nodes()`) and answers a node of `add_node`
  with its brand (`set_brand`; the tenant id for the root's).

## The discovery node (kn-dev spec p9/09 R20, R21)

- `pages::discovery_node` picks the node whose methods a sign-in page offers: the custom host's
  node, else the node a picker's other-method link named (`Pending.discovery_node`), else the
  root. The `kn_org_node` hint and the picked assignment's node brand the page only. It goes to
  core as `discoveryNode`; core answers `discoveryPath` (the node, then its ancestors).
- `SignInData::page_methods` lists the tenant-wide methods and the node-bound ones whose node is
  on that path; each still renders as `#method-<name>`. A post or start names a method by name,
  and any enabled one may be started.
- `form#home-realm` shows when `homeRealmForm` is true (`federation::discover::action`); a miss
  is the same page with `#home-realm-none` (copy key `module.kn-identity.sign-in.home-realm-none`).
- The stub core records each read's `(discoveryNode, homeRealmDomain)` (`sign_in_queries()`).

## Fail closed, fail open

- **Closed:** the sign-in form (`GET I/login`), its post and direct login answer `503`. A failed
  read gives the built-in unavailable page with `Retry-After: 1`, or direct login's JSON `503`.
  Unseeded data gets the same answer. kn-identity never guesses which methods a tenant offers.
- **Open:** every other tenant page renders with the built-in look and the packaged copy, and
  keeps its usual status. These pages are the claim, change-password, sign-out, message and
  error pages. `tenant_pages` / `tenant_pages_in` pick `Pages::for_data` or `Pages::for_tenant`.
- **Forgot password** (`GET`/`POST I/forgot-password`, kn-dev spec p5/03, `recovery`) is closed:
  it needs the sign-in data to know the password method is offered, and answers `404` while
  `identity.password-reset.enabled` is false. The post answers one page for every address after
  the failure floor. The sign-in form links to it (`#forgot-link`) when recovery is on. The
  verify page (`I/verify-email`) is open; it never submits itself. Both, and `I/claim`, send
  `no-store` and `no-referrer`.

## Password post and direct login (C12)

`SignInHow::password_method` is the data's `password` method for `INTERNAL` users. Core's seeded
row lists `["INTERNAL", "PORTAL"]` (Craig, 2026-11-15: "Serve PORTAL now"), so a PORTAL user with
a password signs in on the form. The page still shows sections only for rows whose `userTypes`
holds `INTERNAL`. The type check is made per row, and the stub core's default data mirrors the
seed.

- **None:** `check_password` sets the failure floor and records `method-not-offered` (a
  coalescing window, no user). It answers `Checked::NotOffered`. It does no lookup, runs no hash
  and counts nothing.
- **A user whose type the method does not sign in:** `check_credential(…, offered: false)`
  reads the credential but runs only the dummy hashes. No branch is taken whatever the
  password. The attempt is counted like a wrong password and recorded as `sign-in.failed`
  `method-not-offered` (`audit::events::method_not_offered`, individual).
- The form re-renders, and direct login answers the same `401 invalid_credentials` body as a
  wrong password.

`sign-in.succeeded` gains `authMethod` (the row's name) once kn-sdk-rust's `SignInSucceeded`
has the field. The marked spot is `audit::events::sign_in_succeeded`.

## Rendering

`Pages::with` sets these per-render globals on a clone of the parsed environment:

- `lang`
- `t`: the copy table, keyed without the `module.kn-identity.` prefix
- `color_scheme`
- `theme_style`
- `tenant_name`
- `brand`: `brand.html`, the logo or the tenant name

The sign-in page shows one `section.method` per served method (`password`, `oidc` with a ready
provider, kn-dev spec p5/06, and `magic-link`, kn-dev spec p5/10), whatever its `userTypes`: one
page serves internal and portal users, and each post checks the type it offers (p5/10 C2). Sections are ordered by `position`, then `name`, with a
`.method-divider` between two of them. The password section holds 09a's form byte for byte. With
no section, `#no-method` shows. A section's label is taken from the first of these that exists:

1. the `label.auth-methods.<name>.label` row
2. the row's `label`
3. `sign-in.method.<kind>`

An `oidc` section is a form posting to `I/federation/start` (`auth_request`, `authorize_url`,
`method`) with one button, `method-<name>-submit` (`.btn-secondary`), labelled
`sign-in.method.oidc` with `{provider}` the provider's `displayName`. A refused callback renders
the page with `#federation-failed` naming that method (`SignInForm.federation_failed`). The CSP's
`form-action` lists each oidc method's authorization endpoint origin (`form_origins`), since the
start answers `303` there.

A `magic-link` section is a form posting to `I/magic-link` (`auth_request`, `authorize_url`,
`method`) with an email field `method-<name>-email` (320 characters at most) and one button,
`method-<name>-submit`. A refused method or an unreadable answer renders the page with
`#magic-link-failed`, a malformed address with `#magic-link-invalid`
(`SignInForm.magic_link`). `templates/magic-link.html` (`Pages::magic_link_sent`,
`magic_link_continue`, `magic_link_confirm`, `magic_link_expired`, `magic_link_signed_in`) holds the
"Check your email" page (`#magic-link-sent`, the same for every address), the landing with its
Continue form (`#magic-link-continue`; the script copies the fragment into `#token` and drops it
from history), the other-browser confirmation (`#magic-link-confirm`, the masked address
`p•••@domain`), the expired page (`#magic-link-expired`) and the signed-in page
(`#magic-link-signed-in`). The landing's `form-action` is `'self'`, the shell's origin and each
usable client's redirect-URI origin, since the redeem answers `303` to one of them.

The federation confirmation page (`Pages::federation_confirm`, `templates/federation-confirm.html`,
`ConfirmForm`) shows the user's masked email (`a***@domain`) and one password field, posts to
`I/federation/confirm` with the hidden `link_request`, and shows an alert after a wrong password. `.claude/docs/federation.md` has the flow.

The MFA pages (kn-dev spec p5/05, `.claude/docs/mfa.md`) post the hidden `mfa_request`:

- the challenge page: a TOTP field posting to `I/mfa/challenge`, and a `<details>` toggle with
  the recovery-code form posting to `I/mfa/recovery`;
- the enrolment page: the seed in groups, the `otpauth://` URI and an inline SVG QR code
  (`mfa::qr`), whose issuer is the label's prefix and comes from the tenant's display name. One
  code field posts to `I/mfa/enrol`;
- the codes page: the recovery codes shown once, a `data:` download link and the continue
  button (`I/mfa/continue`).

Each page has a cancel form (`POST I/mfa/cancel`, `303` to the sign-in form). Every MFA page and
redirect is `Cache-Control: no-store`, and the pages send the usual CSP and security headers
(`mfa::it::every_mfa_page_is_no_store`, `mfa_pages_send_the_csp`). The CSP's `img-src` takes no
`data:` for the QR code: it is inline SVG.

## Theme

`theme::Look::of` re-checks every token value as `^#[0-9a-f]{6}$`. One bad value drops the whole
theme (no style, no logo) and logs `ERROR theme.invalid` with the theme's name, never the value.

- Token names come from the vendored `schemas/ui-theme-tokens.v1.schema.json`. Unknown names
  are skipped.
- The style text is exact:
  - `light` or `dark`: `:root{--kn-<token>:#rrggbb;…}`
  - `system`: both maps, the dark one under `@media (prefers-color-scheme: dark)`, plus
    `<meta name="color-scheme" content="light dark">`
- The CSP's `style-src` adds the style's sha256. No page sends `'unsafe-inline'`.
- Logo URLs are parsed again (WHATWG). Only `https` with a host and no userinfo is accepted, and
  the serialized URL is written. The logo follows the mode:
  - `light`: the light logo
  - `dark`: the dark logo, else the light one
  - `system`: the light logo, with the dark one as a `<picture>` source
- `img-src` lists the logo origins, else `'none'`.
- `style.css` reads `var(--kn-<token>, <built-in color>)`.

## Copy

- Every user-visible string is a `ui-messages` key under `module.kn-identity.`, and the code
  names it as a `copy::Key`.
- `package/records/ui-messages.json` is kn-protocol's
  `modules/kn-identity/package/records/ui-messages.json`, read through the link `package`. It is
  embedded:
  - It is the fallback when the read fails.
  - It fills in any key the data lacks, one key at a time.
- A plural map reads as its `other` form.
- `{tenant}` is filled with the tenant display name. Every text is plain and autoescaped.
- API error `detail`s use the packaged `en` text (`Key::en`, `Message::en`).
- A new key goes into kn-protocol (`kn-protocol/modules/kn-identity/package/`), which `package` links
  to, so there is nothing to copy (kn-dev spec ops/monorepo D6). After the edit, run
  `node scripts/module-packages.mjs && pnpm run check` in `kn-protocol/`. `pages::tests::packaged_copy_equals_the_package` fails if a template or a
  `Key` constant names a key the package lacks.
