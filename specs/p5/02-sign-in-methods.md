# P5.02 — Sign-in methods and tenant sign-in pages (security)

> **Status:** ✅ Built (2026-11-16: kelta-io/kn-protocol#230 and #231, kelta-io/kn-sdk-rust#90, kelta-io/kn-core#266,
> kelta-io/kn-identity#89, merged before the monorepo move). Spec reviewed (Craig, 2026-11-14: "i will accept your recommendations"; Q1 and Q2 decided as recommended, §5). Security slice. The reviewer bot reviewed it (kn-dev#569, 22 findings, all accepted and fixed: §9).
> Its code PRs need Craig's review and never auto-merge (README → Q5).
> **Repos:** kn-protocol, kn-core, kn-identity, kn-notify (C17 only, Q1), kn-dev ·
> **Extractor session:** p5/02 extraction, 2026-11-14 · **Implementer session:** the p5/02 implementer session, 2026-11-15
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc.

Reference prefixes: A = `kelta-auth/src/main/java/io/kelta/auth`, AT =
`kelta-auth/src/main/resources/templates`. Kelta Next prefixes: KI = kn-identity
`crates/kn-identity/src`, KIT = kn-identity `crates/kn-identity/templates`.

## 1. Scope

Inventory rows: none of its own (README row 02: the foundation for slices 03, 05, 06 and 10;
ROADMAP → Catalogs, `auth-methods`). Its cases also cover `identity.password-login`, the sign-in
page row, whose job this slice changes (C8–C12). Carried here: branded sign-in (spec p2/23 Q1),
themed identity templates (spec p1/09a Q10).

A tenant admin chooses how the tenant's users sign in: which methods the sign-in page offers, in
what order, under what label, and which MFA rule each method applies to which profile. The choice
is a config type, `auth-methods`, with plan/apply, history and a seeded setup page. kn-identity
draws every tenant page (sign-in, claim, forced change, sign-out, error pages) from that data, the
tenant's theme (spec p2/23) and the tenant's copy (`ui-messages`, spec p2/41). Phase 5's other
identity slices then add a method kind each (06 `oidc`, 10 `magic-link`), serve the MFA rule (05)
and add their pages and mail to the same data (→ How later slices extend this one), without a
change to the row's shape.

The only kind this slice serves is `password`, so every tenant keeps exactly today's sign-in: the
seeded `password` row. What changes for a user is the brand on the page. It moves no gate suite:
its cases are in the new `acceptance/auth/` suite (README → Definition of done), which slice 23's
gate list adds.

### Terms

| Term | Meaning |
|---|---|
| method | One row of `auth-methods`: a way the tenant's sign-in page offers to sign in. |
| kind | What a method is: `password` here; `oidc` (06), `magic-link` (10), later `saml`, `passkey`. A kind is code: kn-identity serves it. |
| served | A kind, a user type or an MFA rule value for which code exists in the release. Only served values can be saved (Phase 2 design call 3, "catalog entries join with their engines"). |
| sign-in data | What core answers kn-identity for one page render (C7): the tenant's enabled methods, its theme and its identity copy. |
| tenant page | Every HTML page kn-identity serves under a tenant issuer (spec p1/09a → Topology). |

### The config type `auth-methods`

A core collection (`packages/core/collections/auth-methods.json` in kn-protocol, vendored by
kn-core like `message-templates`, spec p4/07 C28), `kind: config`, table `auth_method`, natural key
`name`, display field `label`. It has history, provenance, `ConfigChanged`, a generated JSON Schema
(`schemas/config/types/auth-methods.v1`), the tree round trip and the generated editor (spec p2/08,
p2/19, p2/31).

| Field | Type | Rules |
|---|---|---|
| `name` | `STRING`, natural key | required, 1–63, `^[a-z][a-z0-9-]*$`, immutable. The page's anchor (`method-<name>`) and the audit entries' `authMethod`. |
| `kind` | `STRING` | required, immutable, `enum` of the served kinds. This slice: `password`. |
| `label` | `STRING` | optional, 1–100, plain text. The method's visible name on the page. Null: the kind's packaged copy (`module.kn-identity.sign-in.method.<kind>`). A `ui-messages` row `label.auth-methods.<name>.label` translates it (spec p2/41 → In rows). |
| `position` | `INTEGER` | required, 0–999, default `100`. The page lists methods by `position`, then `name`. |
| `enabled` | `BOOLEAN` | required, default `true`. A disabled row keeps its place and settings but is not offered. |
| `userTypes` | `JSON`, schema `auth-method-user-types.v1` | required, default `["INTERNAL"]`: 1–8 unique user types this method signs in, each served. This slice serves `INTERNAL` and `PORTAL` (Q3); slice 10 adds the portal's page. |
| `provider` | `STRING` | optional, ≤ 100. The natural key (`name`) of the provider row a kind that needs one names. No kind of this slice needs one, so it must be null (C3). It stays a `STRING` holding that name, in the store and in the tree: slice 06 requires it for `oidc` and adds `x-kn-ref` `{type: <its provider type>, by: key, onDelete: restrict}` to it, with no change of type. (review finding 8) |
| `mfa` | `JSON`, schema `auth-method-mfa.v1` | required, default `{"required":"never"}`. The MFA rule (C5). |

`auth-method-mfa.v1` (kn-protocol `schemas/identity/`): an object, `additionalProperties: false`,
`required: ["required"]`:

- `required`: `never`, `always` or `profiles`;
- `profiles`: present only with `profiles`, 1–100 unique profile names (`profiles`' natural key),
  sorted on write.
- `acceptAmr` (v1.1, spec [p5/05](05-mfa.md) C3): on an `oidc` method only, 1–8 unique RFC 8176
  second-factor values the provider's ID token may report in place of an enrolment.

Spec [p5/05](05-mfa.md) C2 serves `always` and `profiles` and adds the checks 4a (each name in
`mfa.profiles` is a profile, `AUTH_METHOD_PROFILE_UNKNOWN` at `/data/attributes/mfa/profiles/<i>`;
a named profile is a restricting reference, so its delete is `409 IN_USE`) and 4b (`acceptAmr` only
on `oidc`, else `AUTH_METHOD_NOT_SERVED` at `/data/attributes/mfa/acceptAmr`).

Later slices may add optional members to both schemas (each a minor version with a default that
keeps today's behavior). No slice renames, retypes or removes a member.

**Permissions.** `readPermission`: `VIEW_SETUP` or `MANAGE_USERS`; `writePermission`:
`MANAGE_USERS`. Sign-in methods decide who gets into the tenant, which is user administration, not
application metadata. `moduleWrite` is not set: no module writes sign-in methods.

**Validation** (core's hook `auth-method-rules`, which also checks both `JSON` fields against their
schemas, since the pipeline does not, spec p2/23 §9):

1. The collection's own field rules (`400`, pointer at the field).
2. `userTypes` holds only served types (`400` `AUTH_METHOD_NOT_SERVED` at
   `/data/attributes/userTypes/<i>`).
3. `provider` is null for a kind that needs none (`400` `AUTH_METHOD_PROVIDER_UNEXPECTED` at
   `/data/attributes/provider`).
4. `mfa.required` is served (`400` `AUTH_METHOD_NOT_SERVED` at `/data/attributes/mfa/required`).
   This slice serves only `never` (C5).
5. At most one row per kind for a kind without a provider (`password`, `magic-link`), and one per
   (kind, `provider`) otherwise: `409` `AUTH_METHOD_DUPLICATE`, `meta.existing` the other row's
   name.
6. **The lockout guard** (C3): when the transaction commits, the tenant has at least one enabled
   row whose `userTypes` holds `INTERNAL`. Otherwise `409` `AUTH_METHODS_LOCKOUT`, `meta.userType`
   `INTERNAL`. (review finding 7) It is a commit-stage check, run once per transaction that wrote
   an `auth-methods` row, like `check_security_commit`, not a per-write hook: a config apply's
   `replace` (delete, then create) or a swap of two methods passes when its end state does. Every
   path that writes the type runs it: the record routes, a config apply, a package load
   (`load-core-metadata-package`, a module's package apply), a packaged-row reset and tenant
   provisioning. Every such transaction takes the tenant's config fence (annex p2/29 §3) before its
   row locks, so two concurrent writes cannot each disable the other's last method. A config plan
   runs the same check on the planned end state and marks the plan `blocked` with the same code,
   so a lockout shows at plan time, not only at apply.

**Access attributes** (review finding 6; spec p2/31 R18, R49). `kind`, `enabled`, `userTypes`,
`provider` and `mfa` carry `x-kn-access`: a plan that changes one of them on an existing row, or
creates or deletes a row, marks the step as an access step. A PAT then applies it only under
`config.apply.destructive-by-pat`, else `403` `DESTRUCTIVE_NEEDS_SESSION`, and the first apply's
consent lists it, as for grants. `label` and `position` are not access attributes.

**Seed.** Core's package seeds one row in every tenant (`metadata/system/records/auth-methods.json`,
packaged, so `kn migrate`'s `load-core-metadata-package` installs it in existing tenants and
provisioning in new ones): `{name: "password", kind: "password", position: 100, enabled: true,
userTypes: ["INTERNAL", "PORTAL"], mfa: {required: "never"}}`, `label` null (Q3). A tenant may edit it like any
packaged row; the lockout guard keeps it from being disabled or deleted while it is the only
`INTERNAL` method. (review finding 22) Provisioning writes the row in the transaction that creates
the tenant, so no tenant is ever routable without it. A tenant with **no** `auth-methods` rows at
all (as opposed to rows that are all disabled) is a platform fault: the sign-in data answers it with
`methods: []` and `seeded: false`, core logs `ERROR` `auth-methods.unseeded`, and kn-identity
answers the `503` page rather than the no-method page.

**Setup page.** Seeded `ui-routes` `core.auth-methods` (`/auth-methods`, setup category
`administration`, permissions `MANAGE_USERS`), `core.auth-methods.new` and `core.auth-methods.edit`,
with seeded `ui-views` of the same names, built like `core.themes` from the generated editor's
blocks (spec p2/19, p2/41). The `mfa` field's editor was the JSON field editor until slice 05: spec
[p5/05](05-mfa.md) C14 replaces it with `core.auth-methods.mfa-rule`, named by the two views'
`kn.config-editor` `fieldEditors`. No block is new here.

### Sign-in data (core → kn-identity)

`GET /internal/identity/sign-in/{tenantId}?locales=<l1>,<l2>,…` on core's internal listener
(`KN_INTERNAL_TOKEN`, plain JSON, kn-protocol `openapi/internal/identity-sign-in.yaml`, schema
`schemas/internal/sign-in-data.v1`). Read in one `TenantTx` of that tenant, `Cache-Control:
no-store`. kn-identity is the only caller (spec p1/09a → Topology 6 gains it).

```json
{
  "tenantId": "019a…",
  "methods": [
    {"name": "password", "kind": "password", "label": null, "position": 100,
     "userTypes": ["INTERNAL", "PORTAL"], "provider": null, "mfa": {"required": "never"}}
  ],
  "theme": null,
  "locale": "en",
  "messages": {"module.kn-identity.sign-in.heading": "Sign In", "…": "…"}
}
```

- `methods`: the enabled rows, ordered by `position`, then `name`. A disabled row is never sent.
- `theme`: the `ui-themes` row the tenant-scope value of `ui.theme.active` names, with `tokens`,
  `defaultMode` and `logo`, or `null`. Profile and user values are not read: nobody is signed in
  yet. `logo` keeps only the URLs whose origin is in the effective `edge.image-origins` (spec p2/05
  D11), so the page can load no image the platform did not allow. `density` is not sent: the pages
  have one layout.
- `locale` and `messages`: (review findings 3, 11) only the keys kn-identity's package ships
  (`module.kn-identity.*`) and the label rows of the methods sent (`label.auth-methods.<name>.label`,
  whatever their `area`). Each key's text is in the first of `locales` that has a row for it,
  matched as `ui-messages` does (exact tag, then the language), else in `en`. A plural map is sent
  as its `other` form. `locale` is the first of `locales` that matched any key, else `en`. The
  answer is capped at 256 KiB; a tenant cannot grow it, because the key set is the package's and
  each text is at most 2,000 characters.
- `locales`: kn-identity sends at most 8 tags, already normalized (below). Core answers `400` to a
  list it cannot read; that is a kn-identity bug, logged `ERROR`, and never reachable from a
  request's input (review finding 2).
- A tenant that is not `ACTIVE` answers `404` with `{"reason":"tenant-not-active"}`, as
  `/internal/tenants/{id}` does. kn-identity logs a `404` without that body (the route is missing:
  a core older than this slice) as `ERROR` `sign-in-data.route-missing`. **Deploy order:** core
  before kn-identity, so a split kn-identity never runs against a core without the route (review
  finding 13).

### Tenant pages (kn-identity)

Every tenant page is rendered per request from the sign-in data. kn-identity holds no copy of it,
so there is no cache to keep current (rule 3; C7). A page without a tenant (none in Phase 5) keeps
the built-in look and the packaged copy.

**Which read.** The sign-in form (`GET I/login`, and a re-render after a failed or expired post),
the password post (`POST I/login`) and direct login read the sign-in data before any password work.
`locales` is the pending request's `ui_locales` (in order), then the request's `Accept-Language`
(by `q`). (review finding 2) kn-identity normalizes the list before it calls core: it drops `*`,
every tag that does not match the `ui-messages` locale pattern after lower-casing, and duplicates,
then keeps the first 8. Input can therefore only change which copy shows, never whether the page
renders. When the read fails or times out (`identity.core-call.timeout-ms`):

- the sign-in form and the password post answer 09a's `503` page "Sign-in is temporarily
  unavailable" with `Retry-After`, check no password and count no failure: which methods are
  offered must never be guessed (fail closed). Direct login answers `503`
  `{"error":"temporarily_unavailable"}` with `Retry-After` (review finding 13);
- every other tenant page (claim, forced change, sign-out, error pages, `GET I/login` without a
  pending request) renders with the built-in look and the packaged copy, with its usual status, so
  a core outage never blocks a sign-out or shows a blank page;
- the failure is logged once per tenant per minute (`WARN`, `sign-in-data.unavailable`).

**The sign-in page** (KIT `signin.html`):

| Element | Markup |
|---|---|
| Title | the tenant's display name (spec p2/13 R7) |
| Document | `<html lang="<locale>">`, the sign-in data's `locale` |
| Brand | `<header id="brand">`: the theme's logo as `<img id="brand-logo" alt="<tenant display name>" referrerpolicy="no-referrer">`, else the tenant's display name as text in `<span id="brand-name">`. Which logo: `defaultMode` `light` the light logo; `dark` the dark logo (the light one when none); `system` the light logo in a `<picture>` with a `prefers-color-scheme: dark` source for the dark logo when there is one |
| Heading | `<h1>` with `module.kn-identity.sign-in.heading` ("Sign In") |
| Alerts | 09a's `.alert-error` (failed) and `.alert-warning` (expired), with their copy keys |
| Methods | one `<section class="method" id="method-<name>" data-method-kind="<kind>" aria-label="<label>">` per method in `methods` whose `userTypes` holds `INTERNAL`, in order; between two sections `<div class="method-divider" role="separator">` with `module.kn-identity.sign-in.divider` ("or") |
| Password section | 09a's form, unchanged: `#username`, `#password`, `#submit`, hidden `auth_request` and `authorize_url` |
| No method | when no section remains: `.alert-info` `#no-method` with `module.kn-identity.sign-in.no-method`, and no form |

Each kind renders its own section; the page knows no kind's markup but through the section the
kind's code supplies. A kind's section may hold links (slice 03's "Forgot password?" goes in the
password section).

**The theme on every tenant page.** `style.css` becomes CSS custom properties `--kn-<token>` (the 16
`ui-theme-tokens.v1` names), each with today's color as its fallback, so a tenant without a theme
looks as today. With a theme, kn-identity adds `<style id="kn-theme">`:

- `defaultMode` `light` or `dark`: `:root{--kn-bg:#…;…}` from that mode's map;
- `system`: the light map on `:root` and the dark map under
  `@media (prefers-color-scheme: dark)`, and `<meta name="color-scheme" content="light dark">`.

kn-identity re-checks every token before it writes it. (review finding 15) The token names come
from kn-protocol's `ui-theme-tokens.v1` (generated into kn-identity at build time, not a hand-kept
list); a name it does not know is skipped, so a token a later schema version adds never breaks a
page. A known name whose value does not match `^#[0-9a-f]{6}$` fails the whole theme: kn-identity
writes no theme style at all, renders the built-in look and logs `ERROR` `theme.invalid` with the
theme's name (never the value). The row was checked on
write (spec p2/23); this is defense in depth, because a style element is a sink. (review finding 14) A logo URL is
parsed with a WHATWG URL parser on both sides: core keeps it only when it is `https`, has no
userinfo and its serialized origin is one of `edge.image-origins`; kn-identity parses it again, with
the same checks, and writes the **serialized** URL it checked (never the raw string) into `src` and
`srcset`. A failing URL is left out.

The style text is exact, so a hash and a test can match it: one declaration per token,
`--kn-<token>:#rrggbb` with no spaces, joined by `;`, inside `:root{…}`, and for `system` the dark
map inside `@media (prefers-color-scheme: dark){:root{…}}`.

**Headers.** 09a's policy, computed per render:

- `style-src 'self' <static style hash> <theme style hash>`: the hash of the exact `#kn-theme` text,
  only when one is written;
- `img-src` the logo URLs' origins, or `'none'` without a logo;
- `form-action`, `script-src`, `base-uri`, `frame-ancestors` and the other headers as 09a sets them.

No page sends `'unsafe-inline'`.

**Copy.** Every user-visible string of a tenant page is a `ui-messages` row of area `identity`
(C9), packaged by kn-identity (`modules/kn-identity/package/records/ui-messages.json`, keys under
`module.kn-identity.`, spec p4/08 C13), whose `en` text is today's (09a R8, 09b). kn-identity
embeds the packaged copy too, as the fallback above. (review finding 12) It also fills each key
the sign-in data lacks from it, one key at a time, so a tenant that deleted a packaged row still
sees the packaged `en` text, never a raw key.

**Who may write identity copy** (review finding 5). A `ui-messages` row of area `identity`, and a
`label.auth-methods.*` row, is written only with `MANAGE_USERS` (the `auth-methods` write
permission), checked in a `ui-messages` hook on create, update and delete; `CUSTOMIZE_APPLICATION`
alone answers `403` `FORBIDDEN`. These rows have no `moduleWrite`. The copy sits next to the
password field, so who may write it is who may decide how users sign in. `area: identity` is
refused (`400` at `/data/attributes/area`) on a key that has no packaged `module.kn-identity.*` row,
and a locale variant of a packaged key takes its packaged row's area. `pages.rs`' string constants become keys. The
renderer inserts `{tenant}` (the tenant display name) where a packaged text names it; a text is
plain and autoescaped like every value (09a finding 19).

The packaged keys (the `sign-in.*` group is this slice's; the others name the existing pages):

| Key | `en` |
|---|---|
| `module.kn-identity.sign-in.heading` | `Sign In` |
| `module.kn-identity.sign-in.username` | `Email or username` |
| `module.kn-identity.sign-in.password` | `Password` |
| `module.kn-identity.sign-in.submit` | `Sign In` |
| `module.kn-identity.sign-in.failed` | `Invalid email or password. Please try again.` |
| `module.kn-identity.sign-in.expired` | `Your sign-in page expired. Please sign in again.` |
| `module.kn-identity.sign-in.divider` | `or` |
| `module.kn-identity.sign-in.no-method` | `No sign-in method is available. Contact your administrator.` |
| `module.kn-identity.sign-in.method.password` | `Email and password` |
| `module.kn-identity.error.title`, `.unavailable.title`, `.claim.*`, `.change-password.*`, `.sign-out.*` | the texts of KI `pages.rs`' constants today, one key each |

**Password post and direct login.** After the sign-in data is read and before any hash work:

- **No password method for `INTERNAL`** (no enabled `password` row whose `userTypes` holds
  `INTERNAL`): `POST I/login` re-renders the page (status `200`, no form, `#no-method` unless
  another section shows), checks no password, counts no failure and records `sign-in.failed` with
  `reason` `method-not-offered` and `user` `null`; direct login answers its failure (`401`
  `invalid_credentials`, as for a wrong password) the same way. A disabled method cannot be brute-forced, so nothing is counted.
- **The user's type is not offered** (the login names a user whose `userType` is not in the
  password row's `userTypes`): (review finding 4) the type check runs right after the user lookup,
  before the lockout, expiry, unclaimed and forced-change branches. The attempt then runs 09a's
  dummy hashes (equal work, C7) and never the user's own hash, so it writes no rehash, resets no
  count and takes no branch whatever the password. It counts as a failed attempt like a wrong
  password (it can lock the account, so guessing against it is throttled as any guess is), waits
  for `identity.sign-in.min-failure-ms`, answers the same failure page and status, and records
  `sign-in.failed` `reason` `method-not-offered` with the user. The answer cannot tell this from a
  wrong password.

A successful sign-in's `sign-in.succeeded` gains `authMethod`, the row's `name` (C11).

### How later slices extend this one

| Slice | Adds | Changes nothing of |
|---|---|---|
| 03 Password recovery (built) | the password section's "Forgot password?" link and its pages and copy keys (`module.kn-identity.reset.*`); its mail templates | the row; the password kind |
| 05 MFA | serves `mfa.required` `always` and `profiles`; the profile check of `mfa.profiles` (each name exists; deleting a named profile is `409` `IN_USE`); the step after a method succeeds; direct login's `mfa_required`; the profile picker | the `mfa` member's shape |
| 06 OIDC federation | kind `oidc` (requires `provider`, a reference to its provider type, `onDelete: restrict`); its section (a button); `idp_hint` naming a method's `name` | `provider`'s type and place; the page order |
| 10 Portal sign-in | kind `magic-link` (PORTAL only); **one sign-in page for every user type**: a section per enabled method, whatever its `userTypes` (spec p5/10 D1), so there is no separate portal page | `userTypes`' shape; the page order |
| later (SAML, passkeys) | their kinds | the row |

**The MFA rule 05 serves.** For a user who signs in with method `m` and has profile `p`, a second
factor is required when `m.mfa.required` is `always`, or `profiles` with `p` in `m.mfa.profiles`. A
user who has enrolled a factor is asked for it whatever the rule (today's rule,
`A/service/LoginMfaPolicy.java:40-50`). The rule is on the method, so a tenant can require MFA after
a password but accept an IdP's own MFA after `oidc` (spec [p5/05](05-mfa.md) C3: `acceptAmr`
names the ID token's `amr` values that count).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | The sign-in page shows the tenant's other sign-in options above the password form, one per configured provider, labelled with the provider's name, with a divider before the form. | `A/controller/LoginController.java:94-105`; `AT/login.html:229-248` |
| R2 | A tenant always has password sign-in today; the form is on every sign-in page. | `AT/login.html:250-265` |
| R3 | A provider an admin removes or disables stops showing at once, on every pod, with no restart. | `A/federation/DynamicClientRegistrationRepository.java` (read per request) |
| R4 | The page shows only the options of the tenant being signed into. | `A/controller/LoginController.java:89-105` (`findByTenantId`) |
| R5 | MFA after a password: a user with a verified factor is challenged; a user of a tenant that requires MFA and has none enrols first; otherwise the password is enough. The browser form and direct login ask the same rule. **Deferred to slice 05** (review finding 18): this slice only fixes the rule's place (`mfa`, C5) and refuses values it does not serve. | `A/service/LoginMfaPolicy.java:40-50`; `A/service/PasswordPolicyService.java:122-127` |
| R6 | The sign-in form's ids, fields and texts stay as tests and users read them (09a R8). | spec p1/09a R8; `AT/login.html` |
| R7 | The page title is the tenant's display name (Phase 2's rule). | spec p2/13 R7 |
| R8 | The pages send a strict CSP with no inline script or style beyond hashed blocks, `frame-ancestors 'none'`, `no-store`, `no-referrer`. | spec p1/09a C25 |
| R9 | A failed sign-in gives no hint whether the account exists or why it failed. | spec p1/09a C7; `A/config/LoginFailureHandler.java` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`auth-methods` is a tenant config type** (above): kind, label, position, enabled, user types, provider, MFA rule. Today the options are the tenant's OIDC and SAML provider rows plus a fixed password form, and the MFA rule is one tenant flag. | yes | README design calls 1, 2; ROADMAP → Catalogs. One list, in the tenant's order, with plan/apply and history. |
| C2 | **Only served values can be saved.** `kind` is an `enum` of the served kinds; an unserved user type or MFA value is `400` `AUTH_METHOD_NOT_SERVED`. Each later slice widens the set it serves. | yes | Phase 2 design call 3: no entry that cannot work. A saved row always means what the page does. |
| C3 | **The lockout guard**: no write leaves the tenant without an enabled `INTERNAL` method (`409` `AUTH_METHODS_LOCKOUT`), under the tenant's config fence. `provider` must be null for a kind without one. At most one row per kind and provider (`409` `AUTH_METHOD_DUPLICATE`). | yes | An admin must not be able to lock every user out with one edit (R2's guarantee, kept by data). |
| C4 | **A seeded `password` row** in every tenant, editable like any packaged row. | yes | R2: every tenant keeps today's sign-in with no migration step of its own. |
| C5 | **The MFA rule is per method and per profile** (`mfa`), replacing the tenant flag `password_policy.mfa_required`. This slice serves only `never`; slice 05 serves the rest and enforces it. | yes | README row 02 and design call 2. A tenant can require MFA for its admins only, or after a password but not after an IdP that did MFA. |
| C6 | **Tenant from the URL only.** The methods, theme and copy are the issuer path's tenant's (09a Topology 3). Today the tenant comes from the session, a `tenant` query parameter, the `idp_hint` prefix or the host. | yes | 09a already; restated because R4 depends on it. |
| C7 | **Read per render, no cache.** kn-identity reads the sign-in data from core on every sign-in form render and password check (one internal call, in one `TenantTx`). A change shows at the next render on every replica. The sign-in form and post fail closed (`503`) when core is unreachable; other tenant pages fall back to the built-in look. | no (R3 kept) | Rule 3 with nothing to invalidate, as spec p2/41 reads its `ui-*` rows per request. The sign-in post already calls core (09a user lookup), so no new dependency appears on that path. If load ever needs it, a per-tenant cache replaced only in a `ConfigChanged` handler for `auth-methods`, `ui-themes`, `ui-messages` and `setting-values` is the fallback (D1). |
| C8 | **Tenant pages are themed**: the tenant's active theme's colors, mode and logo on every tenant page, through custom properties and a hashed style element; the logo only from an allowed image origin. | yes | Spec p2/23 Q1 (Craig, 2026-11-06): branded sign-in lands in Phase 5. Today's page says "Kelta Platform" for every tenant. |
| C9 | **Page copy is tenant data**: `ui-messages` of a new area `identity`, packaged by kn-identity with today's texts, editable per tenant and per locale; locale from `ui_locales`, then `Accept-Language`, then `en`. `ui-messages`' `area` enum gains `identity`; rows of area `identity` reach only kn-identity, never `GET /api/ui/messages`. | yes | Rule 1: two tenants want different wording. Spec p1/09a Q10 deferred per-tenant templates to Phase 5. One copy type serves the shell, setup and identity. |
| C10 | **One section per method**, in order, with stable ids (`method-<name>`, `data-method-kind`), a divider between sections, and a "no method" notice. The password section keeps 09a's form byte for byte. | yes | R1, R6; later kinds add sections without touching the page. |
| C11 | **The method is audited**: `sign-in.succeeded` gains `authMethod`, the method row's `name`, beside p2/11's `method`, which keeps naming the entry point (`password` for the form, `direct-login`) (review finding 19); `sign-in.failed` gains reason `method-not-offered` (C12). kn-core's `event-types` rows and their attribute schemas change with it. | yes (audit API) | README → Definition of done: each sign-in outcome is an audit entry. |
| C12 | **A password attempt the tenant does not offer is refused** (no method, or the user's type not offered), as specified above: indistinguishable from a wrong password, never counted. | yes | Today the form is always offered, so the case did not exist. A disabled method must be closed at the post, not only hidden from the page. |
| C13 | **The setup page** `core.auth-methods` (seeded route and views, `MANAGE_USERS`). | yes | Spec p2/41: every admin screen is a view. |
| C14 | **Write needs `MANAGE_USERS`**; read `VIEW_SETUP` or `MANAGE_USERS`. The identity copy and the method labels (`ui-messages` area `identity`, `label.auth-methods.*`) need `MANAGE_USERS` too. | yes | Who may change how users get in, or what the credential page says, is a user administrator. |
| C15 | **The label translates** through `label.auth-methods.<name>.label` rows (spec p2/41 overlay). | yes | One translation mechanism. |
| C16 | **The theme is the tenant's.** The pages use the tenant-scope `ui.theme.active` only; profile values are ignored, because the visitor is not signed in. | yes | No user is known before sign-in. A separate sign-in theme setting has no job yet (→ §4). |
| C17 | **(Q1) Identity mail carries the brand.** Core's message-template variants answer to kn-notify (`schemas/internal/message-template-variants.v1`) gains `brand: {logoUrl, primaryColor}`: the active theme's light logo (only from an allowed image origin, else `null`) and light `primary` (else `null`). kn-notify adds it to the render context as `tenant.brand`. The packaged identity templates (`user.invite`, `user.password_reset`, `user.password_changed`, `user.account_locked`) show the logo when it is set and use the color for their one button. (review finding 16) The color lands in a CSS context, where HTML escaping protects nothing, so kn-notify re-checks `^#[0-9a-f]{6}$` and the URL (WHATWG `https`, no userinfo) and drops a failing value to `null`. A remote logo in mail tells its origin when a mail is opened, as any remote image does; the origin is the platform's allowed list. | yes (mail) | ROADMAP: themed identity templates. Every later identity mail (03, 05, 10) gets the brand without a change. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Tenant from session, `tenant` parameter, `idp_hint` prefix or `Host` | C6; 09a | `A/controller/LoginController.java:117-153` |
| SAML buttons | SAML is `later` (README Q2) | `A/controller/LoginController.java:102-110`; 0 SAML IdPs |
| `hasSsoProviders` / `hasSamlProviders` booleans | A native-image workaround | `A/controller/LoginController.java:86-91` |
| "Kelta Platform" heading, "Sign in to your account", "Kelta Enterprise Platform" footer | The brand block and the tenant's copy replace them; spec p2/13 R7 already titles the page by tenant | `AT/login.html:198-201`, `:270-272` |
| The "Forgot password?" link | Slice 03 adds it to the password section | `AT/login.html:267` |
| Pending-activation, SSO-failed, password-changed and password-reset notices | Slices 07, 06 and 03 add them with their flows, each with its copy key | `AT/login.html:212-224` |
| `password_policy.mfa_required` | C5 | `A/service/PasswordPolicyService.java:122-127`; prod: 1 tenant has a policy row, 0 enrolled users |
| A separate sign-in theme, fonts, background images | No job: the tenant theme brands both sides of sign-in (C16), and spec p2/23 cut fonts | spec p2/23 §4 |
| Identifier-first sign-in (routing by email domain to an IdP) | Today has none; the row can gain an optional member if a tenant needs it | — |

## 5. Open questions

### Product decisions (decided)

- **Q1. Branded identity mail in this slice?** Invites, resets and lock notices are the first thing
  a tenant's users see from it, and today they carry no brand. *Recommendation:* yes, C17: the
  logo and primary color from the tenant's theme as `tenant.brand`, so every later identity mail
  is branded with no further work. It adds kn-notify to the slice (one render-context member) and
  one member to core's internal variants answer. If no, C17 goes and the mails stay text-branded
  (`{{ tenant.name }}`), as today.
  **Decided: yes, C17 is in this slice (Craig, 2026-11-14: "i will accept your recommendations").**
- **Q2. May a tenant turn password sign-in off once OIDC is served (slice 06)?** Enterprise
  tenants want "SSO only", so a leaver loses access with their IdP account. The risk is lockout
  when the IdP fails. *Recommendation:* yes, from slice 06. The lockout guard (C3) then accepts any
  enabled `INTERNAL` method, so an `oidc` row alone is allowed. Break-glass is a password row kept
  for a few profiles: slice 06 adds an optional `profiles` member (who may use the method; absent =
  everyone), and the guard additionally requires a method open to a profile holding
  `MANAGE_USERS`. That guard depends on profiles and grants, so (review finding 21) it also runs
  on every write of profiles, users' profiles, grants and permissions that could empty that set.
  Until 06, password cannot be turned off (C3). If no, the guard requires an
  enabled `password` row in every tenant, forever.
  **Decided: yes, from slice 06, with the break-glass rule above (Craig, 2026-11-14: "i will accept your recommendations").**

- **Q3. Existing `PORTAL` users with a password** (raised while building, 2026-11-15). As first
  specced, the seeded password row signed in `INTERNAL` only, so p2/17's portal users who have a
  password would lose the form until slice 10. **Decided: serve `PORTAL` for the password kind now
  (Craig, 2026-11-15: "Serve PORTAL now").** The served user types are `INTERNAL` and `PORTAL`, and
  the seed's `userTypes` is `["INTERNAL", "PORTAL"]`. The sign-in page still lists its sections by
  `INTERNAL` and the lockout guard still requires an enabled `INTERNAL` method; slice 10 adds the
  portal's page.

### Design calls (recommended; no decision needed unless Craig disagrees)

- **D1. Read per render rather than cache** (C7). One internal call per tenant page render and
  password check. (review finding 3) Its cost is bounded by the answer itself, not by a limiter:
  the key set is the package's (a few dozen keys), plus one label row per method, and the answer is
  capped at 256 KiB, so no tenant can make an anonymous render expensive. The edge's
  `identity.rate-limit.login-page-per-minute` is opt-in (09a) and is not relied on. A cache would
  need four `ConfigChanged` handlers and a race guard for a gain no measurement asks for. The
  fallback is named in C7.
- **D2. A core collection, not a kn-identity package collection.** Module packages carry no
  collections (only core's package does, spec p4/07 C28), and core stores, validates and serves
  every config type. A kind therefore joins the `enum` in the kn-core release of the slice that
  serves it, which every identity slice already lists.
- **D3. Copy through `ui-messages`, not a second template type.** The page's markup stays code
  (the minijinja templates); only words are data. Letting tenants edit HTML on the sign-in page
  would make every tenant a CSP and phishing review. `ui-messages` already has packaged rows,
  locale variants, placeholders kept on edit, and the tree.
- **D4. `edge.image-origins` gates the logo** in the sign-in data, so the pages and the shell load
  images from one platform list.
- **D5. Identity mail templates stay in kn-notify's package** under their `user.*` keys. Moving
  them to kn-identity's package would move provenance of rows that tenants may have edited, for no
  job. Slices 03, 05 and 10 add their templates there.
- **D6. Rows, not a single document.** One row per method gives each its own history, plan step
  and tree file, and lets 06's provider rows reference-check against a method.

## 6. Test map

`methods` = `acceptance/auth/tests/sign-in-methods.spec.ts`, `pages` =
`acceptance/auth/tests/sign-in-pages.spec.ts` (both `forSlice('p5/02')`).

| Rule | Test | Where |
|---|---|---|
| R1, C10 | `pages › the page lists the tenant's methods with today's form` | black-box |
| R2, C4 | `methods › a tenant starts with the seeded password method` | black-box |
| R3, C7 | `pages › a label change shows at the next render` (a new connection per render, `Connection: close`, so the reads spread over the replicas, without proving each was reached); `kn/tests/identity.rs › a_label_change_shows_on_both_replicas` (two `kn serve` instances on one database, each asked directly) (review finding 10) | black-box; kn |
| R4, C6 | `pages › another tenant's page shows only its own methods and theme` | black-box |
| R5 | deferred to slice 05 (its cases) | — |
| C5 | `methods › an MFA rule no code serves is refused` (until p5/05 was built; removed after Phase 5 gate diagnostic 3, where its permanent skip counted as not passed: p5/05's cases cover every MFA rule); `core_metadata::auth_methods::tests::mfa_schema_round_trips_every_value` | black-box; kn-core unit |
| R6 | `pages › the page lists the tenant's methods with today's form`; acceptance/identity `sign-in.spec.ts` (unchanged, still green) | black-box |
| R7 | acceptance/identity `sign-in.spec.ts › P2.13 tenant display name › …` (unchanged) | black-box |
| R8, C8 | `pages › the theme's style is hashed in the CSP and nothing is unsafe-inline`; `pages › a real browser renders the themed page with no CSP violation` | black-box; browser |
| R9, C12 | `kn_identity::it::sign_in_methods::a_type_not_offered_fails_like_a_wrong_password` (with a wrong and with the correct password: dummy hashes, same bytes and timing floor, no rehash write, no reset, counted); `::no_password_method_checks_nothing_and_counts_nothing`. (review finding 17) Neither path can be reached black-box in this slice: the lockout guard keeps the password row enabled for `INTERNAL`, and the type case needs a `PORTAL` user with a password, which no black-box fixture creates before slice 10. Slice 06 adds the black-box case (`acceptance/auth` › a disabled password method is refused at the post) once an `oidc` row can stand in | kn-identity integration |
| C1 | `methods › the config type is served with its schema`; `methods › malformed rows are refused`; `kn_core::authz_it::auth_methods::crud_and_history` | black-box; kn-core |
| C1 | `methods › the type round-trips through the config tree`; `methods › every change is in the config history` | black-box |
| C2 | `methods › a kind no code serves is refused`; `methods › an MFA rule no code serves is refused` (removed once p5/05 was built, see C5) | black-box |
| C3 | `methods › the last internal method cannot be disabled or deleted`; `methods › a second password row is a duplicate`; `methods › a plan that disables the last method is blocked`; `kn_core::authz_it::auth_methods::concurrent_disables_keep_one_method`; `::an_apply_is_judged_on_its_end_state` (a `replace` of the password row passes); `::package_load_and_reset_run_the_guard`; `::provisioning_seeds_in_the_creating_transaction`; `kn_core::authz_it::sign_in::no_rows_is_unseeded_and_logged` | black-box; kn-core |
| Access attributes | `methods › changing an access attribute is an access step`; `kn_core::authz_it::auth_methods::a_pat_needs_destructive_by_pat_to_disable` | black-box; kn-core |
| C7 | `pages › an unreadable locale list still renders the page`; `kn_identity::pages::tests::locales_are_normalized_before_core`; `kn_identity::it::sign_in_methods::core_outage_fails_the_form_closed_and_other_pages_open` (direct login's JSON `503` too); `::a_missing_route_is_logged_apart_from_an_inactive_tenant`; `kn_core::authz_it::sign_in::answers_enabled_methods_in_order`, `::a_tenant_that_is_not_active_is_404`; route-table snapshots of both | kn-identity, kn-core |
| C8 | `pages › the tenant theme colors every tenant page`; `pages › a logo shows only from an allowed image origin`; `kn_identity::pages::tests::an_invalid_token_writes_no_theme_style`, `::an_unknown_token_name_is_skipped`, `::system_mode_writes_both_maps`, `::img_src_is_the_logo_origins_or_none`, `::the_serialized_logo_url_is_written`, `::dark_mode_uses_the_dark_logo` | black-box; kn-identity unit |
| C9 | `pages › copy is tenant data`; `pages › ui_locales picks a locale variant and falls back to en`; `pages › identity copy needs MANAGE_USERS`; `core_authz::internal::sign_in::tests::locales_fall_back_per_key_to_en`, `::only_packaged_and_label_keys_are_sent`, `::the_answer_is_capped`; `core_metadata::ui_messages::tests::area_identity_needs_a_packaged_key`; `kn_identity::pages::tests::a_missing_key_takes_the_embedded_copy`, `::a_plural_map_renders_other`; `core_metadata::ui_messages::tests::area_identity_is_never_delivered_to_the_shell`; `kn_identity::pages::tests::packaged_copy_equals_the_package` | black-box; kn-core, kn-identity unit |
| C10 | `kn_identity::pages::tests::sections_follow_position_then_name`, `::no_section_shows_the_no_method_notice` | kn-identity unit |
| C11 | `pages › a sign-in records its method in the audit entry`; `kn_identity::it::sign_in_methods::method_not_offered_is_audited` | black-box; kn-identity |
| C12 | as R9 | kn-identity |
| C13 | `methods › an admin's manifest lists the setup page and a member's does not` | black-box |
| C14 | `methods › a member cannot read or write sign-in methods`; `methods › another tenant's method is not found` | black-box |
| C15 | `pages › a label row translates the method's label`; `kn_core::authz_it::auth_methods::a_label_row_translates_the_label` | black-box; kn-core |
| C16 | `pages › a tenant-scope theme is used even when a profile has its own`; `kn_core::authz_it::sign_in::a_profile_theme_is_not_used` | black-box; kn-core |
| C17 | `kn_notify::template::tests::tenant_brand_is_in_the_context`, `::an_invalid_brand_value_is_dropped`; `core_authz::internal::template_variants::tests::brand_follows_the_active_theme_and_image_origins`; kn-dev `kn/tests/notify.rs › identity_mail_goes_through_core_to_notify` (asserts the logo in the invite) | kn-notify, kn-core, kn |

kn-identity's `docs/asvs.json`: V3.2.1 gains `kn-identity::pages::tests::an_invalid_token_writes_no_theme_style` and
`::copy_is_escaped`; its "Unscheduled" note for the theme sink goes.

## 7. Contracts touched

kn-protocol (first, rule 9):

- `packages/core/collections/auth-methods.json` (new); `schemas/config/types/auth-methods.v1.schema.json`
  (generated by kn-core);
- `schemas/identity/auth-method-mfa.v1.schema.json`, `auth-method-user-types.v1.schema.json` (new);
- `openapi/internal/identity-sign-in.yaml`, `schemas/internal/sign-in-data.v1.schema.json` (new);
- `schemas/config/types/ui-messages.v1` (`area` gains `identity`);
- the `x-kn-access` annotations on `auth-methods`' access attributes;
- `modules/kn-identity/package/records/ui-messages.json` (new), `kn-module.json` `1.2.0` (package
  digest);
- the `event-types` rows `sign-in.succeeded` (`authMethod`) and `sign-in.failed`
  (`method-not-offered`) and their attribute schemas;
- C17: `schemas/internal/message-template-variants.v1` (`brand`); `modules/kn-notify/package/records/
  message-templates.json` (the four identity templates use `tenant.brand`), `kn-module.json`.

kn-dev: `acceptance/metadata-contract/support/builders.ts` gains an `auth-methods` builder whose `prepare` returns `null` (one row per kind and only `password` served, so no second valid create exists); slice 06 replaces it with an `oidc` row on a provider fixture (review finding 1). kn-core: the collection, hook, commit-stage guard and seed; `metadata/system/records/ui-routes.json`, `ui-views.json`;
the internal route (a new `kn-core` internal router entry). kn-identity: KI `pages.rs`,
`core_client.rs`, `oidc/` sign-in and direct login, KIT templates and `style.css`. kn-notify (C17):
the render context.

## 8. Docs to update

- kn-identity `CLAUDE.md` and `.claude/docs/` (pages, sign-in data, fail-closed rule); `docs/asvs.json`.
- kn-core `docs/config-types.md` (`auth-methods`), `docs/schema.md`, `docs/ui-routes.md`.
- kn-dev: `specs/p1/09a-identity-core.md` Topology 6 (core's new route) and Q10 (pointer here);
  `specs/p2/41-admin-as-views.md` (area `identity`); `specs/p2/11-security-audit-log.md` (the two
  attributes); this status line; `specs/p5/README.md` row 02 (kn-notify in its repos, Q1
  yes); `acceptance/auth/README.md`; the `identity.password-login` row's notes.

## 9. Review dispositions (reviewer bot, kn-dev#569, 2026-11-14)

All 22 findings were accepted and fixed in this spec or its cases. They are marked "(review finding n)" where the
text changed.

| Finding | Answer |
|---|---|
| 1 blocker: metadata-contract builder | `auth-methods` builder with a `null` `prepare` (§7) |
| 2 blocker: `locales` input closes sign-in | kn-identity normalizes the list; core's `400` is unreachable from input; a black-box case |
| 3 major: unbounded `messages` | only packaged and label keys, 256 KiB cap; D1 no longer relies on the opt-in limiter |
| 4 major: real hash on the type-not-offered path | type check before every branch, dummy hashes, failure floor, counted |
| 5 major: identity copy under `CUSTOMIZE_APPLICATION` | `MANAGE_USERS` for area `identity` and label rows; `area: identity` only on packaged keys |
| 6 major: plan/apply access | `x-kn-access` attributes; a plan shows a lockout as blocked |
| 7 major: per-write guard in an apply | commit-stage check on every writing path |
| 8 major: `provider` retyped in 06 | stays a `STRING` natural key; 06 adds `x-kn-ref` |
| 9 major: profile-theme case shape | `profileId`, a profile from `/api/me` |
| 10 major: one connection, "every replica" | a new connection per render; the replica claim moves to a kn two-instance test |
| 11 major: label rows never sent | sent whatever their area; a black-box case |
| 12 minor: deleted rows, plural maps | per-key embedded fallback; `other` |
| 13 minor: outage answers, deploy order | direct login's JSON `503`; error pages keep their status; core first; a missing route logged apart |
| 14 minor: logo URL, dark logo, `lang`, serialization | WHATWG parse and serialized URL; logo per mode; `<html lang>`; exact style text |
| 15 minor: hardcoded token names | generated from the schema; unknown names skipped |
| 16 minor: brand in mail | kn-notify re-checks both values; privacy note |
| 17 minor: unreachable negative paths | stated in §6; 06 adds the black-box case |
| 18 minor: R5 not kept here | deferred to 05 |
| 19 minor: audit case | filtered by the user and a unique `User-Agent`; `authMethod` versus `method` stated |
| 20 minor: theme case precondition | `ui.theme.active` set to null first, with undo |
| 21 minor: break-glass bypass | Q2: the guard also runs on profile, grant and permission writes |
| 22 minor: seeding gap | seeded in the creating transaction; zero rows answers `503` and logs |

