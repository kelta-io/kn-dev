# MFA: TOTP, recovery codes and the admin reset

Spec: [`specs/p5/05-mfa.md`](../../../specs/p5/05-mfa.md). Code: `src/mfa.rs` and `src/mfa/`.
kn-identity owns the factor, the step and the admin resource. Core owns the rule (each
`auth-methods` row's `mfa`), the `MFA_RESET` action and the seeded pages.

| Module | Owns |
|---|---|
| `mfa` | `decide` (the step after a method succeeded), `SecondFactorDone` (the type guard) |
| `mfa::rule` | the rule's branches: `never`, `always`, `profiles`, and a federated method's `acceptAmr` |
| `mfa::flow` | the pages and `POST I/mfa/{challenge,recovery,enrol,continue,cancel}`, the completion |
| `mfa::ticket` | the MFA ticket in `KN_IDENTITY_TICKETS`, key `m.<sha256(ticket)>` |
| `mfa::totp`, `mfa::recovery`, `mfa::qr` | RFC 6238 codes, recovery codes, the inline SVG QR code |
| `mfa::seal` | `SeedKeys`: the seed's AES-GCM sealing under the field-key ring |
| `mfa::store` | the SQL over `identity.mfa_factor` and `identity.mfa_recovery_code` |
| `mfa::api` | `GET I/mfa-factors` and `DELETE I/mfa-factors/{id}` (JSON:API) |
| `mfa::ops` | the runners' work: `rewrap_tenant` and `operator_reset` |
| `mfa::it` | the integration tests (`it::federation::mfa` holds the federated ones) |

## The step

A sign-in method that succeeds does not start a session by itself. `mfa::decide` reads the
method's rule, the user's profile and whether the user has a factor, and answers one of three
steps:

- **nothing**: it hands back a `SecondFactorDone`, and the sign-in goes on as before.
- **challenge**: the user is enrolled. An enrolled user is always challenged, whatever the rule
  says and whatever the IdP's `amr`.
- **enrol**: the rule asks for MFA and the user has no factor.

**A node's requirement (kn-dev spec p9/09 R27).** `mfa::rule::Target` carries the profile and
whether the assignment's node requires a factor (`signInPolicy.mfaRequired`, combined `any` by
core along the node's path, so a child's `false` never loosens a parent's `true`). A node that
requires one makes the step due whatever the method's rule says; an `oidc` method's `acceptAmr`
satisfies it as it satisfies the rule. The target is the assignment the grant will be bound to
(`assignments::target_of`); a choice outside the live assignments fails closed. Paths without a
page for the step refuse: direct login answers `401 mfa_required`, a headless link-code is not
minted and its redemption is `invalid_grant` (the code left open), and the picker's step-up and
a switch (`insufficient_user_authentication`) judge the target node too.

The magic-link landing (`magic_link.rs`) also calls `decide`. Since a `magic-link` row serves
only `never`, only an enrolled user has a step there, and the landing fails closed: the refusal
page, no session, the link left open, `sign-in.failed` `mfa-required`.

`signin::start_session` and `start_session_with` take a `SecondFactorDone`. Only `decide` (with
the step nothing) and the completion in `mfa::flow` build one, so a new sign-in path cannot skip
the step and still compile.

The password form's step commits only the credential epoch's first row
(`delivery::store::credential_epoch`). The completion checks that epoch, so it must exist.
Nothing else is written until the completion.

Order: the factor comes before a forced or expired password change (C6 → Order). The ticket's
`then_change` carries the change, which follows the completion. Direct login answers
`mfa_required` whenever the step is not nothing, and that wins over `credentials_expired`.

## The ticket

The ticket is 32 random bytes, sent as base64url in the pages' hidden field `mfa_request`. Only
its SHA-256 names the KV key, and its TTL is `identity.authorize.pending-ttl-seconds`. The ticket
holds:

- the pending authorization request;
- the binding (the SHA-256 of the browser's cookie);
- the credential epoch;
- an enrolment's sealed seed (AAD `tenant ‖ user ‖ ticket hash`);
- a federated sign-in's identity and its link.

Each post takes the ticket once (KV delete with its revision). The completion re-reads the
sign-in data, the method, the epoch, the factor and the federated link. Any change meanwhile
**restarts** the sign-in: the browser is sent back to the authorize request, and nothing is
issued.

## Storage

Migration `0013_mfa.sql` also adds `identity.grant.amr`, the second factor each grant was issued
after.

| Table (migration `0013_mfa.sql`) | Holds |
|---|---|
| `identity.mfa_factor` | one TOTP factor per user: `seed_sealed` (nonce ‖ ciphertext ‖ tag), `key_id`, `last_step`, `failed_attempts`, `lock_count`, `locked_until`, `lock_notice_at`, `last_used_at` |
| `identity.mfa_recovery_code` | each code as an HMAC-SHA-256 under `KN_IDENTITY_HASH_KEY` of its normalized form; a spent code keeps its row with `used_at` set |

The seed's AAD is `factor_aad(tenant, user, factor)`. A row copied to another user or factor does
not open. Seeds, codes and the ticket's sealed seed are `Secret<T>` (`.claude/docs/secrets.md`).

Locks work as follows:

- At `identity.mfa.max-failures` wrong codes, the factor locks for
  `lock-seconds × 2^(lock_count − 1)`, capped at `lock-max-seconds`.
- A success resets the count. A lock that ran out counts from one again.
- A lock flags the password `force_change`.
- A lock mails `user.mfa_locked` at most once per `lock-notice-interval-seconds`.

## Key rotation and rewrap

Seeds ride core's field-key ring: `KELTA_ENCRYPTION_KEY` (current) and
`KELTA_ENCRYPTION_KEY_PREVIOUS` (retired keys, comma-separated). A seed sealed under a previous
key is rewrapped in two ways:

- lazily, in the transaction of a successful challenge;
- on demand, with `kn identity-mfa-rewrap`.

The runner prints `rewrapped= current= unreadable=` and exits `1` when a seed is unreadable.
Retire a previous key only after the runner reports `rewrapped=0 unreadable=0` (kn-core
`docs/runbooks/field-keys.md`).

A seed that opens under no key leaves its factor usable only by recovery code. Each such seed
logs `ERROR` `mfa.seed_unreadable` with the tenant and factor ids, at most once per factor per
hour.

## Admin reset and break-glass

`DELETE I/mfa-factors/{id}` runs in one `TenantTx` under the user lock:

- It needs `MANAGE_USERS`, core's `MFA_RESET` admission and a session no older than
  `identity.mfa.reset-max-auth-age-seconds`. A stale session answers `REAUTHENTICATION_REQUIRED`
  with `meta.maxAuthAge`.
- A grant holder's factor needs a platform admin.
- The admission judges the credential's binding (kn-dev spec p9/07 R24, R25): below the root,
  `MANAGE_USERS` on the bound profile (else `403`) and a user the node admin owns; another
  user's factor or an unknown id is `404`. `GET I/mfa-factors` with another user's
  `filter[user]` asks the same admission, and a refusal lists nothing (`200`).
- The route is tagged `credential-issuance`, so the edge checks `cjti`.
- It deletes the factor and its codes, then revokes the user's grants and sessions (reason
  `mfa-reset`).
- It fails any open MFA ticket, stages `user.mfa_reset`, and writes `mfa.reset`.

When a tenant's only admin has lost the factor, an operator runs
`kn identity-mfa-reset --tenant <slug> --user <id>` with kn-identity's serve environment
(`KN_CORE_URL` included). The runner does the same transaction, writes the actor as `operator`,
and prints the sessions it ended.

## Runbook query

Which users of a tenant are locked now (run in a `TenantTx` of that tenant):

```sql
SELECT user_id, lock_count, locked_until
FROM identity.mfa_factor
WHERE locked_until > now()
ORDER BY locked_until DESC;
```

## Tokens

The ID token's `amr` gains these values after the step:

| Second factor | `amr` |
|---|---|
| TOTP, or a completed enrolment | `otp`, `mfa` |
| recovery code | `mfa` |
| the IdP's accepted `amr` | the IdP's values, then `mfa` |

The access token's `amr` is unchanged (C18), because Cedar policies read it.
