# P5.05 — MFA: TOTP, recovery codes and admin reset

> **Status:** ✅ Built ([#668](https://github.com/kelta-io/kn-dev/pull/668); 2026-11-18; §10 records the build's departures). Spec reviewed
> (Craig, 2026-11-17: "approve everything and continue on the plan"; Phase 5 terms, README →
> Status). Security slice (README → Security slices): it gets the reviewer
> bot on this spec, and its code PRs touch kn-identity and kn-core (rule 10), need Craig's review
> and never auto-merge (Phase 5 Decisions, Q5).
> **Repos:** kn-identity, kn-core, kn-protocol, kn-shell, kn-dev (one monorepo) · **Extractor
> session:** [#664](https://github.com/kelta-io/kn-dev/pull/664) · **Implementer session:** [#668](https://github.com/kelta-io/kn-dev/pull/668)
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc. `A/` is `kelta-auth/src/main/java/io/kelta/auth/`, `AT/` is
> `kelta-auth/src/main/resources/templates/`, `W/` is `kelta-worker/src/main/java/io/kelta/worker/`,
> `U/` is `kelta-ui/app/src/`.

## 1. Scope

Inventory rows: `identity.mfa`, `identity.mfa-admin`.

A user adds a second factor: a TOTP authenticator app (RFC 6238), and a set of single-use recovery
codes for when the phone is lost. After any sign-in method succeeds, a user who has a factor is
asked for a code. A user whom the method's MFA rule (spec p5/02 C5) requires to have one, and who
has none, enrols before the sign-in finishes. Direct login refuses both with `mfa_required` (spec
p1/09a finding 24). An admin reads a user's MFA status and resets it. Every step is in the security
audit log (spec p2/11).

What exists: the rule's place and shape, `auth-methods.mfa` (spec p5/02 C5, which serves only
`never`), the sign-in data that carries it to kn-identity, the pending authorization request and the
ticket pattern of the forced password change (spec p1/09b), the user lock, the revoke procedure,
linkless notices through delivery intents (spec p2/17), and the audit queue. This slice adds:

- `always` and `profiles` served, the profile check, and `acceptAmr` for `oidc` methods (C2, C3);
- the factor tables in schema `identity` (C5) and seven `identity.mfa.*` settings (C10);
- the MFA step at sign-in: challenge, recovery code, enrolment (C6–C8);
- direct login's `mfa_required` (C9);
- the JSON:API resource `I/mfa-factors`: read the status, delete is the admin reset (C11);
- the users' "Two-factor authentication" record action and the rule editor on the sign-in method
  page (C13, C14);
- three notices and the audit entries (C12, C15);
- the ID token's `amr` (C18), and two operator runners, `kn identity-mfa-rewrap` and
  `kn identity-mfa-reset` (C5, C11).

The cases are in `acceptance/auth/tests/mfa.spec.ts`, tagged `forSlice('p5/05')`. No gate lists
that suite before slice p5/23.

**What production uses.** Nothing: 0 enrolled users, and the endpoints had 0 requests in 30 days
(inventory `usage`). The design is free; the jobs are what ASVS L2 and the README's Q3 decision ask.

### Terms

| Term | Meaning |
|---|---|
| `I` | The tenant issuer, `<issuer base>/<slug>` (spec p1/09a). |
| factor | A row of `identity.mfa_factor`: one verified TOTP seed of a user. A user has at most one. |
| recovery code | A row of `identity.mfa_recovery_code`: a single-use code of a factor. |
| step | The 30-second TOTP time step, `floor(unix seconds / 30)`. |
| method | The `auth-methods` row the sign-in used (spec p5/02). |
| the rule | That method's `mfa` member. |
| MFA step | What a sign-in must do after its method succeeded and before a session starts: nothing, a challenge, or an enrolment (C6). |
| MFA ticket | The `KN_IDENTITY_TICKETS` entry that carries a sign-in through its MFA step (C6). |
| enrolled | The user has a factor. |
| required | The rule asks for a factor from this user (C4). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | After a correct password, a user with a verified TOTP enrolment is asked for a 6-digit code before any token is issued. | `A/service/LoginMfaPolicy.java:40-51`; `A/config/AuthorizationServerConfig.java:196-215` |
| R2 | A user of a tenant that requires MFA, who has no enrolment, sets one up before the sign-in finishes; otherwise the password is enough. | `LoginMfaPolicy.java:47-50`; `AuthorizationServerConfig.java:217-228` |
| R3 | Codes are RFC 6238 TOTP: SHA-1, 6 digits, 30-second period, ±1 step accepted for clock drift. | `A/service/TotpService.java:63-69`, `:80-92` |
| R4 | Enrolment shows the secret as a QR code of an `otpauth://totp/` URI and as text for manual entry; a correct code from the app completes it. A wrong code keeps the same secret on the page. | `A/controller/MfaController.java:129-180`; `AT/mfa-setup.html` |
| R5 | A code is accepted once: the same time window cannot be used twice. | `TotpService.java:270-296` |
| R6 | Enrolment gives a set of single-use recovery codes, shown once with a download, then a confirm button that continues the sign-in. | `TotpService.java:138-164`; `MfaController.java:172-215`; `AT/mfa-setup.html` |
| R7 | The challenge page accepts a recovery code instead of a TOTP code; a used code is spent. Input is trimmed and case-insensitive. | `MfaController.java:96-123`; `TotpService.java:166-189` |
| R8 | 5 failed second-factor attempts (code or recovery code) lock the step for 5 minutes; a lock that ran out starts the count again; a success resets it. | `TotpService.java:42-43`, `:302-339` |
| R9 | The challenge has a Cancel link back to the sign-in form. | `AT/mfa-challenge.html` |
| R10 | The session is renewed when the MFA step completes (no fixation). | `MfaController.java:220-231` |
| R11 | Direct login has no second step: a user who would get a challenge or an enrolment is refused `401` `{"error":"mfa_required","error_description":"This account requires multi-factor authentication; use the browser sign-in"}` and no token. | `A/controller/DirectLoginController.java:124-134` |
| R12 | The TOTP secret is encrypted at rest; recovery codes are stored only as hashes. | `TotpService.java:29-30`, `:105`, `:145` |
| R13 | The user is mailed when MFA is enrolled and when it is removed. | `MfaController.java:182-203`; `TotpService.java:216-237` |
| R14 | An admin with `MANAGE_USERS` reads a user's MFA status: enrolled or not, since when, recovery codes left. Only users of their own tenant. | `W/controller/MfaAdminController.java:37-73` |
| R15 | An admin with `MANAGE_USERS` resets a user's MFA: the secret and the codes are removed, and the next sign-in follows R2. The reset is audited. | `MfaAdminController.java:75-102`; `U/pages/UserDetailPage/UserDetailPage.tsx:205-224`, `:555-600` |
| R16 | An admin with `MANAGE_USERS` sets whether the tenant requires MFA. | `MfaAdminController.java:104-149`; `U/pages/SecuritySettingsPage/MfaPolicyPanel.tsx` |
| R17 | Enrolment, challenge success and failure, recovery-code use and reset are security audit events. | `MfaController.java:86`, `:92`, `:116`, `:121`, `:166`; `W/service/SecurityAuditLogger.java:31-35` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The step follows **every** sign-in method, not only the password | yes | The rule is on the method (spec p5/02 C5). A federated or magic-link sign-in of an enrolled user is not a way around the factor. |
| C2 | `auth-methods.mfa` serves `always` and `profiles` | yes | README row 05; replaces the tenant flag (R16) |
| C3 | `mfa.acceptAmr` lets an `oidc` method accept the IdP's own MFA | yes | spec p5/06 → How later slices extend: a tenant whose IdP does MFA does not want two |
| C4 | Who must enrol is per method and per profile | yes | spec p5/02 C5: e.g. admins only |
| C5 | Two tables in schema `identity`; seeds sealed with an HKDF key, recovery codes as HMAC | no | Rule 4, rule 5; R12 |
| C6 | The MFA step is a ticket, like the forced change | no | One pattern for a sign-in between method and session (spec p1/09b) |
| C7 | Replay is "a step after the last accepted one", not "not the same window" | yes | R5 lets a code of the previous step be used after a newer one |
| C8 | The QR code is drawn by kn-identity, inline | yes | The reference sent the secret to a third-party QR service (`AT/mfa-setup.html`, `api.qrserver.com`): a leak of every seed. Reference bug fixed. |
| C9 | Direct login's `mfa_required` is an audited sign-in outcome | yes | R11 plus spec p2/11: every sign-in outcome is in the log |
| C10 | Limits and code counts are settings | yes | Rule 1: R3's skew and R8's limits were constants |
| C11 | Status and reset are the JSON:API resource `I/mfa-factors` | yes | Rule 2; the pattern of `I/federated-identities` (spec p5/06) |
| C12 | A reset ends the user's sessions and grants, and the lock mails the user | yes | A lost phone is the usual reason for a reset; a lock means someone had the password |
| C13 | Status and reset are one record action on the user | yes | Admin UI is metadata (spec p2/41); R14, R15 |
| C14 | The rule editor is a view node of the sign-in method page; no MFA policy page | yes | R16 lives in `auth-methods` now |
| C15 | Audit entries are catalog rows; MFA outcomes extend `sign-in.*` | yes | spec p2/11 |
| C16 | The `otpauth` issuer is the tenant's display name, not a brand | yes | Rule 0: the reference hard-coded "Kelta" |
| C17 | 10 recovery codes of 10 characters, a setting | yes | R6 had 8 of 8 (41 bits); 50 bits each, ASVS V6.5.4 |
| C18 | The ID token carries `amr` | yes | A relying party can see that a second factor was used (review finding 20) |

### C2. Served rules

Core's hook `auth-method-rules` (spec p5/02 → Validation, step 4) serves `never`, `always` and
`profiles`. After this slice step 4 refuses only a value outside that set, which the schema already
refuses. It adds:

- **4a. Profiles exist.** With `required: profiles`, each name in `mfa.profiles` is the `name` of a
  `profiles` row of the tenant: else `400` `AUTH_METHOD_PROFILE_UNKNOWN` at
  `/data/attributes/mfa/profiles/<i>`, `meta.profile` the name.
- **4b. `acceptAmr` only on `oidc`** (C3): `400` `AUTH_METHOD_NOT_SERVED` at
  `/data/attributes/mfa/acceptAmr` on any other kind.

**Profiles in use.** A `profiles` row whose `name` an `auth-methods` row's `mfa.profiles` lists
cannot be deleted: `409` `IN_USE`, `meta.dependants` `[{type: "auth-methods", key: <name>}]`, the
code and shape `IN_USE` already has (spec p2/31 R19). Natural keys have no rename (spec p2/31 R16),
so deletion is the only way a name goes. The check is judged against the end state, in the same
commit stage as the lockout guard (spec p5/02 step 6): a config apply that removes the name from
the rule and deletes the profile in one transaction passes, and a config plan that would leave the
reference is refused with the same `409 IN_USE` (the plan endpoint checks references for every
type, spec p2/31 R19).

### C3. `acceptAmr`

`auth-method-mfa.v1` gains one optional member, minor version 1.1 (spec p5/02: "later slices may
add optional members"):

- `acceptAmr`: 1–8 unique strings, sorted on write, each one of the values of the IANA
  "Authentication Method Reference Values" registry (RFC 8176) that name a second factor or more:
  `face`, `fpt`, `hwk`, `iris`, `mca`, `mfa`, `otp`, `retina`, `sc`, `sms`, `swk`, `tel`, `vbm`.
  The single-factor values (`pwd`, `pin`, `kba`, `user`, `geo`, `rba`, `wia`) are refused by the
  schema (review finding 10): listing one would accept a password at the IdP as MFA. Absent: the
  IdP's methods are never accepted.

After an `oidc` method whose rule has `acceptAmr`, a user who is **not enrolled** and whom the rule
requires (C4 step 3) needs no enrolment when the provider's ID token (spec p5/06 C9, already
verified) has an `amr` array holding at least one listed value: the IdP did the second factor.
kn-identity reads `amr` from the verified ID token only; a missing or non-array `amr` holds nothing.
`acr` is not read (spec p5/06 → Federated session left that to this slice): its values are not
registered, so a rule could not name them portably. A tenant writes `["mfa"]` for "any IdP that says
it did MFA", or `["hwk", "otp"]` for named factors.

**An enrolled user is always challenged** (review finding 1), whatever `acceptAmr` says. Otherwise a
person who knows the password and controls an IdP account with the user's email could link it
(spec p5/06 `confirm-password` or `verified-email`) and sign in through an IdP that claims `mfa`,
skipping the user's own factor. For an enrolled user the IdP's claim proves nothing about that
factor.

`acceptAmr` carries `x-kn-access` with the rest of `mfa` (spec p5/02 → Access attributes).

### C4. The rule

After a method succeeds for user `u` with profile name `p` (core's lookup answer `profileName`,
which may be null):

1. `u` is enrolled: **challenge** (always; C3).
2. `mfa.required` is `always`, or `profiles` and `p` is in `mfa.profiles`: **enrol**, unless the
   method is `oidc` and its `acceptAmr` matched the ID token (C3): then **nothing**, and the session
   records `secondFactor: idp`.
3. Otherwise: **nothing**.

A null `p` never matches `profiles`. The rule is read from the same sign-in data read as the method
(spec p5/02: per request, fail closed), so a rule change applies to the next sign-in on every pod.
Sessions that exist when a tenant changes its rule keep running until they end; the rule is asked
only at sign-in (R2's behaviour). The `SERVICE` user type has no interactive sign-in and is never
asked.

### C5. Storage

Migration `kn-identity/crates/kn-identity/migrations/<next>_mfa.sql` (the head + 1 when the build
lands; slices in the identity lane may add theirs first), tenant tables with `tenant_id`, the
`tenant_isolation` policy and RLS forced (kn-core `docs/schema.md`):

`identity.mfa_factor`

| Column | Type | Notes |
|---|---|---|
| `id` | `uuid` | UUIDv7, primary key |
| `tenant_id` | `uuid` | not null |
| `user_id` | `uuid` | not null, `UNIQUE (tenant_id, user_id)`: one factor per user |
| `kind` | `text` | not null, `CHECK (kind = 'totp')`; later kinds widen the check |
| `seed_sealed` | `bytea` | not null; read into `Secret<Vec<u8>>` |
| `key_id` | `text` | not null; which encryption key sealed it |
| `last_step` | `bigint` | not null; the last accepted step (C7) |
| `failed_attempts` | `integer` | not null, default 0 |
| `lock_count` | `integer` | not null, default 0: locks in a row (C7) |
| `locked_until` | `timestamptz` | null unless locked |
| `created_at` | `timestamptz` | not null: "enrolled at" |
| `last_used_at` | `timestamptz` | null until the first challenge |

`identity.mfa_recovery_code`

| Column | Type | Notes |
|---|---|---|
| `tenant_id` | `uuid` | not null |
| `factor_id` | `uuid` | not null, `REFERENCES identity.mfa_factor ON DELETE CASCADE` |
| `code_hash` | `bytea` | not null, 32 bytes, `UNIQUE (tenant_id, factor_id, code_hash)`; `Secret<[u8; 32]>` |
| `used_at` | `timestamptz` | null until spent |

**The seed.** 20 random bytes (160 bits, RFC 4226 §4) from the OS CSPRNG. Sealed with AES-256-GCM
under the key HKDF-SHA-256(`KELTA_ENCRYPTION_KEY`, salt `kn-identity/mfa-totp-seed/v1`), the same
master and the same derivation the delivery intents use (`delivery::crypto::Key::derive`, with its
own salt). The AAD is `tenant_id ‖ user_id ‖ factor id`, so a sealed seed copied to another row or
tenant does not open. `key_id` is the first 8 hex characters of SHA-256 of the derived key.

**Key rotation** (review finding 6). kn-identity reads the same ring as kn-core's field keys
(runbook kn-core `docs/runbooks/field-keys.md`): `KELTA_ENCRYPTION_KEY` and the optional
`KELTA_ENCRYPTION_KEY_PREVIOUS`. The second is new to kn-identity: it joins `config::VARS` (a
malformed value exits `78`, naming the variable, never the value), the split stack's `kn-identity`
service environment, and `kn`'s config (which reads it already for core, `kn/src/serve.rs`).
kn-identity opens a seed whose `key_id` is the previous key's with that key, and rewraps it:

- lazily, in the same transaction as a successful challenge;
- on demand, with the one-shot runner `kn identity-mfa-rewrap` (kn-identity-admin, embedded in `kn`
  through `kn/src/identity_commands.rs` like `identity-client-secret`; `DATABASE_*` and the ring
  only): every tenant, one `TenantTx` each, each factor under its user lock; it prints the counts
  (rewrapped, already current, unreadable) and exits `0`, `1` when any is unreadable, `78` on bad
  config.

An operator retires the previous key after `kn identity-mfa-rewrap` reports nothing left to
rewrap. A seed that opens under neither key
makes its factor unusable: the challenge then accepts only a recovery code, and kn-identity logs
`ERROR` `mfa.seed_unreadable` (tenant and factor ids) once per factor per hour.

**Recovery codes.** `identity.mfa.recovery-codes` codes (C10), each 10 characters of the Crockford
base32 alphabet in lower case (50 bits), shown as `xxxxx-xxxxx`. Stored as HMAC-SHA-256 with
`KN_IDENTITY_HASH_KEY` over the normalized code (C7), the way client secrets are. A code is found by
its hash (one indexed lookup), so there is no per-code verification loop. Rotating
`KN_IDENTITY_HASH_KEY` voids every recovery code, as it voids every client secret; the runbook says
so beside the client secrets.

**Removal.** The factor (and its codes, by cascade) goes when an admin resets it (C11). When core
erases a user, kn-identity removes the user's factor wherever it removes the user's password
credential, in the same transaction.

**No import.** `kn-migrate-from-kelta` imports no factor: production has none, and the reference's
seeds are sealed with its own key. A user of a migrated tenant whose method requires MFA enrols at
the first sign-in.

### C6. The MFA step at sign-in

**The invariant** (review finding 8). No browser session, authorization code, refresh token or
access token is issued to a user whose C4 step is not **nothing**, except through C6's completion.
In code, `start_session`, `start_session_with` and every token mint for a user take a
`SecondFactorDone` value that only the MFA decision (step nothing) or the completion constructs, so a
new path cannot compile around the step (as rule 4 types tenant access). A path with no page to show
the step (direct login, C9; spec p5/11's headless magic link; any later grant that signs a user in)
answers `mfa_required` as C9 does.

Today's interactive paths are the password form `POST I/login`, the federation callback and
confirmation of spec p5/06, and the magic-link landing of spec p5/10. Each reaches the decision after
its method succeeded:

- **nothing**: the sign-in goes on as today;
- **challenge** or **enrol**: no session is written. The proving transaction commits its audit
  entries only. A record the method would make at sign-in, a federated link above all (spec p5/06
  C11, C12: `verified-email`, `confirm-password`), is **not** written then: it goes into the ticket
  as a pending link and is written by the completion, in its transaction (review finding 1). An
  abandoned or failed step leaves no link. kn-identity stores an MFA ticket and answers `200` with the
  challenge or the enrolment page.

The pending authorization request is taken (as the forced change takes it) and its contents move
into the ticket.

**The MFA ticket.** `KN_IDENTITY_TICKETS`, key `m.<sha256(ticket)>`, TTL
`identity.authorize.pending-ttl-seconds`. The ticket is 32 random bytes, base64url, a hidden field
`mfa_request` of the page; it is stored only as its hash. The value holds: the tenant id, the user
id, the method's `name`, the step (`challenge` or `enrol`), the factor id (challenge) or the
enrolment seed sealed under the C5 key with AAD `tenant ‖ user ‖ ticket hash` (enrol), the
pending authorization request, the anonymous browser cookie's hash it is bound to, the credential
epoch of the password check (when the method was `password`), the federated identity id or the
pending link (when the method was `oidc`), a `then` (a forced or expired change still due), and
`expiresAt`. An anonymous cookie is set again for the ticket's lifetime, as
the forced change does.

**Every MFA route**, before anything else: an unknown, expired, other-tenant or taken ticket, or a
cookie that is not the ticket's binding, answers the "Sign-in error" page `400` with nothing
checked or counted (the forced change's rule).

**Completion.** On a correct code (C7) or at `POST I/mfa/continue` after an enrolment (C8), in one
`TenantTx` under the user lock, re-check (review findings 11, 12):

- the user: `ACTIVE`, the `statusChangedAt` rule;
- the credential epoch unchanged (method `password`);
- the factor: the ticket's factor id still exists (a challenge, or a continuation, which holds the
  id the enrolment made);
- the method: the tenant's sign-in data read again (spec p5/02, fail closed), and the method still
  enabled and offered to the user's type and profile;
- for `oidc`: the federated identity still linked (an existing link), or the pending link still
  allowed by spec p5/06's link checks (C11–C13), which then writes it.

Any change answers the sign-in form again with "Your account changed meanwhile. Sign in again."
and no session. Then take the ticket, write the session (a new session id: R10), commit, and
`finish_sign_in`. The session records `secondFactor` (`totp`, `recovery-code`, `enrolled` or
`idp`), which the audit entry carries (C15) and the ID token's `amr` shows (C18).

**Order.** The MFA step comes before a forced or expired password change (spec p5/04 C8, which
names this slice). A password sign-in whose check answered "must change" and whose step is a
challenge or an enrolment stores the MFA ticket with `then: change` (epoch, `expired`). Its
completion then starts the change (`password::forced::start`) instead of a session, so a password
alone can neither change the password nor end the user's sessions.

**Cancel** (R9; review finding 16). Each MFA page has a Cancel button, a form `POST I/mfa/cancel`
with `mfa_request`. It takes the ticket (after the binding check) and answers `303` to the client's
authorize URL (the ticket's pending request), which shows the sign-in form. A back button then
reaches only a taken ticket.

**What a correct password reveals.** The challenge page shows that the password was right. That is
inherent to a second factor and the reference's behaviour. C7's lock forces a password change and
C12's notice tells the user (review finding 4).

**Every MFA page** (challenge, enrolment, codes) is served with `Cache-Control: no-store` (review
finding 15): each carries a ticket, and two a secret.

### C7. The challenge

`POST I/mfa/challenge` (form: `mfa_request`, `code`) and `POST I/mfa/recovery` (form:
`mfa_request`, `recovery_code`). Both bodies are never logged (C16).

In one `TenantTx` under the user lock:

1. **Locked**: `locked_until > now()` refuses without checking: the page again with "Too many failed
   attempts. Please try again later." Not counted.
2. **TOTP**: `code` is exactly 6 ASCII digits, else wrong. The code is compared, in constant time,
   with the codes of every step `now − s … now + s`, `s` = `identity.mfa.totp.skew-steps`. Of the
   steps that match, the greatest `t` with `t > last_step` is accepted (review finding 19), and
   `last_step = t`. When every match is `≤ last_step` the code is **replayed**. The page shows a
   replayed code with the wrong code's text, so it never confirms that a captured code was genuine;
   only the audit reason tells them apart.
3. **Recovery**: the code normalized (trimmed, spaces and `-` removed, lower case, `i`/`l` read as
   `1` and `o` as `0`, Crockford's rule) must be 10 characters; its HMAC is looked up among the
   factor's unused codes. A hit sets `used_at`.
4. **Success**: `failed_attempts = 0`, `locked_until = NULL`, `lock_count = 0`, `last_used_at =
   now()`, a lazy rewrap (C5), then the completion (C6) in the same transaction.
5. **Failure** (wrong or replayed): `failed_attempts + 1`, starting again from 1 when a lock ran
   out (R8). At `identity.mfa.max-failures` the factor locks (below), and the page shows the lock
   text. Otherwise the page again with "Invalid verification code. Please try again." (TOTP) or
   "Invalid recovery code." (recovery), the same ticket.

**The lock** (review findings 3, 4, 17). `lock_count + 1`; `locked_until = now() +
min(identity.mfa.lock-seconds × 2^(lock_count − 1), identity.mfa.lock-max-seconds)`. The lock grows
with each lock in a row and only a success (step 4) or a reset (C11) starts it again, so guessing is
bounded (C10). In the same transaction:

- the user's password credential, when there is one, is flagged `force_change` (spec p1/09b): the
  real user's next sign-in, with password and factor, changes the password before a session starts
  (C6 → Order), so the person who knew it loses it;
- `mfa.locked` is written for every lock;
- the `user.mfa_locked` notice is staged unless one was staged for this user within
  `identity.mfa.lock-notice-interval-seconds`.

A user whose factor's seed is unreadable (C5) gets only the recovery form. A recovery code submitted
when none is left is not counted and nothing is checked (review finding 18): the form says "No
recovery codes are left. Ask an administrator to reset two-factor authentication.".

A recovery-code sign-in shows no extra page: the codes left are in its audit entry and the
admin's status (C11). Regenerating codes is a self-service job of a later slice (§5 Q1).

**Pages** (`templates/`, autoescaped, the tenant's theme and copy like every page, spec p5/02):

- challenge: heading "Two-factor authentication", "Enter the 6-digit code from your authenticator
  app.", input `code` (`inputmode="numeric"`, `autocomplete="one-time-code"`, `maxlength="6"`),
  button "Verify"; a second form with input `recovery_code` (`autocomplete="off"`), button "Use
  recovery code", shown by a "Use a recovery code" toggle; the Cancel form;
- the error text in `.alert-error`, as the sign-in form.

### C8. Enrolment

The enrolment page shows:

- heading "Set up two-factor authentication", "Scan the QR code with your authenticator app, then
  enter the 6-digit code it shows.";
- the QR code of the `otpauth://totp/<label>?secret=<seed>&issuer=<issuer>&algorithm=SHA1&digits=6&period=30`
  URI as an inline SVG drawn by kn-identity (no request leaves the page; the page's CSP has no new
  source). `issuer` is the tenant's display name (C16), `label` is `<issuer>:<email>`, both
  percent-encoded (Key Uri Format);
- the seed as base32 text (RFC 4648, no padding) in `#mfa-secret`, for manual entry, and the URI in
  the `href` of `#mfa-uri`, for a phone that opens it;
- a form `POST I/mfa/enrol` with `mfa_request` and `code`, button "Verify and enable".

The seed is made when the ticket is stored, so a reload or a wrong code shows the same seed (R4).
It reaches the browser only in this page.

`POST I/mfa/enrol`: the code is checked against the ticket's seed as C7 step 2 (no `last_step` yet;
the accepted step becomes it). A wrong code renders the page again with "Invalid verification code.
Please try again." and counts on the ticket: after `identity.mfa.max-failures` wrong codes the
ticket is taken and the "Sign-in error" page says "Too many failed attempts. Sign in again." No
factor exists yet, so there is nothing else to lock.

A correct code, in one `TenantTx` under the user lock: check the C6 completion conditions (the user
still has no factor), insert the factor and its recovery codes, stage `user.mfa_enrolled` (C12),
write `mfa.enrolled`, replace the ticket by a **continuation** (same key, step `codes`, the new
factor's id, no seed), commit. The answer is the recovery codes page:

- heading "Save your recovery codes", "Each code signs you in once if you lose your authenticator.
  They will not be shown again.";
- the codes in `<ol id="recovery-codes">`, a "Download codes" button (a `data:` text file built on
  the page by script whose hash is in the CSP, spec p5/02 → pages), and a form `POST I/mfa/continue`
  with `mfa_request`, button "I have saved my codes".

`POST I/mfa/continue` completes the sign-in (C6), with `secondFactor: enrolled`. Its ticket holds no
secret; a lost continuation leaves an enrolled user who signs in again with a code.

### C9. Direct login

`POST I/auth/direct-login` (test only, spec p1/09a) asks C4 after the password check. A step other
than **nothing** answers `401`
`{"error":"mfa_required","error_description":"This account requires multi-factor authentication; use the browser sign-in"}`,
R11's body, before any grant is written. It is not a failure for lockout and does not reset the
count. It writes `sign-in.failed` with `reason: mfa-required` (C15). The order with spec p1/09b and
p5/04 C8 (review finding 13): an account that is MFA-bound and whose credential is flagged or expired
answers `mfa_required`, not `credentials_expired`.

### C10. Settings

kn-identity's `package/platform/setting-definitions.json`, category `mfa`, read live. The guessing
limits are **protected, platform scope only** (review finding 3), like `identity.direct-login.enabled`:
a tenant admin, or a leaked admin PAT, cannot widen them. The other two are platform and tenant.

| Key | Scope | Schema | Default | Meaning |
|---|---|---|---|---|
| `identity.mfa.totp.skew-steps` | platform | integer 0–1 | 1 | steps accepted either side of now (R3) |
| `identity.mfa.max-failures` | platform | integer 3–10 | 5 | failed attempts before a lock (R8) |
| `identity.mfa.lock-seconds` | platform | integer 60–3600 | 300 | the first lock's length (R8) |
| `identity.mfa.lock-max-seconds` | platform | integer 86400–604800 | 86400 | the longest lock (C7); at least a day, so the bound below holds |
| `identity.mfa.lock-notice-interval-seconds` | platform, tenant | integer 3600–604800 | 86400 | at most one lock mail per user in this time (C12) |
| `identity.mfa.recovery-codes` | platform, tenant | integer 5–20 | 10 | codes made at enrolment (C17) |
| `identity.mfa.reset-max-auth-age-seconds` | platform, tenant | integer 60–3600 | 900 | how recent an admin's sign-in must be to reset (C11) |

**The guessing bound.** With skew `s`, a guess hits one of `2s + 1` codes in 10⁶. At the defaults
(5 failures, 300 s doubling to 86 400 s), reaching the cap takes 9 locks and about 1.8 days, then 5
guesses a day: about 190 guesses in 30 days, a 0.06 % chance with `s = 1`. At the widest bounds (10
failures, 60 s, a one-day cap, `s = 1`): 11 locks in about 1.5 days, then 10 a day, about 400 guesses, 0.12 % in 30
days. Each lock also forces a password change at the real user's next sign-in.

The TOTP algorithm, digits and period are not settings: every authenticator app supports only
SHA-1, 6 digits and 30 seconds reliably, and a factor made with other values would break when the
setting changed.

### C11. The resource `I/mfa-factors`

JSON:API 1.1, type `mfa-factors`, on the issuer base like `federated-identities` (spec p5/06),
kn-protocol `openapi/identity/mfa-factors.yaml`. Two kn-identity edge routes, split as spec
p5/06's `identity.federated-identities` and `identity.federated-identity` are (review finding 2), each
`issuer`, tenant, `auth: required`, with its preflight in `preflight`:

- `identity.mfa-factors`: `/mfa-factors`, `GET`, `OPTIONS`, no tag;
- `identity.mfa-factor`: `/mfa-factors/*`, `DELETE`, `OPTIONS`, route tag `credential-issuance`
  (spec p5/04 C11's widened meaning: it lifts a protection of a credential).

**`GET I/mfa-factors?filter[user]=<id>`**: the user's factor, as a list of 0 or 1 resources. The
callers are spec p5/06's for `federated-identities` (review finding 14): a session's access token
or a PAT of a user of the issuer's tenant; a delegated token, a connected app's token or a service
token is `403` `FORBIDDEN`. `filter[user]` is required and is a UUID (`400` `INVALID_PARAMETER`
otherwise). The caller reads their own; another user's needs `MANAGE_USERS` in the issuer's tenant
(`403` `FORBIDDEN`). A user of another tenant, or an unknown id, answers an empty list for a caller
who may read others (no existence oracle beyond what the users API shows). Attributes:

| Attribute | Value |
|---|---|
| `kind` | `totp` |
| `enrolledAt` | `created_at` |
| `lastUsedAt` | `last_used_at` or null |
| `recoveryCodesLeft` | unused recovery codes |
| `lockedUntil` | while locked, else null |

Relationship `user`. The seed, `key_id`, `last_step` and the codes are never served.

**`DELETE I/mfa-factors/{id}`: the reset** (R15).

| Case | Answer |
|---|---|
| No caller | `401` `UNAUTHORIZED` |
| Anything but a user's code-flow access token (spec p5/04 C11's allowlist: a PAT, a service or principal token, a delegated token, a connected app's token) | `403` `FORBIDDEN`, before the factor is looked up |
| No `MANAGE_USERS` (the caller's own factor included) | `403` `FORBIDDEN` |
| The caller's session signed in longer ago than `identity.mfa.reset-max-auth-age-seconds` | `403` `REAUTHENTICATION_REQUIRED`, `meta.maxAuthAge` the seconds |
| A factor of a platform-admin grant holder, by a caller who is not an effective platform admin | `403` `FORBIDDEN` |
| Unknown id, or another tenant's | `404` `NOT_FOUND` |
| Core unreachable or over `identity.core-call.timeout-ms` | `503` |
| Success | `204` |

A user cannot remove their own factor: with only a session or a stolen token, that would undo the
factor's protection. An admin may reset their own, which the audit entry shows.

**Step-up** (review finding 5). A reset needs a recent sign-in: the `auth_time` of the caller's
session (read through the token's grant, server side) is within
`identity.mfa.reset-max-auth-age-seconds`. A stolen admin token older than that cannot strip factors
across the tenant. The record action's dialog (C13) answers `REAUTHENTICATION_REQUIRED` by signing
the admin in again (`prompt=login`) and retrying.

**Break-glass** (review finding 7). When a tenant's only admin has lost the factor and every code,
no one in the tenant can call the route. An operator runs `kn identity-mfa-reset --tenant <slug>
--user <id>` (kn-identity-admin, embedded in `kn` like `kn identity-mfa-rewrap`; kn-identity's serve
environment, `KN_CORE_URL` included: it reads core's observation of the user and stages the
revocation markers and the audit entry on kn-identity's outboxes; exit `0`, `1` no such factor,
`2` usage, `78` config). It does
the same transaction as a `DELETE`, writes `mfa.reset` with actor `operator`, and prints the counts,
never a secret.

Success, in one `TenantTx` under the user lock: delete the factor (its codes cascade), revoke the
user's grants and purge the user's sessions through `Revocations::revoke` (reason `mfa-reset`,
spec p1/09b's procedure with its markers), stage `user.mfa_reset` (C12), write `mfa.reset` with
`sessionsEnded`, commit. An open MFA ticket of the user fails its completion (the factor changed,
C6). The lock count goes with the factor.

**What a reset does not do** (review finding 4, in part). It leaves the user's password. When the
reset is for a lost phone that is right. When the admin suspects the password is known too, they also
send spec p2/17's admin password reset, which the dialog offers as a second step ("Also reset the
password"). Without that, a person who knows the password can enrol their own authenticator at the
next sign-in, before the real user does: the same residual risk any never-enrolled user whose rule
requires MFA has. The `user.mfa_enrolled` notice is how the real user learns of it.

### C12. Notices

Three linkless notices through spec p2/17's delivery intents, each a purpose of
`delivery::crypto::Purpose` and a seeded `message-templates` row of kn-notify's package (beside
`user.account_unlocked`, kn-notify 2.6.0), with the variables `firstName?` and `changedAt`; the
tenant's name is the render context's `tenant.name`, as in every identity notice:

| Purpose | Template | Staged when |
|---|---|---|
| `MFA_ENROLLED` (6) | `user.mfa_enrolled` | an enrolment commits (C8) |
| `MFA_RESET` (7) | `user.mfa_reset` | a reset commits (C11) |
| `MFA_LOCKED` (8) | `user.mfa_locked` | a lock is set (C7), at most once per `identity.mfa.lock-notice-interval-seconds`; also `lockedUntil` |

Each notice ends with "If this was not you, change your password and contact your administrator."
(`user.mfa_locked`: "Someone entered your password but not your second factor. You will be asked to
choose a new password at your next sign-in.").

The lock notice is new: a lock means someone knew the password, and the user should change it.

### C13. The record action

kn-core's system metadata gets the component `core.users.mfa`: `placements: ["record-action"]`,
`authorPermission: "MANAGE_USERS"`, `bundle: "setup"`, `category: "actions"`, no props, as
`core.users.unlock`. Its label "Two-factor authentication". The dialog reads
`GET I/mfa-factors?filter[user]=<record id>` and shows:

- not enrolled: "Two-factor authentication is not set up.";
- enrolled: "Set up on <enrolledAt>", "Last used <lastUsedAt>" or "Not used yet", "<n> recovery
  codes left", and "Locked until <lockedUntil>" when locked; a "Reset" button, disabled while
  pending, which asks to confirm with "The user's authenticator and recovery codes stop working and
  every session of the user ends. If their sign-in method requires two-factor authentication, they
  set it up again at the next sign-in.", then sends the `DELETE`;
- the outcome as a live status, "Two-factor authentication was reset.", with a second button "Also
  reset the password" that sends spec p2/17's admin password reset (C11 → What a reset does not do);
- `REAUTHENTICATION_REQUIRED`: "Sign in again to reset two-factor authentication." and a "Sign in"
  button that starts the shell's sign-in with `prompt=login` and comes back to the record (C11 →
  Step-up); any other refusal shows the error's detail.

The seeded view `core.users.detail` adds `core.users.mfa` to its `actions`, after
`core.users.unlock`. The `ui-messages` rows carry the texts (spec p2/41); kn-shell's setup bundle
builds the dialog. kn-shell's setup bundle calls the issuer with the user's session token, as the
unlock does.

### C14. The rule editor

kn-core's system metadata gets the component `core.auth-methods.mfa-rule`: `placements: ["view"]`,
`bundle: "setup"`, `authorPermission: "MANAGE_USERS"`, bound to the record's `mfa` field. It edits
`mfa` with:

- a choice of "Never", "Always" and "Only for these profiles";
- with the last, a multi-select of the tenant's profiles by name (read through `GET /api/profiles`);
- on an `oidc` method only, "Accept the identity provider's two-factor authentication when it
  reports" and a multi-select of the C3 values.

It replaces the JSON field editor of `mfa` in the seeded views `core.auth-methods.new` and
`core.auth-methods.edit` (spec p5/02 → Setup page: "until slice 05 adds a profile picker"). The
server's refusals (C2) show at their pointers as any field error. There is no MFA policy page or
route: the tenant's MFA policy is its methods' rules.

### C15. Audit

Rows of core's `event-types` catalog (`producers: ["kn-identity"]`, `since: "p5/05"`), enqueued in
the transaction that commits the change:

| `name` | Category | Severity | Actor | `user` | `target` | `details` | Emitted |
|---|---|---|---|---|---|---|---|
| `mfa.enrolled` | `sign-in` | info | `user` | the account | `oauth-client` | `kind` (`totp`), `recoveryCodes` (int), `authMethod` | an enrolment commits (C8) |
| `mfa.locked` | `sign-in` | warning | `anonymous` | the account | `oauth-client` | `failedAttempts`, `lockCount`, `lockedUntil`, `noticeStaged` (bool) | a lock is set (C7) |
| `mfa.reset` | `user` | warning | `user`, `platform-admin` or `operator` | the account | `user` | `sessionsEnded` (int) | a reset commits (C11, or the break-glass runner) |

`mfa.locked` and `mfa.reset` are `triggerable` with `readPermission: "MANAGE_USERS"`, like
`account.locked`, so a flow can react (spec p3/09).

Existing entries gain:

- `sign-in.succeeded` `details.secondFactor`: `totp`, `recovery-code`, `enrolled` or `idp`;
  absent when the step was nothing. With `recovery-code`, also `recoveryCodesLeft` (int). It is
  written at the completion (C6), not at the method's success: a sign-in that stops at its MFA step
  writes no `sign-in.succeeded`.
- `sign-in.failed` `details.reason` gains `mfa-wrong-code`, `mfa-replayed`, `mfa-locked`,
  `mfa-recovery-wrong`, `mfa-recovery-none`, `mfa-enrol-wrong` and `mfa-required` (direct login,
  C9), each with `authMethod`. `mfa-replayed` is the only place a replay shows (C7). These have a user and a proven method, so they are not coalesced (spec p2/11 →
  Coalescing), and the lock bounds their number.

### C16. Secrets

`.claude/docs/secrets.md` gains, with its tests:

- **Stored**: the sealed seed (`Secret<Vec<u8>>`), the recovery-code HMACs (`Secret<[u8; 32]>`),
  the MFA ticket's sealed enrolment seed;
- **In transit**: the seed and the `otpauth` URI (the enrolment page only), the TOTP code, a
  recovery code (the form, and the codes page once), the MFA ticket (`mfa_request`).

The bodies of `POST I/mfa/challenge`, `I/mfa/recovery`, `I/mfa/enrol` and `I/mfa/continue` are
never logged or traced; the forms' secrets leave the parsed pairs at once (`web::take_secret`).
`it::full_flow_and_no_secret_reaches_tracing` adds an enrolment and a challenge, and
`store::tests::passwords_and_ticket_have_no_serialize` adds the new types. Every MFA page is
`Cache-Control: no-store` (C6).

### C18. `amr` in the ID token

The ID token kn-identity issues gains `amr` (OIDC Core 2, values from RFC 8176), and
`claims_supported` lists it. It is built from the session, in this order, without duplicates:

- the method: `pwd` for `password`; nothing for `oidc` or a magic link (RFC 8176 has no value for
  either);
- the second factor: `otp` and `mfa` for `totp` or `enrolled`; `mfa` for `recovery-code`; for `idp`,
  the ID token's values that matched `acceptAmr` (C3), and `mfa`.

An empty list is omitted. A refresh keeps the session's value. The **access token's** `amr` is
unchanged (spec p5/04, kn-identity `oidc/claims.rs`): Cedar policies read it with its own values
(`app`, `pwd`, …), and this slice does not move them.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET`/`PUT /api/admin/mfa/policy`, `password_policy.mfa_required` | Replaced by `auth-methods.mfa` (spec p5/02 C5, C2 here) | `W/controller/MfaAdminController.java:104-149` |
| `GET /api/admin/mfa/users/{userId}/status`, `POST …/reset` | Replaced by `I/mfa-factors` (C11) | `MfaAdminController.java:37-102` |
| `GET /mfa-challenge`, `GET /mfa-setup` | The pages are the answers of the sign-in post (C6), as the forced change is | `MfaController.java:58`, `:129` |
| `platform_user.mfa_enabled` | Duplicated the enrolment; kn-identity's factor row is the one source | `TotpService.java:127-128`; V107 |
| The MFA policy page's "Allowed methods" and "Enrollment grace period" | UI only: the server read and wrote `mfaRequired` alone | `U/pages/SecuritySettingsPage/MfaPolicyPanel.tsx:20-21`, `:53`, `:130-160` |
| `TotpService.disableMfa` (self-disable with a code) | No caller; a user cannot remove their own factor (C11) | `TotpService.java:201-208` |
| SMS OTP | `later` (Phase 5 Decisions, Q3) | inventory `identity.sms-otp` |
| The third-party QR image | Leaked every seed (C8) | `AT/mfa-setup.html` |
| `user_totp_secret.verified` | A factor row exists only once verified; enrolment's seed lives in the ticket | V107 |

## 5. Open questions

Phase 5's terms approve this spec as written. These are the product calls it makes, with the
extractor's recommendation, which the spec follows.

- **Q1. Self-service management.** Today a user can only enrol when their rule requires it, and
  cannot regenerate recovery codes or move to a new phone without an admin reset. *Recommendation:*
  keep this slice to today's jobs. A small later slice adds a signed-in user's "Security" page on
  the issuer (enrol by choice, regenerate codes, re-enrol), behind a fresh password re-check, so a
  stolen session cannot replace the factor. The resource `I/mfa-factors` and the step are its seams.
- **Q2. The seeded rule.** The seeded `password` method keeps `mfa: {required: "never"}`, so no
  tenant's sign-in changes when this slice ships, and each tenant turns MFA on per profile.
  ASVS V6.3.3 then holds per tenant, and `docs/asvs.json` says so. *Recommendation:* keep `never`.
  The alternative (`profiles` with the admin profile in new tenants) would force every new tenant's
  first admin to enrol before any setup.
- **Q3. Passkeys.** Not in Phase 5 (Decisions, Q3). They would be a second `kind` of
  `identity.mfa_factor` and of the challenge, and possibly a sign-in method of their own.

## 6. Test map

Black-box cases are `acceptance/auth/tests/mfa.spec.ts › …`; internal ones are kn-identity
(`mfa::it::…`, `mfa::…`) or kn-core unit tests.

| Rule | Test |
|---|---|
| R1, C4 | `› an enrolled user is challenged even when the rule is never`; `› a valid code finishes the sign-in` |
| R2, C2, C4 | `mfa::it::always_makes_every_user_without_a_factor_enrol` (internal: `always` changes every user of the shared tenant) |
| R2, C4 | `› profiles asks only the named profiles`; `mfa::rule::tests::every_branch` (null profile, enrolled with a matching `acceptAmr`, not enrolled with one, always, profiles) |
| R3, C10 | `mfa::totp::tests::rfc6238_vectors` (the RFC's SHA-1 vectors); `mfa::totp::tests::skew_is_the_setting` |
| R4, C8, C16 | `› enrolment shows the seed, the otpauth URI and an inline QR code` (issuer = label prefix, `no-store`); `› a wrong enrolment code keeps the seed`; `mfa::it::mfa_pages_send_the_csp` |
| C8 | `mfa::it::enrol_failures_take_the_ticket` |
| R5, C7 | `› a code is accepted once` (the wrong code's text, reason `mfa-replayed`); `mfa::totp::tests::an_older_step_after_a_newer_one_is_replayed`; `mfa::totp::tests::the_greatest_unspent_step_is_accepted` |
| R6, C17 | `› enrolment shows the recovery codes once and continue finishes the sign-in` |
| R7 | `› a recovery code signs in once`; `mfa::recovery::tests::normalization` |
| C7 | `mfa::it::a_recovery_code_with_none_left_is_not_counted` |
| R8, C7, C12 | `› failures lock the second factor` (the lock text, `lockCount`, reason `mfa-locked`); `mfa::it::a_lock_that_ran_out_counts_from_one`; `mfa::it::locks_in_a_row_double_up_to_the_cap`; `mfa::it::a_success_resets_the_lock_count`; `mfa::it::the_lock_flags_the_password`; `mfa::it::the_lock_notice_is_rate_limited` |
| R9, C6 | `› cancel takes the ticket and goes back to the sign-in form` |
| R10 | `mfa::it::completion_writes_a_new_session` |
| R11, C9 | `› direct login of an enrolled user answers mfa_required`; `› direct login of a user who must enrol answers mfa_required`; `mfa::it::mfa_required_wins_over_credentials_expired` |
| R12, C5 | `mfa::it::the_seed_is_sealed_and_bound` (a row copied to another user does not open); `mfa::it::recovery_codes_are_only_hmacs`; `mfa::it::a_previous_key_seed_opens_and_is_rewrapped`; `kn` `serve::tests::identity_reads_the_previous_key` (`78` on a bad value) |
| C5 | `mfa::it::the_rewrap_counts_each_factor`; `kn-identity-admin` `mfa::tests::mfa_rewrap_counts_and_exit_codes`, `mfa::tests::mfa_rewrap_config_names_the_variable` |
| R13, C12 | `mfa::it::enrolment_and_reset_stage_their_notices` |
| R14, C11 | `› an admin reads a user's status` (`400` on a non-UUID); `› a member reads only their own status` (a PAT may read); `mfa::it::delegated_app_and_service_tokens_cannot_read` |
| R15, C11, C12 | `› a reset removes the factor and ends the user's sessions` |
| C11 | `› a reset needs MANAGE_USERS and refuses a PAT`; `› a reset of an unknown factor answers 404`; `mfa::it::a_grant_holders_factor_needs_a_platform_admin`; `mfa::it::a_reset_fails_an_open_ticket`; `mfa::it::a_stale_session_needs_reauthentication`; `mfa::it::an_operator_reset_writes_an_operator_entry`; `kn-identity-admin` `mfa::tests::mfa_reset_needs_a_tenant_and_a_user_id` |
| R16, C2 | `› an unknown profile in the rule is refused`; `› a profile a rule names cannot be deleted` |
| C3 | `› acceptAmr is refused on a password method`; kn-protocol schema test `auth_method_mfa_refuses_single_factor_amr`; `it::federation::mfa::accepted_amr_skips_the_enrolment`; `it::federation::mfa::amr_not_listed_enrols`; `it::federation::mfa::an_enrolled_user_is_challenged_whatever_the_amr` |
| R17, C15 | `› the audit log has the enrolment, the step and the reset` |
| C1, C6 (invariant) | `it::federation::mfa::an_enrolled_users_federated_sign_in_is_challenged`; `it::federation::mfa::a_pending_link_is_written_only_at_completion`; `it::portal::the_step_follows_a_magic_link`; the type guard is checked by compilation (`SecondFactorDone`) |
| C6 | `› a ticket from another browser is refused`; `mfa::it::a_password_change_meanwhile_restarts`; `mfa::it::the_ticket_is_taken_once`; `mfa::it::a_continuation_after_a_reset_restarts`; `mfa::it::a_method_disabled_meanwhile_restarts`; `it::federation::mfa::an_unlinked_identity_meanwhile_restarts` |
| C6 (order) | `mfa::it::the_forced_change_follows_the_factor` (a flagged credential with a factor: no change form before the code) |
| C10 | `› the MFA settings have their defaults and bounds` (the guessing limits are platform scope only) |
| C13, C14 | `› the record action and the rule editor are seeded` |
| C16 | `it::full_flow_and_no_secret_reaches_tracing`; `mfa::it::mfa_route_bodies_are_not_logged`; `store::tests::passwords_and_ticket_have_no_serialize`; `mfa::it::every_mfa_page_is_no_store` |
| C18 | `oidc::claims::tests::id_token_amr_per_second_factor`; `oidc::claims::tests::access_token_amr_is_unchanged` |
| C2 (commit stage) | kn-core `authz_it::auth_methods::a_profile_delete_with_the_rule_change_in_one_apply_passes` (a DB test on a real tenant: the plan that deletes the profile alone answers `409 IN_USE`; with the rule change in the same plan it applies) |

## 7. Contracts touched

kn-protocol:

- `schemas/identity/auth-method-mfa.v1.schema.json` 1.1: `acceptAmr` (C3); its copy in
  `schemas/config/types/auth-methods.v1.schema.json` and `schemas/internal/sign-in-data.v1.schema.json`;
- `openapi/identity/mfa-factors.yaml` (new); kn-identity's `routes.json` (`identity.mfa-factors`,
  and `identity.mfa-factor` tagged `credential-issuance`); `openapi/identity/oidc.yaml`: `amr` in the
  ID token and `claims_supported` (C18), the pages' `POST I/mfa/cancel`;
- `schemas/events/event-types.v1.yaml`: `mfa.enrolled`, `mfa.locked`, `mfa.reset`; the new
  members of `sign-in.succeeded` and `sign-in.failed`, with examples;
- `modules/kn-identity/package/platform/setting-definitions.json`: the seven `identity.mfa.*` keys,
  four of them platform scope only;
- the error codes `AUTH_METHOD_PROFILE_UNKNOWN` and `REAUTHENTICATION_REQUIRED` (new), and `IN_USE`'s
  `meta.dependants` naming `auth-methods` rows;
- the internal sign-in data and `auth-method-mfa.v1`: `acceptAmr`'s enum of second-factor values.

kn-dev: `kn`'s config declares `KELTA_ENCRYPTION_KEY_PREVIOUS` for kn-identity too (C5), and the
split stack passes it to `kn-identity`; `kn identity-mfa-rewrap` and `kn identity-mfa-reset`.

kn-core metadata: `components.json` (`core.users.mfa`, `core.auth-methods.mfa-rule`), `ui-views.json`
(`core.users.detail`, `core.auth-methods.new`, `.edit`), `ui-messages.json`, the three
`message-templates` rows, `event-types.json`.

## 8. Docs to update

- kn-identity `CLAUDE.md` (package map: `mfa`, the routes, the migration), `.claude/docs/mfa.md`
  (new: the step, the ticket, storage, rotation, the runbook query), `secrets.md` (C16),
  `pages.md` (the three pages), `oidc.md` (the step after the form), `federation.md` (C3),
  `docs/asvs.json`: V6.3.3, V6.4.4, V6.5.1–V6.5.5 from `planned` to tests, V6.3.3 with Q2's note.
- kn-core `docs/runbooks/field-keys.md`: kn-identity's seeds ride the same ring, and
  `kn identity-mfa-rewrap` before the previous key is retired (C5).
- kn-dev `.claude/docs/kn-binary.md`: the two `kn identity-mfa-*` runners; `.claude/docs/stacks.md`:
  the split stack's new variable.
- The specs of slices 03 (password recovery: a reset link that signs the user in goes through the
  step) and 11 (headless magic link: answers `mfa_required` when the step is not nothing), when they
  are written: C6 → The invariant. Each later sign-in slice names the step.
- kn-dev `specs/p2/11-security-audit-log.md`: the new entries and members (C15);
  `specs/p5/02-sign-in-methods.md`: the served values and the editor (cross-reference only).
- `inventory/features.yaml`: both rows note the spec; they turn green when the slice is built and
  its cases pass.
- `acceptance/auth/README.md`: the inventory table and the status (done in this PR).
- This status line, and row 05 in `specs/p5/README.md`.

## 9. Reviewer bot dispositions

The reviewer bot's findings on this spec (PR comment "Reviewer bot — spec p5/05") and how the spec
answers each.

| # | Finding | Disposition |
|---|---|---|
| 1 | `acceptAmr` let a federated sign-in skip an enrolled user's factor; a sign-in-made link committed before the step | Accepted. An enrolled user is always challenged (C3, C4 step 1); `acceptAmr` only spares a non-enrolled user the enrolment. A link made at sign-in is held in the ticket and written at completion (C6). |
| 2 | One route for read and reset; a `credential-issuance` tag on the read refuses PATs that should read | Accepted. Two routes, `identity.mfa-factors` (read, no tag) and `identity.mfa-factor` (`DELETE`, tagged), as spec p5/06 splits them (C11); a case checks a PAT reads its own status. |
| 3 | A tenant admin could widen the guessing limits; a fixed lock allows steady guessing | Accepted. The guessing limits are platform scope only and tighter (C10); locks in a row double up to `identity.mfa.lock-max-seconds`, and C10 states the bound. |
| 4 | A lock shows the password is known, but nothing makes the user change it; a reset keeps the password | Accepted in part. A lock flags the password `force_change` (C7). A reset keeps the password by design (a lost phone), and the dialog offers spec p2/17's reset as a second step; the residual enrolment race is stated (C11), and every notice says what to do. |
| 5 | A stolen admin token could strip every factor in the tenant | Accepted. A reset needs a sign-in within `identity.mfa.reset-max-auth-age-seconds`, else `403 REAUTHENTICATION_REQUIRED`; the dialog signs in again (C11, C13). The cases use a freshly signed-in admin. |
| 6 | kn-identity does not read `KELTA_ENCRYPTION_KEY_PREVIOUS`; lazy rewrap alone never finishes | Accepted. kn-identity declares the variable (`78` on a bad value), the stacks pass it, and `kn identity-mfa-rewrap` rewraps every seed (C5). |
| 7 | A tenant whose only admin lost the factor has no way back | Accepted. `kn identity-mfa-reset`, an audited operator runner (C11 → Break-glass; C15 actor `operator`). |
| 8 | Nothing stops a later sign-in path from starting a session without the step | Accepted. C6 states the invariant and a type guard (`SecondFactorDone`); a path with no page answers `mfa_required`; §8 names slices 03 and 11. |
| 9 | The components lookup used `filter[name]`; components are keyed by `key` | Fixed in the case. |
| 10 | `acceptAmr` accepted single-factor values such as `pwd` | Accepted. The enum holds only second-factor values (C3); `acr` is not read, and C3 says why. |
| 11 | A continuation after a reset could still finish | Accepted. The continuation holds the new factor's id, and completion checks it still exists (C6, C8). |
| 12 | Completion did not re-check the method or the federated link | Accepted. Completion re-reads the sign-in data and the link (C6). |
| 13 | Direct login's order with an expired credential was unstated | Accepted. `mfa_required` wins over `credentials_expired` (C9). |
| 14 | The read's callers and its `filter[user]` validation were loose | Accepted. Spec p5/06's caller rules; a non-UUID is `400` (C11), and a case checks it. |
| 15 | Only two of the MFA pages were `no-store` | Accepted. Every MFA page is `no-store` (C6, C16); the cases check the enrolment and codes pages. |
| 16 | Cancel as a link left the ticket live | Accepted. Cancel is `POST I/mfa/cancel`, which takes the ticket and answers `303` (C6); the case checks a later code is refused. |
| 17 | Lock notices could flood a user's mailbox | Accepted. At most one per `identity.mfa.lock-notice-interval-seconds` (C7, C12). |
| 18 | A recovery submit with no codes left counted as a failure | Accepted. Not counted, nothing checked (C7). |
| 19 | The replay text confirmed a captured code was genuine; a match at an older step could hide a newer one | Accepted. The greatest unspent matching step is accepted; a replay shows the wrong code's text and only the audit reason differs (C7, C15). |
| 20 | Relying parties cannot see that a second factor was used | Accepted in part. The ID token gains `amr` (C18). The access token's `amr` stays as it is: Cedar policies read its values. |
| 21 | The reset case read `userinfo` once, before the markers could arrive | Fixed: `eventually`. |
| 22 | The `always` case changed the whole shared tenant; the profile cleanup swallowed failures | Accepted. `always` is an internal test; `withMfaProfile` moves its users to Standard User and the drop must succeed. |
| 23 | The QR case checked only that the issuer is not a brand, and not the CSP | Accepted in part. The case checks the issuer is the label's prefix; the CSP is an internal pages test. |
| 24 | The other-browser case had no anonymous cookie of its own; the bounds case could leave values | Fixed. The other browser fails a sign-in first; the bounds case writes only refused values and checks the platform-only keys. |
| 25 | Black-box coverage of the lock and replay reasons was thin | Accepted in part. The cases check the lock text, `lockCount`, and the `mfa-locked` and `mfa-replayed` reasons; the lock escalation, notices and password flag are internal tests (§6). |

## 10. Build notes

What the build settled that the spec left open, or did differently:

- **Runner names.** The runners are `kn identity-mfa-rewrap` and `kn identity-mfa-reset`, one word
  each like `kn identity-client-secret`: `kn`'s commands are flat. The work is in kn-identity
  (`mfa::ops`, tested with its harness); kn-identity-admin only reads the config and prints.
- **The reset runner needs the serve environment.** It builds kn-identity's state
  (`kn_identity::operator_state`): the settings, the tenant registry, core's observation of the
  user (`KN_CORE_URL`) and both outboxes. Markers and the audit entry go through the outbox, never
  straight to NATS, so a crash after the commit loses nothing (rule 8).
- **Storage.** Migration `0013_mfa.sql` (after p5/03's `0011_recovery_links.sql` and p5/10's
  `0012_sign_in_links.sql`) adds `mfa_factor.lock_notice_at` (C7's notice interval)
  and gives `mfa_recovery_code` its own `id` and `created_at`, as the schema conventions require.
  The delivery purposes are `MfaEnrolled = 10`, `MfaReset = 11` and `MfaLocked = 12`; tags 6 and 7
  are p5/10's sign-in links, 8 and 9 p5/03's `PasswordReset` and `EmailVerification`.
- **The magic-link landing** (spec p5/10). It reaches C4 after its eligibility checks. A
  `magic-link` row still serves only `never` (core's `served_mfa`), so only an enrolled user has a step there. The landing has
  no page for the step yet, so it fails closed: the same refusal page as any refused redeem, no
  session, the link left open, and `sign-in.failed` `mfa-required`
  (`it::portal::the_step_follows_a_magic_link`). Serving the challenge after a magic link (an MFA
  ticket without a pending authorization request) is a follow-up.
- **Notices.** The three templates take `firstName` (optional) and `changedAt`; `user.mfa_locked`
  also `lockedUntil`. None takes the tenant's name.
- **The reset route.** `DELETE I/mfa-factors/{id}` is tagged `credential-issuance`, so the edge
  checks `cjti` on it; core's action is `MFA_RESET`.
- **Pages.** The recovery-code form is a `<details>` toggle on the challenge page (no script); the
  codes page's download is a `data:` link.
- **Locks.** `mfa-locked` is written when a code is refused because the factor is locked, as well
  as when the lock is set.
- **The step's transaction.** A password sign-in whose step is due commits only the credential
  epoch's first row, so the completion's epoch check finds it; nothing else is written before the
  completion. An expired password skips `password.expired` at the step: the change follows the
  factor (C6 → Order).
- **Not done here.** kn-identity has no user-erasure path yet, so nothing deletes a factor
  except a reset; the slice that adds erasure deletes the user's factor with the user's grants.


> **Later:** p10/14 R13 adds `acceptAcr` to an `oidc` method's rule (the broker's `acr`), beside `acceptAmr`.
