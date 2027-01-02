# P5.10 — Portal sign-in: invites and magic links (security)

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-17: "approve everything and continue on the plan";
> drafted 2026-11-17). Q1 and Q2 are taken as recommended under that instruction (§5). ✅ Built
> (2026-11-19, [#665](https://github.com/kelta-io/kn-dev/pull/665); §10 records the build's departures).
> **Security slice**: the reviewer bot reviews this spec on
> its PR, and §9 answers each finding. Its code PRs touch security paths (all of `kn-identity/`;
> kn-shell `src/auth/**` and `src/boot/**`; kn-core's `crates/core-authz/` for the view admission
> of C16 and the sign-in data) and wait for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-notify (two mail templates), kn-sdk-web (one
> type), kn-shell, kn-dev (monorepo directories) · **Extractor session:** p5/10 extraction,
> 2026-11-17 · **Implementer session:** p5/10 build, 2026-11-18
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc.

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, AT =
`kelta-auth/src/main/resources/templates`, W = `kelta-worker/src/main/java/io/kelta/worker`, M =
`kelta-worker/src/main/resources/db/migration`, UI = `kelta-ui/app/src`, E = `e2e-tests/tests`.
Kelta Next prefixes: KI = `kn-identity/crates/kn-identity/src`, KIT =
`kn-identity/crates/kn-identity/templates`, I = a tenant issuer (`<issuer base>/<slug>`). This spec
extends [spec p5/02](02-sign-in-methods.md) (sign-in methods) and spec p2/17 (invitations) and
changes nothing they do not name.

## 1. Scope

Inventory rows: `core.identity-data.portal-users`, `identity.magic-link-login`.

A tenant serves outside people (customers, patients, members) as `PORTAL` users: they hold no
password and sign in with a link mailed to them. Today 5 tenants do this (183 portal tokens, 85
portal users). The slice makes these jobs work:

- **Invite.** An admin creates a `PORTAL` user and the user gets a mail with a one-time sign-in link
  (the portal invite). A resend mails a new link. The tenant's portal seat limit
  (`quota.max-portal-users`, spec p2/06) caps how many portal users it has.
- **Magic link.** On the tenant's sign-in page a portal user types their email and gets a one-time
  sign-in link. The link signs them in, and they land in the portal.
- **The portal in the shell.** A signed-in `PORTAL` user lands on the tenant's portal home, inside
  the app chrome, with the portal's menu and pages (route area `portal`, spec p2/33).
- **Audit.** Every invite, link request, sign-in and refusal is an audit entry (spec p2/11).

The slice adds:

- the `auth-methods` kind `magic-link` (spec p5/02's catalog), served for `PORTAL`;
- two purposes of the one link machinery (README design call 3): `MAGIC_LINK` and
  `PORTAL_INVITE`, claim links that sign a user in instead of setting a password;
- kn-identity's routes `POST I/magic-link` (the request) and `GET`/`POST I/magic-link/…` (the
  landing and the redemption);
- `PORTAL` targets for spec p2/17's invite command `POST I/user-invitations` and for its automatic
  invite on create;
- the portal home: the manifest's `home`, seeded routes `core.portal` and `core.portal.home`, the
  `portal` area for views and menus.

It moves no gate suite. Its cases are in `acceptance/auth/` (README → Definition of done), with the
disposable Mailpit sink of the Phase 2 stacks. Slice p5/11 builds the headless portal and
self-signup on this slice's links (→ How later slices extend this one).

### Terms

| Term | Meaning |
|---|---|
| portal user | A user whose `userType` is `PORTAL` (spec p1/06). It holds no password credential in this slice. |
| sign-in link | A claim link (spec p1/09a) of purpose `MAGIC_LINK` or `PORTAL_INVITE`. Redeeming it starts a session; it sets no password. |
| magic link | A sign-in link of purpose `MAGIC_LINK`, which the user asked for on the sign-in page. |
| portal invite | A sign-in link of purpose `PORTAL_INVITE`, which an admin's invite (or the automatic invite on create) mailed. |
| offered | A `magic-link` method is offered to a user when it is enabled, its `userTypes` holds the user's `userType` and its `profiles` is absent or holds the user's profile (spec p5/06's offer check). |
| eligible | A user may receive a sign-in link when the user is `ACTIVE`, has an email, is not a grant holder (an effective platform-admin grant, C11), and a `magic-link` method is offered to them. |
| the landing | `I/magic-link/continue`, the page a mailed link opens. |

### The `magic-link` method kind (extends spec p5/02)

- `auth-methods.kind` serves `magic-link`. It needs no provider: `provider` must be null (p5/02
  rule 3), and there is at most one `magic-link` row per tenant (p5/02 rule 5,
  `AUTH_METHOD_DUPLICATE`).
- `magic-link` serves `userTypes` `PORTAL` only (`400` `AUTH_METHOD_NOT_SERVED` at
  `/data/attributes/userTypes/<i>` for `INTERNAL`; Q2). `mfa` serves `never` only until slice 05.
- No row is seeded. A tenant that has a portal adds one (`{name: "magic-link", kind: "magic-link",
  userTypes: ["PORTAL"]}`); the five portal tenants get theirs from `kn-migrate-from-kelta` (Phase 7).
- p5/02's lockout guard is unchanged: it requires a usable `INTERNAL` method, which a `magic-link`
  row never is, so a `magic-link` row neither satisfies nor trips it.
- **Sign-in data** (`GET /internal/identity/sign-in/{tenantId}`): a `magic-link` method is sent like
  any method, with no member of its own. The schema `sign-in-data.v1` gains the kind in its `kind`
  enum (a minor version, `v1.3`).

### The sign-in page (changes spec p5/02)

**One page for every user type** (D1). p5/02 drew one section per method whose `userTypes` holds
`INTERNAL`, and left "the portal's page" to this slice. This slice draws **one section per enabled
method, whatever its `userTypes`**, in p5/02's order (`position`, then `name`). Nobody is identified
before sign-in, so the page cannot know a visitor's type; each method checks the user it finds
(p5/02 for the password post, p5/06 step 11 for `oidc`, C5 here for a magic link). A tenant labels
its methods (p5/02 C15), so a portal method reads, say, "Customers: email me a link".

The `magic-link` section (KIT `signin.html`):

```html
<section class="method" id="method-<name>" data-method-kind="magic-link" aria-label="<label>">
  <form method="post" action="<I>/magic-link">
    <input type="hidden" name="auth_request" value="…">
    <input type="hidden" name="method" value="<name>">
    <label for="method-<name>-email"><module.kn-identity.magic-link.email></label>
    <input type="email" id="method-<name>-email" name="email" autocomplete="email" required maxlength="320">
    <button type="submit" id="method-<name>-submit" class="btn-secondary"><module.kn-identity.magic-link.submit></button>
  </form>
</section>
```

`label` is the method's label, else `module.kn-identity.sign-in.method.magic-link` ("Email me a
sign-in link"). The page's `form-action` (p5/02 Headers) gains nothing: the action is under `I`.

### The request (`POST I/magic-link`)

Form `auth_request`, `method`, `email`. Under p2/11's pre-authentication admission, like a password
post (the client address's permit, its `Retry-After`).

1. The pending request is found and its browser binding matches (09a C5). Otherwise the "Sign-in
   error" page (`400`); an expired or unknown `auth_request` restarts `authorize_url` as 09a does.
2. The sign-in data is read (fail closed: 09a's `503` page). The method named `method` must be
   enabled and of kind `magic-link`; otherwise the sign-in page re-renders with
   `#magic-link-failed` and `sign-in.failed` reason `method-not-offered` (user `null`).
3. `email` is trimmed and lower-cased (`Locale.ROOT`-equivalent: ASCII and Unicode simple lower case,
   as core's user email rule). One that is empty, longer than 320 characters or has no `@` re-renders
   the page with `#magic-link-invalid` ("Enter an email address."), status `200`, and records
   nothing.
4. **The answer is the same for every address** from here on: the page "Check your email"
   (`#magic-link-sent`, status `200`) with the address as typed (autoescaped), the TTL in minutes,
   and a link back to the sign-in page for the pending request. It is sent no sooner than
   `identity.sign-in.min-failure-ms` after the post arrived, whatever was done (C6). The floor
   hides timing only while the mint path (the lock, the sealed intent, the outbox row) ends inside
   it: the setting's documented minimum must exceed that path's p99, and a mint that overruns the
   floor is a `WARN` metric `identity_magic_link_floor_overrun_total` (no label but the tenant).
5. In one `TenantTx` of the tenant, the user is looked up by email. Then, in order, the first that
   holds decides, and only the last one mints:
   - no user: `sign-in.failed` reason `unknown-login`, `actor.login` the address (p2/11 Q4's rule),
     user `null`;
   - the user is not `ACTIVE`: reason `inactive-user`;
   - the method is not offered to the user (type or profile): reason `method-not-offered`;
   - the user is a grant holder (an effective platform-admin grant, p5/06): reason
     `method-not-offered` (C11);
   - under the user's `UserLock` (09b), taken before the count so parallel posts cannot all pass
     it: the user's `MAGIC_LINK` links created in the last `identity.magic-link.window-seconds`
     number `identity.magic-link.max-links` or more: reason `throttled` (new);
   - otherwise, still under that lock, a `MAGIC_LINK` link is minted (C3) and its mail
     intent committed in the same transaction (p2/17 R10), with the pending request's id and
     `sha256(binding)` in the link row (C7). `claim-link.created` records it.
6. No refusal reason reaches the browser, a log line at `INFO` or above, or a metric label.

### The landing and the redemption

The mail's link is `I/magic-link/continue#<token>`: the token is in the fragment, so no server, log
or proxy sees it (09a's claim link rule). `<token>` is 32 CSPRNG bytes, base64url; only its SHA-256
is stored.

**`GET I/magic-link/continue`** answers the landing page (`200`, 09a's headers): the heading
`module.kn-identity.magic-link.continue.heading` ("Sign in to {tenant}"), one form
`POST I/magic-link/redeem` with the hidden `token` (filled from the fragment by the page's one
hashed script, as the claim page does) and `csrf`, and the button `#magic-link-continue`. It sets
the landing cookie (named as p5/06's federation cookie with `-ml` for `-fed`: on https
`__Host-<name>-<tenant id>-ml`, so one per tenant; `HttpOnly`, `Secure` on https, `SameSite=Strict`,
`Path=/`, no `Domain`, `Max-Age` 600) to a fresh 32-byte value whose SHA-256 is the form's `csrf`.
The page's script removes the fragment from the address bar and history (`history.replaceState`)
once it has copied the token. **A `GET` never redeems** (C8), so a mail scanner that fetches the
link spends nothing.

**`POST I/magic-link/redeem`** (form `token`, `csrf`, and `confirm` on the second post of the
other-browser case below), under p2/11's pre-authentication admission like the request:

1. `sha256(landing cookie)` must equal `csrf`, else the "Sign-in error" page (`400`),
   `sign-in.failed` reason `magic-link-invalid` (user `null`), and the link is not looked up (C8).
2. The link is looked up by the token's hash **in the `TenantTx` of the issuer path's tenant**, so
   another tenant's token is unknown here (RLS) and answers the same "Link expired" bytes. Unknown, a purpose other than `MAGIC_LINK` or
   `PORTAL_INVITE`, expired, revoked or redeemed: the "Link expired" page (`400`,
   `#magic-link-expired`: "This sign-in link is invalid, expired or was already used." and a link to
   the tenant's shell sign-in, below), `claim-link.redeem-failed` with its reason (p2/11). Every case
   answers the same bytes.
3. The sign-in data is read (fail closed: 09a's `503` page). In one `TenantTx` under the user's
   `UserLock`, the link is re-read and the user checked: `ACTIVE`, unchanged since the mint (core's
   `statusChangedAt` and email, as 09a's redeem), still eligible (a `magic-link` method offered,
   not a grant holder). A failure revokes the link (`revoke_reason` `ineligible`) and answers the
   "Link expired" page; `sign-in.failed` records its reason (`inactive-user`, `method-not-offered`).
4. **Another browser confirms the account first** (login CSRF, C8). When the link carries no
   pending request whose binding cookie in this browser matches the link's `sha256(binding)`, and
   the post has no valid `confirm`, nothing is redeemed: the page "Continue as {masked email}"
   (`#magic-link-confirm`, `200`; the address masked as `j•••@example.com`) answers with the same
   form plus a hidden `confirm`, a fresh 32-byte value whose SHA-256 is stored on the link row for
   300 s. Only a post whose `sha256(confirm)` matches goes on to step 5. Someone who mails a victim
   their own link therefore cannot sign the victim in with one click: the page names the account.
5. Otherwise, in that transaction: the link is redeemed (`redeemed_at`), every other open sign-in
   link of the user is revoked (`superseded`), the browser's existing session of this tenant, if
   any, is purged (09b), a **new** session is created (a fresh id: C10) with `authMethod` the
   method's `name` and `auth_time` now, `POST /internal/users/{userId}/logins` stamps the sign-in,
   and `sign-in.succeeded` records `method` `magic-link`, `authMethod` and `purpose`. The landing
   cookie is cleared.
6. **Where it goes** (C7). Every `Location` is absolute:
   - The link carries a pending request that is still open, and the request's binding cookie in this
     browser matches the link's `sha256(binding)`: `303` to the issuer origin plus that request's
     `authorize_url` (09a stores its path and query). The
     authorize endpoint finds the new session and answers the client with a code, as for any
     signed-in browser (09a).
   - Otherwise, for a `PORTAL` user whose tenant's `identity.portal.landing-app` names an active app
     with `initiateLoginUri`: `303` there with `iss` appended (spec p5/11 C9, the landing app).
   - Otherwise (another browser, an invite, an expired request): `303` to the tenant's shell sign-in,
     `<platform.ui-base-url or platform.public-base-url>/<slug>/login`, the base the claim page's
     "Continue" link uses (spec p1/11 X4). The shell starts the code flow, and authorize answers it
     from the session with no page. With neither setting, the page "You are signed in"
     (`#magic-link-signed-in`, `200`).

### Portal invites (extends spec p2/17)

`POST I/user-invitations` (p2/17's command: an OIDC session with `MANAGE_USERS` for the target's
tenant, a PAT refused by the `credential-issuance` tag, a grant holder's target only by a platform
admin) takes a `PORTAL` target too:

- An `INTERNAL` target keeps p2/17's `FIRST_PASSWORD` link, unchanged.
- A `PORTAL` target gets a `PORTAL_INVITE` link, TTL `identity.portal-invite.ttl-seconds`, mailed
  with `user.portal_invite`. It needs an eligible target: not `ACTIVE`, or no email, answers p2/17's
  `400` `INVALID_PAYLOAD`; no `magic-link` method offered to the target answers `409`
  `MAGIC_LINK_NOT_OFFERED` (new); a grant holder target (C11) answers the same `409`, whoever asks. A password credential does not matter: the invite sets none.
- A resend supersedes the user's open sign-in link (one open link per user, p2/17 R3). The answer is
  p2/17's `202` with its pending receipt; the link and its URL are never in it.
- **Automatic invite on create** (p2/17 R7, `identity.auto-invite-on-create`): a `PORTAL` user
  created `ACTIVE` with an email gets a portal invite through p2/17's delivery work, when eligible;
  an ineligible one is decided `SUPPRESSED_INELIGIBLE` (`TARGET_INELIGIBLE`), with no mail.
- **Creating a portal user** is the generic `POST /api/users` with `userType` `PORTAL` (spec p1/06),
  under the users' write rules and core's quota stage: at `quota.max-portal-users` it answers `409`
  `QUOTA_EXCEEDED`, `meta.quota` `quota.max-portal-users` (spec p2/06 R8, C3, C4: `ACTIVE`, `LOCKED`
  and `PENDING_ACTIVATION` portal users count, staff seats do not, and a reactivation is checked
  like a create). There is no portal-invite endpoint (C12). The seeded users pages offer "New portal
  user" (C14).

### Sign-in links (the claim link machinery)

- `identity.claim_link.purpose` gains `MAGIC_LINK` and `PORTAL_INVITE`; kn-identity's delivery
  purposes gain the two, each a link purpose, with the fixed templates `user.magic_link` and
  `user.portal_invite` (KI `delivery/crypto.rs` `Purpose`; the intent's AAD binds the purpose, p2/17
  R11). A sign-in link has no `credential_epoch` fence of its own meaning: it is minted against the
  user's subject generation, as p2/17's links are, so any change p2/17 R13 names (email, status,
  type, deletion, a new grant) revokes it.
- **One open link per user**, as today's partial unique index: a portal user only ever holds sign-in
  links (p2/17 R2 keeps `FIRST_PASSWORD` and `ADMIN_RESET` for `INTERNAL` users), so a new magic link
  supersedes an open invite and the reverse. The newest link wins.
- The mint path is 09a's (`claim::mint`), with the purpose and TTL fixed by the route, never by
  input. `POST I/claim-links` (the operator's hand-over) still refuses a `PORTAL` target.
- **Retention.** A sign-in link that is redeemed, revoked or expired is deleted, with its final mail
  intent, `identity.sign-in-link.retention-days` after it ended, by the background task
  `link cleanup`, which runs every kind's retention (hourly, one `TenantTx` per tenant, bounded batches; restartable). Other
  purposes keep today's retention.
- **Mail.** `user.magic_link` (`firstName?`, `actionUrl`, `expiresAt`, `tenant.brand`) and
  `user.portal_invite` (the same) are packaged in kn-notify's package with the other identity
  templates (p5/02 D5), `transactional: true`. Subjects: "Your sign-in link for {{ tenant.name }}"
  and "You have been invited to {{ tenant.name }}". The token is never in a subject.

### The portal in the shell

- **The home.** `GET /api/ui/manifest` gains `data.attributes.home`: a route name, chosen by the
  caller's type: `core.app` for `INTERNAL`, `core.portal` for `PORTAL`, and `null` when that row is
  not in the caller's routes (disabled, or missing). The shell's fallback after sign-in (no return
  path, or one it refuses, p1/11 R5) becomes "the home": it opens `home`'s path, or the not-found
  page when `home` is null. A return path a `PORTAL` caller may not open shows not-found, as for any
  caller (p2/33 R1).
- **Seeded rows** (core's package): `ui-routes` `core.portal` (`/portal`, area `portal`, chrome
  `none`, a `redirect` to `core.portal.home`, no permissions) and `core.portal.home`
  (`/portal/home`, area `portal`, chrome `app`, a `view` target `core.portal.home`, no
  permissions); `ui-views` `core.portal.home` (area `portal`: a heading block with
  `core.portal.home.heading`, "Welcome", and a slot `portal.home` for the tenant's blocks). A tenant
  retargets `core.portal` like `core.app` (p2/33 R2) or edits the view.
- **The area `portal` for views and menus.** `ui-views.area` gains `portal`; menu items' `areas`
  (`ui-menu-items.v1`) gain `portal`; kn-sdk-web's `MenuArea` gains `'portal'`. A `portal` route's
  `view` target must name a `portal` view (`routeTargetUnavailable` otherwise), and a `portal` view
  holds no setup block (p2/41's `VIEW_SETUP_CODE`). **View admission** (p2/29): a `PORTAL` caller
  renders only `portal` views (any other area answers `404`, as a denied view does, R5 of p2/33); an
  `INTERNAL` caller renders `portal` views only with `VIEW_SETUP` (the builder's preview).
- **The chrome.** A `portal` row with chrome `app` renders the app chrome with the area `portal`: the
  active menu's items whose `areas` holds `portal` or is absent and whose route the caller has
  (p2/22's usable rule), the user menu (Setup, API tokens and the account rows are absent, since a
  `PORTAL` caller's table holds none of them), and sign-out.

### Settings

kn-identity's (`identity` namespace, platform and tenant scopes unless noted, read live):

| Key | Schema | Default |
|---|---|---|
| `identity.magic-link.ttl-seconds` | integer 300–3600 | 900 |
| `identity.magic-link.max-links` | integer 1–20 | 3 |
| `identity.magic-link.window-seconds` | integer 60–3600 | 900 |
| `identity.portal-invite.ttl-seconds` | integer 3600–1209600 | 604800 |
| `identity.sign-in-link.retention-days` | integer 1–365 (platform) | 30 |

### Copy

Packaged `ui-messages` rows of area `identity` (p5/02 → Copy), `en` text:

| Key | `en` |
|---|---|
| `module.kn-identity.sign-in.method.magic-link` | `Email me a sign-in link` |
| `module.kn-identity.magic-link.email` | `Email` |
| `module.kn-identity.magic-link.submit` | `Email me a sign-in link` |
| `module.kn-identity.magic-link.invalid` | `Enter an email address.` |
| `module.kn-identity.magic-link.failed` | `Sign-in by email link is not available. Use another method.` |
| `module.kn-identity.magic-link.sent.heading` | `Check your email` |
| `module.kn-identity.magic-link.sent.body` | `If {email} belongs to an account that can sign in by email, a sign-in link is on its way. It works once and expires in {minutes} minutes.` |
| `module.kn-identity.magic-link.sent.back` | `Back to sign in` |
| `module.kn-identity.magic-link.continue.heading` | `Sign in to {tenant}` |
| `module.kn-identity.magic-link.continue.submit` | `Continue` |
| `module.kn-identity.magic-link.expired` | `This sign-in link is invalid, expired or was already used.` |
| `module.kn-identity.magic-link.expired.again` | `Request a new link` |
| `module.kn-identity.magic-link.signed-in` | `You are signed in. You can close this page.` |

`core.portal.home.heading` (`Welcome`) is core's, area `app`.

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 11 Headless portal and self-signup | a `MAGIC_LINK` landing on a public connected app's redirect URI with a one-time code, redeemed at `/oauth2/token` with PKCE (README design call 4); the app's redirect URIs as the allowlist; self-signup (a `PORTAL` user created through core, then a portal invite) behind the bot challenge | the link purposes, the request's equal answer, the throttle |
| 05 MFA | serves `mfa.required` on a `magic-link` row | the request and the landing |
| 03 Password recovery | its `PASSWORD_RESET` purpose on the same machinery | the sign-in purposes |
| later (`oidc` for `PORTAL`) | `oidc` serving `PORTAL` (p5/06 → How later slices extend), when a tenant needs it | the page |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A user is `INTERNAL` or `PORTAL`; the type is set at create and does not change. A portal user starts with no password credential. | `M/V167__portal_identity.sql:10-23`; `W/service/PortalUserService.java:94-99`; archived spec `1-portal-identity.md:113` |
| R2 | An admin with `MANAGE_USERS` invites a portal user by email; the invite creates the user `ACTIVE` with type `PORTAL`, and mails a one-time sign-in link valid for 7 days. | `W/controller/PortalUserAdminController.java:59-127`; `PortalUserService.java:94-99,134-169` |
| R3 | Re-inviting an existing portal user mails a fresh link and creates no second user. | `PortalUserService.java:83-87`; `PortalIdentityScenarioTest.java:31-110` |
| R4 | An email that belongs to an internal user cannot become a portal user. Kelta Next refuses it as any taken unique value: `400` `unique` at `/data/attributes/email` (spec p2/05, p1/03 R15); today's `409` is not kept. | `PortalUserService.java:79-81` |
| R5 | Portal seats are capped by `maxPortalUsers`, apart from staff seats. | `W/service/TenantTierQuotas.java:46-47`; `PortalUserService.java:108-117` |
| R6 | A portal user asks for a sign-in link on a page with one email field; the answer is the same "Check your email" page whatever the address. | `A/controller/PortalLoginController.java:62-78`; `AT/portal-login-sent.html:32-40`; `E/auth/portal-login.spec.ts:32-47` |
| R7 | Only an `ACTIVE` `PORTAL` user of that tenant gets a link; an internal user never signs in this way. | `A/service/PortalLoginService.java:86-96` |
| R8 | A link works once, expires after 15 minutes, and only its SHA-256 is stored; at most 3 links per user per 15 minutes are sent. | `PortalLoginService.java:44-45,101-117,180-184`; `M/V167:54-88` |
| R9 | A used, expired or unknown link answers one error page with a way to ask for a new one. | `AT/portal-login-error.html:39-43`; `E/auth/portal-login.spec.ts:100-116` |
| R10 | A redeemed link signs the user in, and the app then signs in through OIDC with no page; the user lands in the tenant's app. | `PortalLoginController.java:89-119`; `PortalLoginControllerTest.java:77,110` |
| R11 | A portal user is refused every `/api/admin/**` route and never gets the all-data exemptions. | `G/authz/RouteAuthorizationFilter.java:286-292`; `W/filter/CallerContextFilter.java:113-116` (kept by spec p2/25 R15, R16) |
| R12 | The built-in `Portal User` profile holds only `API_ACCESS`. | `M/V167:31-46` (kept by spec p2/25 R17) |
| R13 | Invites, link requests and sign-ins are security log entries naming the actor, target and result. | `W/service/SecurityAuditLogger.java:44,73-100`; `PortalLoginService.java:94,107,124,186,220,224` |
| R14 | The link mail names the tenant, carries the link and says when it expires. | `M/V167:93-117` (`portal.invite`, `portal.login-link`) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Magic link is an `auth-methods` kind** (`magic-link`, `PORTAL` only), offered on the tenant's one sign-in page in the tenant's order. Today a separate `/portal/login` page exists for every tenant, enabled or not. | yes | README design call 2: one method catalog. A tenant without a portal shows no email-link form. |
| C2 | **One sign-in page** with every enabled method, whatever its `userTypes` (D1). | yes | The visitor's type is unknown before sign-in; every method checks the user it finds. |
| C3 | **Sign-in links are claim links** of purposes `MAGIC_LINK` and `PORTAL_INVITE`, minted and mailed through p2/17's sealed intents and kn-notify. No `portal_login_token` table. | no | README design call 3. Revocation on user changes (p2/17 R13), one open link per user and the outbox come for free. |
| C4 | **The portal invite is p2/17's invite command** on a `PORTAL` user, and the automatic invite on create; the user itself is created through `POST /api/users`. `POST /api/admin/users/portal-invite` goes. | yes | One user-create path (validation, quota, audit, history) and one invite path. Guiding rule 1. |
| C5 | **The offer check runs on the user found**: type, profile (`profiles`), `ACTIVE`, not a grant holder, at the request and again at redemption. A link minted before a method was disabled or the user changed cannot be redeemed. | yes | p5/06's rule for every method; today verify checks only `ACTIVE` and `PORTAL`. |
| C6 | **The request answers in equal time**: the mail is an intent committed in the request's transaction and sent by kn-identity's delivery worker, and the answer waits for the failure floor. Today the mail is sent inline, so a known address answers slower. | no | Account enumeration by timing (ASVS V2.1, V6.3). |
| C7 | **The same browser resumes its request**: a link redeemed in the browser that asked for it continues that pending authorization (its client and return path); any other browser lands on the shell's sign-in. Today verify always redirects to `{ui}/{slug}/app`. | yes | The user returns where they started; another device still works, as today. |
| C8 | **A `GET` never redeems**, and the redemption is a post bound to a landing cookie. Today `GET /portal/login/verify?token=` consumes the link. | yes | Mail scanners prefetch links and spend single-use tokens; the token in a query reaches logs. The landing cookie stops a cross-site post of a token the attacker holds into a victim's browser; the confirm page (redeem step 4) stops the other form of login CSRF, a victim clicking an attacker's own link, by naming the account before any session starts. |
| C9 | **Re-invite supersedes the old link** and refuses an inactive target. Today a re-invite leaves earlier links valid and mails an inactive user a link that cannot work. | yes | Reference bug fixed: one open link per user. |
| C10 | **A new session id on every sign-in**, and the browser's earlier session of the tenant ends. Today the verify handler saves the authentication into the existing HTTP session. | no | Session fixation (ASVS V7.2.4). |
| C11 | **A grant holder never signs in by email link**, and `magic-link` does not serve `INTERNAL` (Q2). | yes | A mailbox must not be the only factor of a platform admin. Today the flow is portal-only, so the case did not arise. |
| C12 | **No `portal-invite` endpoint and no `REINVITED` status**: create answers `201` with the user; the invite answers p2/17's `202` receipt. The CLI's `users portal-invite` (spec p5/21 §4) becomes `records create users` with `userType` `PORTAL` (p5/21 R4) and `users invite` (p5/21 C22): no new command. | yes | C4. |
| C13 | **Seats are counted by status** (`ACTIVE`, `LOCKED`, `PENDING_ACTIVATION`), checked on a reactivation too, and refused with `409` `QUOTA_EXCEEDED`; today every status counts, only creates are checked, without a lock, with `429`. | yes | Already spec p2/06 C3, C4, C6; restated because R5 depends on it. |
| C14 | **The seeded users pages** offer "New portal user" (the record form over `users` with `userType` `PORTAL` and the profile `Portal User` preset) and show `userType`; the user detail's Invite action shows for an eligible portal user. | yes | Spec p2/41: setup screens are views. Today `UsersPage` has an "Invite Portal User" dialog. |
| C15 | **The portal home**: the manifest's `home` and the seeded `core.portal` rows; a portal user lands on the portal, not `/app`. | yes | Spec p2/33 Q3 gives `PORTAL` callers only `portal` rows, so `/app` would be not-found. |
| C16 | **`portal` views and menu items**, and the view admission by caller type. | yes | Without them a `portal` route has nothing to show, and a portal user could read an `app` view's tree. |
| C17 | **Audit as structured entries** (p2/11): `claim-link.*` gain `purpose`; `sign-in.succeeded` gains `method` `magic-link` and `purpose`; `sign-in.failed` gains the reasons `throttled` and `magic-link-invalid` and `authMethod` (when the attempt named a method). The submitted email is `actor.login`, never interpolated into a line. Today the service lines interpolate the raw email (log injection) and nothing is written for a refused invite. | yes (audit API) | README → Definition of done. |
| C18 | **Spent links are deleted** after `identity.sign-in-link.retention-days`. Today no job deletes `portal_login_token` rows. | no | Retention: a table of hashes nobody reads. |
| C19 | **Branded copy and mail**: the pages and mails take the tenant's theme and copy (p5/02 C8, C9, C17). Today the portal pages say "Kelta Platform". | yes | p5/02. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Tenant from the session, `?tenant=` or the custom-domain `Host` | The tenant is the issuer path's (09a Topology 3; p5/02 C6). Custom domains are later. | `A/controller/PortalLoginController.java:131-148` |
| The "couldn't determine your organization" page | C7 and the tenant issuer: every page knows its tenant. | `AT/portal-login.html:49-52` |
| `portalAuth.redirectUris`, `inviteRedirectUri` | Slice p5/11 (the headless portal): the allowlist becomes a portal connected app's redirect URIs (`signInLinks`). An invite lands on the app through `identity.portal.landing-app` (spec p5/11 C9). | `W/controller/PortalAuthSettingsController.java:70-160` |
| `portalAuth.selfSignupEnabled` and `/portal/api/signup` | Slice p5/11: an app's `selfSignup` and `POST I/portal-signups`. | `A/controller/PortalSignupController.java` |
| `/portal/api/login/request`, `/portal/api/login/verify` | Slice p5/11 (README design call 4): `POST I/sign-in-links` and the link-code at `POST I/oauth2/token`. | `A/controller/PortalAuthApiController.java` |
| Telehealth visit links minting `PORTAL_LOGIN` tokens | Telehealth is a Phase 6 module; it will ask for a link through a port when it is built. | `W/controller/TelehealthController.java:190-196` |
| The access token's `auth_method` `sso` for portal users | A quirk of having no local credential; the session's `authMethod` is the method's name. | `A/service/KeltaTokenCustomizer.java:222-224` |
| `display_name` concatenation | Display names come from core's `users` (spec p1/06). | `PortalLoginService.java:196` |
| The anonymous `public` route area | Q1: no job. Portal users reach the portal by signing in; today's UI has no public page. | `UI/App.tsx:723-728`; spec p2/33 Q1 |
| The per-IP fixed-window filter | p2/11's pre-authentication admission (the client address's permit) and the edge's opt-in login-page limit cover it. | `A/filter/PortalPublicRateLimitFilter.java:84-102` |
| The invite's `firstName`/`lastName` update on re-invite | Names change through `PATCH /api/users`. | `PortalUserService.java:83-87` |

## 5. Open questions

### Product decisions (taken as recommended under "approve everything and continue on the plan")

- **Q1. The anonymous `public` route area: build it now?** README row 10 names it, after spec
  p2/33 Q1 deferred it "to portal sign-in in Phase 5, when a job needs it". The reference has no
  public page (`UI/App.tsx` has only login, unauthorized and callback before sign-in), and portal
  sign-in needs none: a portal user opens the portal's URL, the shell signs them in, and they land
  on the portal home (C15). A public area would need an anonymous manifest read, anonymous view
  renders (an exception to p2/29's "never anonymous") and an edge admission for unauthenticated API
  reads. *Recommendation:* not now; `public` stays refused (`routeAreaUnknown`) until a tenant
  needs a page before sign-in, then one slice adds it with those three pieces. If yes, it adds a
  security review of anonymous reads to this slice.
- **Q2. Magic link for `INTERNAL` users?** Today only portal users can sign in by email link.
  *Recommendation:* no. A link mailed on request makes the mailbox the only factor; for staff, whose
  sessions reach tenant data and setup, that is weaker than a password plus slice 05's MFA. The
  kind serves `PORTAL` only (C11), and serving `INTERNAL` later is one served value. If yes, the
  lockout guard would count a `magic-link` row, and grant holders stay excluded (C11).

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. One sign-in page for all user types** (C2) rather than a separate portal page. A separate
  page needs the visitor's type before sign-in: a parameter on the authorization request (which
  the shell cannot know either: portal routes have no path prefix, p2/33) or a second client. The
  methods' own offer checks already make the page safe to share, and the tenant labels each method.
- **D2. Sign-in links are claim links** (C3). One hashed-token table, one open link per user, one
  revocation consumer and one delivery machinery serve first password, admin reset, magic link and
  invite; slice 03 adds its reset purpose the same way.
- **D3. The invite reuses `POST I/user-invitations`.** The target's type picks the purpose. The
  command's authority (an OIDC session with `MANAGE_USERS`, no PAT) and its receipt are p2/17's.
- **D4. Resume only with proof of the same browser** (C7): the link stores `sha256(binding)` of the
  pending request that asked for it. A link opened elsewhere cannot continue someone's pending
  request, so a stolen link starts a session only in the thief's own browser (the job of any magic
  link) and never hands a code to another browser's client.
- **D5. The home is a manifest attribute**, not a shell constant: core knows the caller's type, and
  a tenant retargets `core.portal` like `core.app`.

## 6. Test map

`portal` = `acceptance/auth/tests/portal-sign-in.spec.ts` (`forSlice('p5/10')`): the cases under `P5.10 portal sign-in › <users|method|request|redeem|shell> ›`, 34 in all. They typecheck and list; none has run against a stack.

| Rule | Test | Where |
|---|---|---|
| R1, C4 | `portal › an admin creates a portal user through the users API`; `portal › a user's type cannot change` | black-box |
| R2, C4, R14 | `portal › creating an active portal user mails a portal invite`; `kn_identity::it::portal::auto_invite_chooses_the_portal_purpose` | black-box; kn-identity |
| R3, C9 | `portal › a resend mails a new link and the old one no longer works`; `portal › an inactive portal user cannot be invited` | black-box |
| R4 | `portal › an internal user's email cannot be reused for a portal user` | black-box |
| R5, C13 | `portal › a portal user create at the portal seat limit is refused`; spec p2/06's `quota-enforcement.spec.ts` | black-box |
| R6, C6 | `portal › the request answers the same page for every address`; `portal › a malformed email answers the invalid notice`; `kn_identity::it::portal::request_answers_after_the_floor_whatever_the_outcome` (known and unknown answers fall in one interval above the floor, not only both at or above it), `::no_reason_reaches_the_answer_or_a_log_line` | black-box; kn-identity |
| R7, C5, C11 | `portal › only an eligible portal user gets a link`; `portal › a magic-link method does not serve internal users`; `kn_identity::it::portal::a_grant_holder_gets_no_link` | black-box; kn-identity |
| R8, C3 | `kn_identity::it::portal::parallel_requests_mint_at_most_the_window` (N concurrent posts, at most `max-links` links) | kn-identity |
| R8 | `portal › a link works once`; `portal › an expired link is refused`; `portal › the fourth request in the window sends nothing`; `kn_identity::claim::tests::sign_in_links_store_only_the_hash` | black-box; kn-identity unit |
| R9 | `portal › a used, expired or unknown link answers one page` | black-box |
| R10, C7 | `portal › a link opened in the same browser continues the pending sign-in`; `portal › a link opened in another browser lands on the shell sign-in`; `kn_identity::it::portal::without_a_shell_base_the_redeem_answers_signed_in` | black-box; kn-identity |
| R9, redeem step 2 | `portal › another tenant's link is unknown here` | black-box |
| R11, R12 | spec p2/25's `caller-context.spec.ts` cases, now with a portal user's session: `portal › a portal session is refused admin routes` | black-box |
| R13, C17 | `portal › every outcome is an audit entry`; `kn_identity::it::portal::the_email_is_actor_login_only` | black-box; kn-identity |
| C1 | `portal › the config type serves magic-link with no provider and one row`; `portal › the sign-in page shows the magic-link section only while it is enabled` | black-box |
| C2 | `portal › one page shows internal and portal methods in order`; `kn_identity::pages::tests::every_enabled_method_has_a_section` | black-box; kn-identity unit |
| C3 | `kn_identity::it::portal::a_new_link_supersedes_the_open_one`, `::a_user_change_revokes_open_sign_in_links`, `::claim_links_refuse_portal_targets` | kn-identity |
| C5 | `portal › a link is refused once the method is disabled`; `portal › a link is refused once the user is deactivated` | black-box |
| C8 | `portal › opening the link redeems nothing until Continue`; `portal › a redeem without the landing cookie is refused`; `portal › another browser confirms the account before signing in`; `kn_identity::it::portal::the_landing_cookie_is_host_prefixed_strict_and_per_tenant` (the exact `Set-Cookie`) | black-box; kn-identity |
| C10 | `kn_identity::it::portal::redemption_starts_a_new_session_and_ends_the_old` | kn-identity |
| C12 | `portal › the invite of a portal user answers the pending receipt and needs a magic-link method` | black-box |
| C14 | `kn_core::ui_seed::tests::users_pages_offer_a_new_portal_user` | kn-core unit |
| C15 | `portal › a portal user lands on the portal home`; `portal › the manifest's home follows the caller type`; `kn_shell src/auth/returnPath.test.ts › the fallback is the manifest home` | black-box; kn-shell unit |
| C16 | `portal › a portal caller renders only portal views`; `portal › a portal route must target a portal view`; `portal › an internal caller previews a portal view only with VIEW_SETUP`; `kn_core::views::tests::a_portal_view_holds_no_setup_block`; `kn-shell src/chrome/menus.test.ts › portal items show in the portal area` | black-box; kn-shell unit |
| C18 | `kn_identity::it::portal::spent_sign_in_links_are_deleted_after_retention` | kn-identity |
| C19 | `kn_notify::template::tests::portal_templates_render_the_brand` | kn-notify unit |

kn-identity's `docs/asvs.json`: V6.3.1 (enumeration) gains `request_answers_after_the_floor_whatever_the_outcome`;
V7.2.4 gains `redemption_starts_a_new_session_and_ends_the_old`; V6.6.x (out-of-band) gains
`sign_in_links_store_only_the_hash` and the black-box cases of R8.

## 7. Contracts touched

kn-protocol (first, rule 9):

- `packages/core/collections/auth-methods.json`: `kind` gains `magic-link`;
  `schemas/internal/sign-in-data.v1` → `v1.3` (the kind);
- `schemas/ui/ui-menu-items.v1` (`areas` gains `portal`); `ui-views`' `area` gains `portal`;
  `schemas/ui/ui-manifest.v1` gains `attributes.home` (a route name or null);
- `modules/kn-identity/package/platform/setting-definitions.json` (the five settings);
  `modules/kn-identity/package/records/ui-messages.json` (the copy keys); `kn-module.json`;
- `modules/kn-notify/package/records/message-templates.json` (`user.magic_link`,
  `user.portal_invite`), its `kn-module.json`;
- the `event-types` rows `claim-link.*` (`purpose`), `sign-in.succeeded` (`method` `magic-link`,
  `purpose`), `sign-in.failed` (`throttled`, `authMethod`) and their attribute schemas;
- the error codes `MAGIC_LINK_NOT_OFFERED` (kn-identity's JSON:API errors).

kn-core: the served kind and user type (`crates/core-metadata/src/auth_methods.rs`), the
manifest's `home`, the view admission and the route target check, the seeded `ui-routes`,
`ui-views` and `ui-messages` rows, the users pages (C14). kn-identity: the page section, the three
routes and their route-table snapshot, the purposes (`migrations/0012_sign_in_links.sql`: the
`purpose` checks of `claim_link` and `delivery_intent`, the template mapping), the delivery
eligibility, the cleanup task. kn-shell: `src/auth/returnPath.ts` and the boot landing (security
paths), the chrome's area. kn-sdk-web: `MenuArea`. kn-notify: the two templates.

## 8. Docs to update

- kn-identity `CLAUDE.md` (the package map: `magic_link`, the cleanup task) and `.claude/docs/`
  (`claim-links.md`: the sign-in purposes; `pages.md`: one page for every type); `docs/asvs.json`.
- kn-core `docs/config-types.md` (`auth-methods` kinds), `docs/ui-routes.md` (the portal rows, the
  views' area, `home`).
- kn-shell `CLAUDE.md` (the home, the portal area).
- kn-dev: this status line; `specs/p5/README.md` (row 10's status; Rows moved out: `users
  portal-invite` → C12); `specs/p5/02-sign-in-methods.md` → How later slices extend (one page, D1);
  `specs/p2/17-invites-admin-reset.md` R2 (pointer: `PORTAL` targets from p5/10);
  `specs/p2/33-routes-navigation.md` Q1 (pointer: Q1 here); `specs/p5/21-cli-records-flows-admin.md`
  §4 (C12); `acceptance/auth/README.md`; the two inventory rows' notes.

## 9. Review dispositions

An independent reviewer read the spec and its cases on PR #650 (2026-11-17). Each finding and what
changed:

| Finding | Disposition |
|---|---|
| 1. Login CSRF: a victim clicks the attacker's own link in another browser and is signed in as the attacker | Redeem step 4: in another browser the first post answers "Continue as {masked email}" with a stored one-time `confirm`; only the confirmed post starts the session. C8 corrected; case `another browser confirms the account before signing in`. |
| 2. Parallel requests pass the throttle count | Request step 5: the `UserLock` is taken before the count; `parallel_requests_mint_at_most_the_window`. |
| 3. Cross-tenant redemption unspecified | Redeem step 2: the lookup runs in the issuer tenant's `TenantTx`; case `another tenant's link is unknown here`. |
| 4. The floor hides timing only if the mint path ends inside it | Request step 4: the floor's minimum exceeds the mint path's p99, an overrun is counted; the kn-identity test compares the two intervals. |
| 5. The landing cookie name lacked the tenant id | Landing: `__Host-<name>-<tenant id>-ml`, as p5/06; `the_landing_cookie_is_host_prefixed_strict_and_per_tenant` checks the exact `Set-Cookie`. The script also drops the fragment from history. |
| 6. The automatic invite (default true) mails every new user and supersedes the link under test | Cases: `setup()` and every user create turn `identity.auto-invite-on-create` off, except the case that tests it. |
| 7. Duplicate method answers `409`, provider `AUTH_METHOD_PROVIDER_UNEXPECTED` | Cases fixed to p5/02 rules 3 and 5. |
| 8. The disabled-method case could pass by spending the link | The case waits for the section to leave the sign-in page, then redeems once. |
| 9. `authorize_url` is a path | Redeem step 6: every `Location` is absolute (issuer origin plus `authorize_url`). |
| 10. Contract gaps: `magic-link-invalid`'s event, eligibility and grant holders, the redeem's admission | Terms (eligible), redeem steps 1 and the admission, the invite's grant-holder `409`, C17. |
| 11. Rules with no test | Added: the malformed email case, the `VIEW_SETUP` preview case, the setup-block unit test, the signed-in page test. `/api/users` is dropped from the admin-route case (R11 is `/api/admin/**` only). |

## 10. Build notes

What the build settled that the spec left open, and where it departs:

- **Migration `0012_sign_in_links.sql`**: `0010` was taken by p5/07's `linked_via` `jit` and
  `0011` by p5/03's recovery links. It builds on `0011`: it widens `0011`'s named purpose,
  revoke-reason, template and link checks, reuses its `pending_key` and `binding_hash` (a magic
  link and a reset link resume a pending request alike), and adds the confirmation columns. It
  drops `0003`'s unnamed automatic-invite check by definition and recreates it named.
- **One open link per class** (p5/03 C6). "One open link per user" (C9, D2) means one open
  credential-class link: a new sign-in link supersedes an open invite, reset or sign-in link, and
  redeeming one revokes the other open credential-class links (redeem step 5). An open
  `EMAIL_VERIFICATION` link stays open through both
  (`kn_identity::it::portal::a_sign_in_link_leaves_the_verification_link_open`).
- **`signin::by_email`** is p5/03's lookup, shared: one non-`SERVICE` user by normalized email in
  any status.
- **Versions**: kn-identity module 1.10.0 and kn-notify 2.7.0, after p5/03's 1.9.0 and 2.6.0.
- **The landing's `form-action`** is `'self'` plus the shell's origin plus each usable client's
  redirect-URI origin. Chromium applies `form-action` to every redirect of a form navigation, so
  the redeem's `303` to a resumed client or to the shell needs its origin listed.
- **The magic-link form** carries a hidden `authorize_url` beside `auth_request`, as the password
  form does, so an expired pending request restarts at its authorize URL.
- **A redeem without a matching landing cookie** answers the "Sign-in error" page with the
  request-expired text (`sign-in.request-expired`), records `sign-in.failed` reason
  `magic-link-invalid` (user `null`) and looks nothing up.
- **Invites and other-browser opens always confirm first.** A portal invite was not asked for by a
  sign-in page, so it has no pending request to resume: its first post always answers the
  confirmation page (redeem step 4).
- **Another user's session in the redeeming browser** is purged best effort in a transaction of
  its own, under that user's lock, after the redeem commits; the new cookie replaces it either
  way, and a failed purge leaves a record that expires.
- **The overrun counter** `identity_magic_link_floor_overrun_total` has no label: kn-identity's
  metric labels are closed sets, never an address or an outcome. The cleanup counts
  `identity_sign_in_links_deleted_total`.
- **Retention keeps a link that delivery work references**: the automatic invite's `delivery_work`
  row (p2/17 R7) keeps its intent, whose foreign key restricts the delete. Such a portal invite
  stays until its work row goes.
- **The claim page refuses a sign-in link** (`MAGIC_LINK`, `PORTAL_INVITE`) as an expired link, so
  a portal invite never sets a password.
