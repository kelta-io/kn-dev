# P5.04 — Password policy, history and lockout

> **Status:** 🟡 Spec reviewed (Craig, 2026-11-14: "i will accept your recommendations"; Q1
> decided as recommended, §5). The reviewer bot's 19 findings are answered in §9.
> ✅ Built (2026-11-17, [#646](https://github.com/kelta-io/kn-dev/pull/646), merged after Craig's review).
> Security slice (README → Security slices): the code PRs touch kn-identity (rule 10) and kn-core's
> metadata; they need Craig's review and never auto-merge (Phase 5 Decisions, Q5).
> **Repos:** kn-identity, kn-core, kn-protocol, kn-dev · **Extractor session:** this PR ·
> **Implementer session:** the build PR (2026-11-17)
> **Reference:** `kelta-io/kelta` at `2a24658cc26eb65b38fe1402272005c6bada4a5e` — trust the code at
> that SHA over any doc. `A/` is `kelta-auth/src/main/java/io/kelta/auth/`, `W/` is
> `kelta-worker/src/main/java/io/kelta/worker/`, `U/` is `kelta-ui/app/src/`.
> **Extended by** [p9/09](../p9/09-customer-identity.md): R29: the six policy keys also take the `org-node` scope; the policy a new password meets is the strictest of the tenant's and every live assignment's, and expiry takes the smallest non-zero maximum age.

## 1. Scope

Inventory row: `core.identity-data.password-policy`.

A tenant sets its password policy: length, the common-password and personal-data checks, which
character classes a password needs, how many earlier passwords may not come back, how old a
password may get, and the lockout threshold and duration. An admin unlocks a locked account. The
policy page is a seeded setup view.

Most of the mechanism exists. Spec p1/09a built the length, dictionary and personal-data rules and
the lockout counters as `identity.password.*` settings, spec p1/09b the password change and the
forced change at sign-in, and spec p2/17 the admin reset, the lock notice mail and the per-user lock
order. This slice adds:

- four settings (history depth, the history-refusal limit, maximum age, required character classes);
- the password history table in schema `identity`;
- the expiry check at sign-in;
- the admin unlock command, `POST I/account-unlocks`;
- the seeded policy page and the users' Unlock record action.

There is no `password_policy` table and no `/api/admin/password-policy` route (design call 1 of the
Phase 5 README). The cases are in the new suite `acceptance/auth/`
(`tests/password-policy.spec.ts`), tagged `forSlice('p5/04')`. No gate lists that suite before
slice p5/23.

**What production uses.** One tenant has a policy row: minimum length 10, at least one character
class required, history 5, threshold 5, maximum age 90 days. Eight requests in 30 days.

### Terms

| Term | Meaning |
|---|---|
| `I` | The tenant issuer, `<issuer base>/<slug>` (spec p1/09a). |
| policy keys | The settings of category `password-policy` (C2): the six of spec p1/09a and the four of this slice. |
| credential | A row of `identity.password_credential` (spec p1/09a). |
| history entry | A row of `identity.password_history` (C5): the hash of a password the user had before. |
| replace | Any write that gives an existing credential a new password hash. A rehash (spec p1/09a) is not a replace. |
| set | A replace, or the first password of a user (a claim link, `kn bootstrap`). |
| expired | A credential whose `password_set_at` plus `identity.password.max-age-days` days is not after `now()` (C8). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A tenant admin with `MANAGE_USERS` reads and changes the policy of their own tenant. A caller without it is refused. | `W/controller/PasswordPolicyController.java:26`, `:59-60`, `:76-77` |
| R2 | A tenant that never set a policy gets the defaults. | `PasswordPolicyController.java:35-52`, `:66-71`; `A/service/PasswordPolicyService.java:83-86` |
| R3 | A new password is checked against the minimum and maximum length, the common-password list and the user's own email and name, with today's messages. | `PasswordPolicyService.java:137-188` (spec p1/09a C32 changed the dictionary rule) |
| R4 | A policy can require an uppercase letter, a lowercase letter, a digit and a special character; each missing class is its own message. | `PasswordPolicyService.java:149-161` |
| R5 | A new password equal to one of the user's last `historyCount` passwords, the current one included, is refused with "Password was recently used". This holds for the self-service change, the forced change and the reset. | `PasswordPolicyService.java:225-245`; `A/controller/PasswordController.java:104`; `A/controller/ForcePasswordChangeController.java:160`; `A/service/PasswordResetService.java:192` |
| R6 | The history check compares the new password with every entry; it never stops at the first match. | `PasswordPolicyService.java:234-241` |
| R7 | Only the `historyCount` newest passwords are kept. | `PasswordPolicyService.java:247-259` |
| R8 | A policy may set a maximum password age in days, or none. A password older than it must be changed at sign-in. | `PasswordPolicyService.java:336-358`; `A/service/AuthenticationEventListener.java:47` |
| R9 | Lockout: the threshold of failed attempts locks the account for the duration (spec p1/09a R12, built). | `PasswordPolicyService.java:263-293` |
| R10 | An admin with `MANAGE_USERS` unlocks an account: the failure count goes to 0 and the lock ends. A user outside the admin's tenant answers `404`. The unlock is audited. | `PasswordPolicyController.java:100-125`; `PasswordPolicyService.java:321-334` |
| R11 | A policy change is recorded with what it was before. | `PasswordPolicyController.java:88-94` |
| R12 | An invalid policy is refused and nothing of it is stored. | kn-acceptance `identity/tests/password-policy.spec.ts › Password policy › a policy that leaves out fields is refused, not half-stored` |
| R13 | The setup UI has a password policy page with every field. | `U/pages/SecuritySettingsPage/PasswordPolicyPanel.tsx` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The policy is the `identity.password.*` settings, not a table and its own API | yes | Rule 1; Phase 5 README design call 1 |
| C2 | The policy keys get the category `password-policy` | admins: the page groups them | One page reads one category |
| C3 | Four new settings: history depth, history-refusal limit, maximum age, required character classes | yes | R4, R5, R8 |
| C4 | Today's minimum length 8 becomes spec p1/09a's floor 12 (default 15) | yes | Spec p1/09a C32, ASVS 5.0 L2 |
| C5 | Password history is a table in schema `identity`, written when a password is replaced | no | Phase 5 README design call 1: operational state stays in identity |
| C6 | The history check runs on every set, after the other rules | yes | R5, R6 |
| C7 | Expiry is decided at the sign-in itself, never stored | yes | Fixes a reference bug (below) |
| C8 | An expired password goes to 09b's forced change; direct login answers `credentials_expired` | yes | R8 |
| C9 | Character classes are Unicode classes | yes | R4 |
| C10 | The admin unlock is a JSON:API command on the issuer, `POST I/account-unlocks` | yes | Rule 2; spec p2/17's command shape |
| C11 | The unlock refuses a PAT | yes | A stolen PAT must not lift the brute-force limit |
| C12 | Users' detail page gets an Unlock record action | yes | R10 in the UI |
| C13 | The policy page is the seeded view `core.password-policy` | yes | Admin UI is metadata (Phase 2 design, spec p2/41) |
| C14 | Policy changes are setting history; the unlock is the audit entry `account.unlocked` | yes | Spec p2/11 → setting changes; R10, R11 |
| C15 | No lock listing API: the audit log's `account.locked` entries show who is locked | yes | One source; nothing to keep in sync |
| C16 | The password-policy observation of the internal contract gains two values (schema version 2) | no | Rule 9 |

### C1. The policy is settings

The policy is the `identity.password.*` settings of spec p1/04, owner `module:kn-identity`,
definitions in kn-identity's package. Each policy key has scopes P, T and N (platform, tier,
tenant), exposure `admin` and `writePermission` `MANAGE_USERS`, as spec p1/09a set for the
existing six. So:

- a platform admin sets the platform default and a tier's default;
- a tenant admin with `MANAGE_USERS` sets the tenant's value (R1);
- a key with no tenant value takes the tier's or the platform's (R2);
- the reads and writes are core's settings API, `GET /api/admin/settings/{key}` and
  `/api/admin/setting-values` (spec p2/40 → Settings);
- the values travel in the configuration tree, plan/apply and git (specs p2/20, p2/31, p2/37).

A refused value answers the settings API's error and stores nothing (R12). Each key is written on
its own, so no write is half-stored. The policy has no cross-key rule: `min-length` is at most 64
and `max-length` at least 64, so they never cross (spec p1/09a bounds).

### C2. The category

These keys get `category: "password-policy"`:

- spec p1/09a's `identity.password.min-length`, `max-length`, `dictionary-check`,
  `personal-data-check`, `lockout-threshold` and `lockout-duration-seconds`;
- this slice's four (C3).

Their category is `identity` today. `identity.password.argon2`, `hash-queue` and `hash-workers`
stay `identity`: they are platform-only (scope P, exposure `platform`) and not tenant policy.

### C3. The new settings

Owner `module:kn-identity`, category `password-policy`, scopes P T N, exposure `admin`,
`writePermission` `MANAGE_USERS`, `guard: true`, as the existing policy keys.

| Key | Type, bounds | Default | Read by |
|---|---|---|---|
| `identity.password.history-depth` | integer 1–24 | 3 (today's default) | every set (C6) |
| `identity.password.history-refusal-limit` | integer 3–20 | 5 | every set (C6): history refusals per credential per hour |
| `identity.password.max-age-days` | integer 0–3650; 0 means no maximum | 0 (today's `null`) | sign-in (C7) |
| `identity.password.required-character-classes` | array of unique strings, each `uppercase`, `lowercase`, `digit` or `symbol` | `[]` | every set (C9) |

- **Depth counts the current password**, as today (R5): with depth N the new password must differ
  from the current one and from the N − 1 before it. Depth 1 is spec p1/09b's rule alone ("new
  equals current is refused"); there is no depth 0, since that rule always holds (review finding
  12). 24 is the largest history a common directory policy keeps.
- **Labels** (the page shows them): "Password history", "Passwords a user may not reuse, the
  current one included."; "Maximum password age", "Days until a password must be changed; 0
  never."; "Required character classes", "Each new password needs one character of each class.";
  "History refusal limit", "Reused-password refusals per hour before changes wait."
- The descriptions of `max-age-days` and `required-character-classes` add "NIST SP 800-63B and
  OWASP ASVS advise against this." (Q1). `required-character-classes` adds "Letters without case,
  such as CJK, count toward neither uppercase nor lowercase." (C9).

### C4. The minimum length

Today a policy may set 8 or more. Spec p1/09a's bounds are 12–64, default 15. Production's one
policy has 10: that tenant gets at least 12 when it moves (Phase 7). No change here; recorded for
the parity report.

### C5. The history table

`identity.password_history`, tenant table in kn-identity's next migration:

| Column | Type |
|---|---|
| `id` | `uuid` (UUIDv7) primary key |
| `tenant_id` | `uuid NOT NULL` |
| `user_id` | `uuid NOT NULL` |
| `password_hash` | `text NOT NULL CHECK (password_hash <> '')`, read as `Secret<String>` (rule 5) |
| `replaced_at` | `timestamptz NOT NULL`: when it stopped being the current password |

- `FOREIGN KEY (tenant_id, user_id) REFERENCES platform_user (tenant_id, id) ON DELETE RESTRICT`,
  as `password_credential`; index `(tenant_id, user_id, replaced_at DESC)`; RLS on
  `app.current_tenant_id` like every identity tenant table (rule 4).
- **Write.** A replace, in its own `TenantTx` under the user lock (spec p2/17's lock order: the
  user lock before any row lock), inserts the hash being replaced, as stored (an `{argon2}` or a
  `{bcrypt}` hash), with `replaced_at = now()`. Then it deletes the user's entries beyond the
  newest `depth − 1` (all of them at depth 0 or 1). The insert, the prune and the credential write
  commit together, or none of them does.
- **The replaces:** spec p1/09b's self-service change and forced change, the expired change (C8),
  spec p2/17's `ADMIN_RESET` link, and spec p5/03's reset link when it lands. A claim link of
  purpose `FIRST_PASSWORD` and `kn bootstrap` set a first password: there is no hash to keep.
- A rehash (spec p1/09a) and a failure count are not replaces: they write no entry.
- `kn bootstrap --reset-admin-credential` removes the credential: in the same transaction it
  inserts the removed hash as an entry and keeps the others, so the next first password is checked
  against it too (C6; review finding 8).
- **A lower depth** applies at once: the check (C6) reads only the newest `depth − 1` entries.
  The surplus rows are also deleted at once (review finding 9): the settings `ConfigChanged`
  handler that sees a tenant's effective depth drop enqueues a prune of that tenant, which runs in
  one `TenantTx` of the tenant and deletes every user's entries beyond the newest `depth − 1`. A
  platform or tier change enqueues one per affected tenant. The handler itself only enqueues
  (rule 3 is about the registry; the prune is ordinary tenant work).
- **Retention.** A deactivated user keeps their entries (a reactivated user is still checked).
  Entries go only by a prune, or with the user row, which `ON DELETE RESTRICT` makes the same rule
  as the credential's.
- **Migration** (Phase 7, `kn-migrate-from-kelta`; review finding 10): today's
  `user_credential.password_changed_at` becomes `password_set_at` (a 90-day policy keeps its
  clock; no mass expiry or reset at cutover), and today's `password_history` rows become entries
  with their `created_at` as `replaced_at`. Recorded for the migration spec's inputs.
- No API reads the table. It is never in an export, a log or an audit entry.
- Spec p1/09a's equal-work rules do not apply to the history: it is read only after the user has
  proved a password (C6).

### C6. The history check

Every set checks the new password, in this order, within spec p1/09a's hashing pool and its
queue (`503` with `Retry-After: 1` when full). Each hash the check computes takes one queue unit:
a set that reads 23 entries asks for 25 units at once and answers `503` when they are not free
(review finding 2):

1. spec p1/09a's rules (length, dictionary, personal data) and C9's classes; any failure answers
   every failed rule's message, and the history is not read;
2. new equals current (spec p1/09b), when the user has a credential;
3. the newest `depth − 1` history entries.

- Step 3 verifies the new password against **every** entry it reads, whatever matched (R6). An
  `{argon2}` entry is verified with its own stored parameters when they are within
  `identity.password.argon2`'s schema bounds and no larger than the current value's; a `{bcrypt}`
  entry like spec p1/09a's verify, cost 4–14. Any other value, or parameters outside those bounds,
  never matches and is never computed (review finding 1).
- A match in step 2 or 3 answers what spec p1/09b answers for new equals current: detail
  "Password was recently used", pointer `/data/attributes/newPassword` on a JSON:API route, the
  same text on a form. It is the audit entry `password.change-failed` with `reason: policy` (spec
  p2/11) on the change routes.
- **No hashing under the user lock** (review finding 1). The set reads, in a short transaction
  under the user lock, the credential's hash and credential/reset epoch (spec p2/17) and the
  entries, then commits and releases the lock. It verifies outside any transaction, then takes the
  user lock again and commits the new credential only when the hash and the epoch are unchanged
  and no entry newer than those read exists (spec p1/09a's rehash guard, widened). A miss answers
  spec p1/09b's `409` `CONFLICT` "Your password changed meanwhile. Try again." and counts nothing.
- **A bound on history refusals** (review finding 2). A refusal by step 2 or 3 adds 1 to the
  credential's history-refusal count, a KV key `h.<tenantId>.<userId>` in `KN_IDENTITY_PENDING`
  with a one-hour TTL from its first refusal. At `identity.password.history-refusal-limit`, every
  further set of that credential answers `429` `TOO_MANY_ATTEMPTS` with `Retry-After` (the key's
  remaining TTL) before any hash, and a form re-renders "Too many attempts. Try again later.". The
  count does not touch lockout (`failed_attempts`), so it cannot lock a user out of sign-in. A
  successful set deletes the key. Without the bound, the holder of the current password, a link or
  a ticket could test old passwords, often reused elsewhere, without limit.
- The answer reveals only that the caller's own new password was used before.
- On a claim link of purpose `FIRST_PASSWORD` the user has no current password: step 2 is skipped,
  and step 3 reads what `--reset-admin-credential` kept (usually nothing).

### C7. Expiry is decided at sign-in

Today `checkPasswordExpiration` runs **after** a successful sign-in and sets
`force_change_on_login` (`AuthenticationEventListener.java:47`). The sign-in that found the
password expired still succeeds; only the next one is stopped. That is a reference bug.

In Kelta Next the sign-in decides it. After a correct password and every other check of spec
p1/09a (user `ACTIVE`, tenant routable, not locked), a credential that is **expired** is handled
like a flagged credential (C8). The expiry is computed from `password_set_at` and the setting at
that moment. It is never written:

- raising `max-age-days`, or setting it to 0, ends an expiry at once;
- lowering it expires passwords at once, at their next sign-in.

The setting is read from kn-identity's settings view, updated by `ConfigChanged` (rule 3), like
the lockout keys. Every set writes `password_set_at = now()` (already so for every write path).

Expiry acts at sign-in only, as today:

- refresh tokens, sessions and grants of an expired password keep working until they end;
- a PAT is not a password and never expires with it;
- a `SERVICE` principal has no password.

### C8. The expired change

- **Form sign-in** (`POST I/login`): as spec p1/09b's flagged credential. kn-identity stores a
  change ticket and answers `200` with the change form. Its `.alert-info` reads "Your password has
  expired. Choose a new one." instead of "You must change your password before continuing." The
  ticket records `reason: expired`.
- **`POST I/change-password`** with that ticket: spec p1/09b's steps, plus the classes (C9) and
  the history (C6). Success writes the credential, its history entry, revokes the user's grants and
  purges the user's sessions (reason `password-change`), then finishes the sign-in, as spec p1/09b
  does.
- **After every other factor** (review finding 5). The expired and the flagged change come after
  every factor the sign-in still needs. Today a password is the only one. When spec p5/05 adds
  MFA, its step runs before the change ticket is stored, so a password alone can neither rotate the
  password, end the real user's sessions nor finish a sign-in. Spec p5/05 inherits this as a rule
  (its dependencies name p5/04).
- **Direct login** (`POST I/auth/direct-login`): `403`
  `{"error":"credentials_expired","error_description":"Password must be changed before this account can authenticate"}`,
  the answer spec p1/09b gives a flagged credential. No tokens.
- **Not a failure.** Neither path counts toward lockout or resets the count.
- **Audit sequence** (review finding 14). The expired sign-in writes `password.expired` only: no
  `sign-in.succeeded`, no `sign-in.failed`. A completed change then writes `password.changed`
  (`forced: true`) and `sign-in.succeeded` (`forcedChange: true`), as spec p1/09b's flagged change
  does. Direct login writes `password.expired` only.
- A credential that is both flagged and expired shows the expired text.

### C9. Character classes

- `uppercase`: a character of Unicode general category `Lu`.
- `lowercase`: `Ll`.
- `digit`: `Nd`.
- `symbol`: any character that is not a letter (`L*`) or a number (`N*`), space and combining
  marks (`M*`) included.

The check reads the exact code points that are hashed: no normalization, as spec p1/09a's rules
(review finding 11). An NFD "é" is `e` (lowercase) plus a combining mark (symbol). A letter without
case (`Lo`, `Lm`, `Lt`) counts toward neither `uppercase` nor `lowercase`.

The reference used Java's `Character.isUpperCase` and similar, which match these on the BMP. Each
missing class is its own message, today's text (`PasswordPolicyService.java:149-161`):

| Class | Message |
|---|---|
| `uppercase` | "Password must contain at least one uppercase letter" |
| `lowercase` | "Password must contain at least one lowercase letter" |
| `digit` | "Password must contain at least one digit" |
| `symbol` | "Password must contain at least one special character" |

They join spec p1/09a's rule messages: one error object per failed rule on a JSON:API route, the
messages joined with "; " on a form. These texts, and C8's expired notice, are kn-identity's seeded
defaults as spec p1/09a's rule messages are. When spec p5/02 adds the per-tenant identity messages,
they become its rows with these texts as the seed (rule 1; review finding 13).

### C10. The admin unlock

`POST I/account-unlocks`, a JSON:API route of kn-identity's public table (spec p2/40 D1; it joins
`JSON_API_PATHS`), with its `OPTIONS` preflight like `admin-password-resets`. The edge routes it
like spec p2/17's commands (kn-identity's `routes.json` in kn-protocol), with the route tag
`credential-issuance` (C11).

Request: `{"data":{"type":"account-unlocks","attributes":{"userId":"<uuid>"}}}`, with the optional
`tenantId` of spec p2/17's commands. No other attribute is accepted.

Authorization is spec p2/17 R1's, word for word:

- a tenant manager needs current `MANAGE_USERS` for the target tenant;
- a cross-tenant unlock, and an unlock of an effective platform-admin grant holder, need an
  effective platform admin;
- the caller is a user's access token from the code flow (C11).

| Case | Answer |
|---|---|
| No caller | `401` `UNAUTHORIZED` |
| Anything but a user's code-flow access token: a PAT, a service principal's token, a delegated token (an `act` claim, spec p5/01) | `403` `FORBIDDEN`, before the target is looked up |
| No `MANAGE_USERS`, or another tenant named without platform admin | `403` `FORBIDDEN`, before the target is looked up |
| A target that is a platform-admin grant holder, by a tenant manager | `403` `FORBIDDEN` |
| Wrong `data.type` | `409` `TYPE_CONFLICT` (spec p2/40) |
| A missing or malformed `userId`, or another attribute | `400` `INVALID_PAYLOAD`, pointer to it |
| No such user in the target tenant (a user of another tenant included) | `404` `NOT_FOUND` |
| A `SERVICE` user | `400` `INVALID_PAYLOAD`, pointer `/data/attributes/userId` |
| A user with no credential | `409` `CREDENTIAL_MISSING` (spec p2/17's code) |
| Core unreachable or over `identity.core-call.timeout-ms` | `503` |
| Success | `201`, below |

Success, in one `TenantTx` of the target tenant, under the user lock:

1. read the credential;
2. `wasLocked` = `locked_until > now()`;
3. only when `wasLocked`: set `failed_attempts = 0`, `locked_until = NULL`, and stage the
   linkless notice `user.account_unlocked(firstName?, unlockedAt)` through spec p2/17's delivery
   intent, as `user.account_locked` is (purpose `ACCOUNT_UNLOCKED`; a seeded `message-templates`
   row);
4. write the audit entry `account.unlocked`;
5. commit.

The answer is `201` with
`{"data":{"type":"account-unlocks","id":"<uuidv7>","attributes":{"userId":"…","wasLocked":true|false,"unlockedAt":"<RFC 3339>"}}}`,
`Cache-Control: no-store`, no `Location` (it has no read URL, like `password-changes`, spec p2/40
A22).

- An unlock of a user who is not locked succeeds with `wasLocked: false` and **changes nothing**
  (review finding 3): it does not zero a running count, so an admin session, even a stolen one,
  cannot keep a guessing run below the threshold. An unlock lifts only a lock that the threshold's
  failures set, so each unlock buys an attacker at most one threshold of guesses, and each one is
  an audit entry and a mail to the user. No separate per-target unlock limit is added.
- The status of the user (`ACTIVE` or not) does not matter: the lock is only the credential's.
- It does not touch `force_change`, `password_set_at`, sessions, grants or links. An expired
  password stays expired.
- The user is told by mail (step 3). Today's sends no mail; the notice is new, so a user locked
  out by a guessing run learns that an admin lifted the lock.
- `kn-identity` keeps the command id only in the answer and the audit entry; nothing reads it back.

### C11. Unlock refuses a PAT

Lockout caps guessing at 60 attempts an hour per account (spec p1/09a bounds). An unlock lifts the
cap. A leaked token that could unlock could keep a guessing run going. So:

- The unlock carries the `credential-issuance` route tag. Spec p2/01's Cedar rule
  `pat-no-credential-issuance` refuses a PAT at core for it.
- **kn-identity checks an allowlist itself** (review finding 4), on this command and on spec p2/17's
  two: the bearer is an access token of the tenant issued by the code flow to a user (`sub` a user,
  `amr` the sign-in's methods, no `act` claim), and nothing else. A PAT, a service principal's
  `client_credentials` or principal-grant token and a delegated token (spec p5/01) are refused,
  as is any token kind added later, without a rule naming it. Spec p2/01's denylist stays as defence
  in depth.
- The tag's meaning widens from "creates a credential" to "creates a credential or lifts a lock on
  one" (spec p2/01 Terms, updated with the build).

### C12. The Unlock record action

kn-core's system metadata gets the component `core.users.unlock`: `placements: ["record-action"]`,
`authorPermission: "MANAGE_USERS"`, `bundle: "setup"`, `category: "actions"`, no props, as
`core.users.reset-password`. Its dialog:

- states the effect: "Clears the failed sign-in count and ends a lockout. The user's password is
  not changed.";
- one confirm button, disabled while pending;
- the outcome as a live status: "Unlocked." when `wasLocked`, "The account was not locked. Nothing
  was changed." otherwise (C10: a running count stays); a refusal shows the error's detail.

The seeded view `core.users.detail` adds `core.users.unlock` to its `actions`, after
`core.users.reset-password`. The `ui-messages` rows carry the texts (spec p2/41), and kn-shell's
setup bundle builds the dialog.

### C13. The policy page

kn-core's system metadata gets:

- the view `core.password-policy`, "Password policy", "Password rules, history, expiry and
  lockout.", area `setup`, one node: `kn.settings` with `props: {"category": "password-policy"}`;
- the route `core.password-policy`, path `/password-policy`, target the view, title "Password
  policy", icon `key`, `setupCategory: "administration"`, `sortOrder` after `core.users`, area and
  chrome `setup`, `permissions: ["VIEW_SETUP"]`.

`kn.settings` already shows each key's effective value and source and edits the tenant's value by
its schema (spec p2/19). Writes still need `MANAGE_USERS` on the server. The page needs no new
component, so an admin can rearrange it in the view builder (spec p2/35). A tenant without
`MANAGE_USERS` sees the values and no edit control (the settings API's own answer).

### C14. Records and audit

- **Policy changes** are setting values: the settings service keeps their history with the value
  before (spec p1/04), and spec p2/11 records no audit entry for a setting change. R11 is met by
  that history.
- **Two new audit entries**, rows of core's `event-types` catalog (`producers: ["kn-identity"]`,
  `since: "p5/04"`), enqueued in the transaction that commits the change:

| `name` | Category | Severity | Actor | `user` | `target` | `details` | Emitted |
|---|---|---|---|---|---|---|---|
| `account.unlocked` | `sign-in` | info | `user` or `platform-admin` | the account | — | `wasLocked` (bool) | an unlock commits (C10) |
| `password.expired` | `sign-in` | info | `anonymous` | the account | `oauth-client` | `passwordSetAt` (RFC 3339) | a correct password of an expired credential (C8) |

`account.unlocked` is `triggerable` with `readPermission: "MANAGE_USERS"`, like `account.locked`,
so a flow can react to it (spec p3/09).

### C15. Finding a locked account

There is no "locked accounts" list. An admin finds locks in the audit log: `account.locked`
entries carry `lockedUntil` (spec p2/11), and the security audit view filters by name. The user
who is locked gets the lock mail (spec p2/17 R9). An admin who unlocks blindly gets `wasLocked`
back. A second source of lock state would have to stay in step with the credential row; the audit
log already is.

### C16. The internal contract

kn-protocol `schemas/internal/identity-security.v1.schema.json` → `passwordPolicyObservation`
(the lease kn-identity takes from core before hashing a new password, spec p2/17 annex) gains
`identity.password.history-depth`, `identity.password.history-refusal-limit` and
`identity.password.required-character-classes` in `values` and `sources`, as `schemaVersion` 2.

The split topology upgrades its services one at a time (review finding 7), so:

- `passwordPolicyRequest` gains `schemaVersion` (absent = 1). Core answers the version asked for,
  1 or 2; a new core keeps answering 1 to an old kn-identity.
- kn-core ships first. A new kn-identity asks for 2. An old core refuses the unknown member, and
  kn-identity then fails closed (`503`) for that set only, never with default values.
- Version 1 is dropped two releases later, in its own reviewed PR.

`identity.password.max-age-days` is read at sign-in from kn-identity's settings view (C7), not from
this lease.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `GET` and `PUT /api/admin/password-policy` | Replaced by the settings API (C1) | 8 requests in 30 days |
| `POST /api/admin/password-policy/users/{userId}/unlock` | Replaced by `POST I/account-unlocks` (C10) | — |
| Table `password_policy` | Settings (C1) | 1 row |
| `password_policy.mfa_required` | Spec p5/02's per-profile MFA rule in `auth-methods` | `PasswordPolicyService.java:121-128` |
| The rule "minimum length at least 8" | Spec p1/09a's bounds 12–64 (C4) | `PasswordPolicyController.java:79-83` |
| The dictionary substring rule | Dropped by spec p1/09a C32 (it blocked passphrases) | `PasswordPolicyService.java:163-176` |
| `lockoutDurationMinutes` | Spec p1/09a's `lockout-duration-seconds` | — |
| The lock mail's `actionUrl` to `/forgot-password` | Spec p5/03 owns forgot password; spec p2/17's notice has no link | `PasswordPolicyService.java:303-313` |
| Expiry writing `force_change_on_login` | Decided at sign-in (C7) | `PasswordPolicyService.java:351-356` |
| `status-row:password-policies` | Status rows are retired documentation | — |

The reference bug fixed here (C7, the sign-in that finds a password expired still succeeds) is a
behavior change for the parity report.

## 5. Open questions

**Decided (Craig, 2026-11-14: "i will accept your recommendations").** Q1 as recommended: both are
built, off by default, with the page's warning; `docs/asvs.json` records that ASVS L2 holds at the
platform defaults and a tenant that turns either on departs by its own choice.

**Q1. Keep character-class rules and password expiry?** Production's one policy uses both: at least
one class required and a 90-day maximum age. NIST SP 800-63B-4 says a verifier shall not impose
composition rules or periodic changes. OWASP ASVS 5.0 says the same, at level 1 (6.2.5 and 6.2.10).
Spec p1/09a chose its bounds so that "no allowed value fails ASVS 5.0 L2", and Phase 7's external
review checks ASVS L2. Some compliance regimes still ask for both (PCI DSS 4.0 8.3.6 and 8.3.9,
when a password is the only factor).

*Recommendation:* build both, off by default (C3), with the page's description warning against them.
`docs/asvs.json` then says ASVS L2 holds at the platform defaults, and a tenant that turns either on
departs from 6.2.5 or 6.2.10 by its own choice. A platform admin can see who did in the settings
values. The alternative is to drop both and their settings (C3's last two rows, C7–C9). Then that
tenant moves with a longer minimum, the dictionary check and history, which is stronger, but it
cannot meet a regime that asks for classes or expiry.

## 6. Test map

One case is not black-box: the reuse refusal of spec p2/17's mailed `ADMIN_RESET` link needs the
link out of Mailpit, so it is the internal `the_admin_reset_link_refuses_a_history_password`; the
black-box forced-change case covers the same check on the flagged sign-in.

### Black-box (`acceptance/auth/tests/password-policy.spec.ts`, `forSlice('p5/04')`)

| Rule | Test |
|---|---|
| R1, R2, C1, C3 | `› the new policy settings have their defaults and take a tenant value` |
| R12, C1 | `› a value out of bounds is refused and the stored value stays` |
| R1 | `› a member without MANAGE_USERS cannot change the policy` |
| R5, C5, C6 | `› a password change refuses a password from the history` |
| R7, C3 (depth counts the current) | `› the history depth counts the current password` |
| R5, C6, C8 | `› the forced change refuses a password from the history` |
| R4, C9 | `› a password without a required class is refused, one message per class` |
| C7 (smoke only: R8, C7 and C8 are proved by the internal `password::expiry` tests, since no stack moves its clock) | `› a password younger than the maximum age signs in` |
| R9, R10, C10, C14 | `› an admin unlock lets a locked user sign in again` |
| C10 | `› unlocking a user who is not locked answers wasLocked false` |
| R10, C10 | `› an unlock of an unknown user or another tenant's user answers 404` |
| R1, C10 | `› an unlock without a caller is 401, and without MANAGE_USERS 403` |
| C11 | `› a PAT cannot unlock` |
| C10 | `› an unlock of a user with no credential answers 409` |
| C10 | `› an unlock with the wrong type answers 409 and an extra attribute 400` |
| C10 | `› a platform admin unlocks a user of another tenant with tenantId` |
| R13, C2, C12, C13 | `› the policy page and the unlock action are seeded` |

### Internal (kn-identity unless named)

| Rule | Test |
|---|---|
| C5 | `password::history::it::a_replace_writes_the_old_hash_and_prunes_to_depth` |
| C5 | `password::history::it::a_rehash_and_a_failure_write_no_entry` |
| C5 | `password::history::it::a_failed_commit_leaves_neither_entry_nor_credential` |
| C5 | `password::history::it::every_replace_path_writes_an_entry` (change, forced, expired, `ADMIN_RESET`) |
| C5 | `password::history::it::reset_admin_credential_keeps_the_history` (and inserts the removed hash) |
| C5 | `password::history::it::rls_hides_another_tenants_entries` |
| C5, rule 5 | `password::history::tests::the_hash_is_a_secret` (no `Serialize`, no `Debug` of the value) |
| R6, C6 | `password::history::tests::every_entry_is_verified_whatever_matched` (counting verifier) |
| C6 | `password::history::tests::argon2_and_bcrypt_entries_both_match` |
| C6 | `password::history::tests::a_lower_depth_applies_before_the_prune` |
| C6 | `password::history::tests::rule_failures_read_no_history` |
| C6 | `password::history::it::the_check_uses_the_hashing_queue` (one unit per hash; too few free → `503`), `password::history::tests::too_few_queue_units_compute_nothing` |
| C6 | `password::history::tests::out_of_bounds_parameters_never_compute` |
| C6 | `password::history::it::no_hash_runs_under_the_user_lock` (a sign-in failure of the same user commits while a set verifies) |
| C6 | `password::history::it::a_concurrent_replace_during_verification_answers_conflict` |
| C6 | `password::history::it::history_refusals_answer_429_at_the_limit_and_never_lock` |
| C6 | `password::history::it::the_admin_reset_link_refuses_a_history_password` (spec p2/17's link, not only its forced change) |
| C5 | `password::history::it::a_lowered_depth_prunes_the_tenant` |
| C7 | `password::expiry::it::an_expired_password_goes_to_the_change_form` (`password_set_at` moved back in the test database) |
| C7 | `password::expiry::it::raising_the_maximum_ends_an_expiry_at_once` |
| C7 | `password::expiry::it::zero_never_expires` |
| C7 | `password::expiry::tests::the_check_runs_after_every_other_sign_in_check` (a locked, expired user gets the lock failure) |
| C8 | `password::expiry::it::direct_login_answers_credentials_expired_and_counts_nothing` |
| C8 | `password::expiry::it::the_expired_change_finishes_the_sign_in` |
| C8, C14 | `audit::it::an_expired_sign_in_records_password_expired` (and the change's `password.changed`, `sign-in.succeeded`; no other entry) |
| C9 | `password::policy::tests::character_classes_follow_unicode_categories` (`É`, `ß`, `٣`, space, emoji) |
| C9 | `password::policy::tests::each_missing_class_is_one_message` |
| C10 | `unlock::it::unlock_zeroes_the_count_and_the_lock_under_the_user_lock` |
| C10 | `unlock::it::unlocking_a_running_count_changes_nothing` |
| C10 | `delivery::it::an_unlock_stages_the_account_unlocked_notice_once` |
| C10 | `unlock::it::unlock_touches_no_flag_session_grant_or_link` |
| C10 | `unlock::it::unlock_of_a_service_user_is_refused` |
| C10 | `unlock::it::a_tenant_manager_cannot_unlock_a_platform_admin` |
| C10 | `unlock::it::a_concurrent_failure_and_unlock_serialize` |
| C10, C14 | `audit::it::an_unlock_records_account_unlocked` |
| C11 | `commands::tests::only_a_users_code_flow_token_runs_a_command` (PAT, service, principal-grant, delegated `act`, ID token; every command) |
| C10 | `routes::tests::route_table` (snapshot gains `/{slug}/account-unlocks`) |
| C16 | `core_client::security::tests::password_policy_v2_reads_depth_and_classes`, `::an_old_core_fails_closed_never_defaults` |
| C16 | kn-core: `authz_it::identity_security::password_policy_observation_answers_the_asked_version` |
| C2, C3 | kn-core: `tests::identity_package_policy_keys_are_category_password_policy` |
| C12, C13 | kn-core: the seeded-rows snapshot (`core.password-policy` view and route, `core.users.unlock`, `core.users.detail` actions) |
| C12 | kn-shell: `mfe/setup/src/core/unlock.test.tsx` (confirm, pending, both outcomes, refusal) |
| C14 | kn-core: `core_catalogs::event_types::tests::package_records_match_protocol_catalog` (two new rows) |

## 7. Contracts touched

- kn-protocol `modules/kn-identity/package/platform/setting-definitions.json`: four new keys (C3);
  category `password-policy` on six (C2).
- kn-protocol `openapi/identity/admin.yaml`: `POST /{slug}/account-unlocks`, its `OPTIONS`, and the
  `account-unlocks` resource schema `schemas/identity/account-unlock.v1.schema.json` (C10).
- kn-protocol `modules/kn-identity/package/routes.json`: the route, tag `credential-issuance` (C11).
- kn-protocol `schemas/internal/identity-security.v1.schema.json` and
  `openapi/internal/identity-security.yaml`: `passwordPolicyObservation` version 2 (C16).
- kn-core `metadata/system/records/event-types.json`: `account.unlocked`, `password.expired` (C14).
- kn-identity migration: `identity.password_history`, and `ACCOUNT_UNLOCKED` in the delivery
  intent's purposes; kn-core's seeded `message-templates` row `user.account_unlocked` (C10).
- kn-core `metadata/system/records/`: `components.json` (`core.users.unlock`), `ui-views.json`
  (`core.password-policy`, `core.users.detail`), `ui-routes.json`, `ui-messages.json` (C12, C13).
  The shell's `catalog/components.json` copy follows (`distribution.py check`).

## 8. Docs to update

- kn-identity `CLAUDE.md` and `docs/passwords.md`: history, expiry, classes, unlock; the
  `account-unlocks` route.
- kn-identity `docs/asvs.json`: the requirements this slice covers, from `planned` to tests; the
  Q1 note on composition and rotation.
- kn-dev `specs/p2/01-pats.md` Terms: the `credential-issuance` tag's widened meaning (C11).
- kn-dev `specs/p2/11-security-audit-log.md`: the two new audit entries.
- `inventory/features.yaml`: `core.identity-data.password-policy` notes the spec; it turns green
  when the slice is built and its cases pass.
- `acceptance/auth/README.md`: the inventory table (done in this PR).
- This status line, and the row in `specs/p5/README.md`.

## 9. Reviewer bot dispositions

The reviewer bot reviewed 768027b (kn-dev#567). Every finding is accepted; one in part.

| # | Finding | Answer |
|---|---|---|
| 1 | Hashing under the user lock | C6: read, release, verify, re-lock and commit under a hash/epoch guard; out-of-bounds parameters never compute |
| 2 | Amplification, old-password oracle | C6: one queue unit per hash; `identity.password.history-refusal-limit` → `429`, never lockout |
| 3 | Unlock zeroes a running count | C10: a not-locked unlock changes nothing; the user gets an unlock mail. **In part:** no per-target unlock limit, since each unlock now buys at most one threshold and is audited and mailed |
| 4 | Denylist lets delegated tokens through | C11: kn-identity's allowlist for every command (code-flow user token, no `act`) |
| 5 | Expired change bypasses a later MFA | C8: the change follows every factor; p5/05 inherits it |
| 6 | Member case cannot pass | Test writes directly and asserts `403` |
| 7 | v2-only breaks rolling upgrades | C16: the caller asks for a version; core first; fail closed, never defaults |
| 8 | Removed hash not kept | C5 |
| 9 | Lowered depth keeps hashes | C5: prune enqueued on the change; retention stated |
| 10 | Migration undefined | C5: `password_changed_at` → `password_set_at`, history rows imported |
| 11 | Normalization, `M*`, `Lo` | C9, and the setting's description |
| 12 | Depth 0 ≡ 1 | C3: bounds 1–24 |
| 13 | Hard-coded English | C9: seeded defaults now, p5/02's message rows later |
| 14 | Audit sequence | C8 |
| 15 | Loose bounds assertions | Test asserts `400`, adds `max-age-days = -1` |
| 16 | Age case proves nothing | §6 relabels it a smoke test; the internal expiry tests carry R8, C7, C8 |
| 17 | Audit actor unchecked | Test asserts the `actor` relationship is the admin |
| 18 | Helper restore, sleep, tenant leak | Helpers restore earlier values and poll the effective value before the settle wait; the 404 case uses the platform admin's own user, no new tenant |
| 19 | Coverage gaps | Black-box: `TYPE_CONFLICT`, extra attribute, cross-tenant unlock; internal: the `ADMIN_RESET` link refusal and the delegated token (§6) |
