# Passwords

## Stored schemes (`password::verify`)

- `{argon2}` + an argon2id PHC string: what Kelta Next writes (`identity.password.argon2`
  parameters). Spring's `Argon2PasswordEncoder` reads it.
- `{bcrypt}$2a|b|y$…` and bare `$2a|b|y$…`: today's hashes, verified and rehashed to argon2id
  at the next successful sign-in. The rehash is a compare-and-set on the old hash, so it never
  overwrites a password changed meanwhile.
- Anything else never matches.

## Equal work, equal timing

Every sign-in check (`Hasher::check`) does one argon2id and one bcrypt verification, whatever
the outcome: unknown login, no credential, locked credential, wrong password. A failure then
waits until `identity.sign-in.min-failure-ms` plus 0–50 ms of jitter after the request started.
`it::failure_timing_is_equal` runs 200 attempts of each kind concurrently and checks that the
p99 work stays under the floor and the trimmed means agree within 10 ms; it runs alone
(`.config/nextest.toml`). The hashing crates build at `opt-level = 3` in dev and test profiles
so debug builds stay under the floor.

The hashing pool has half the CPUs as workers; `identity.password.hash-queue` bounds the
waiting requests (a full queue answers `503`).

## Lockout

`identity.password.lockout-threshold` consecutive failures lock the credential for
`identity.password.lockout-duration-seconds`. Failures are counted under the user lock, so
concurrent failures all count. A locked attempt is not counted and does the same work. A
success resets the count; an expired lock starts fresh.

## New-password rules (`password::policy`)

Length (`identity.password.min-length`, default 15; `max-length` 128), the common-password list
(`identity.password.dictionary-check`: a whole-value match ignoring case), and personal data
(`identity.password.personal-data-check`: no 3-character segment of the email's local part or
the display name). Today's messages are kept.

`data/common-passwords.txt` is data of the package (not a setting). Its header names its
sources: the NCSC's top 100,000 of the Pwned Passwords corpus (via SecLists). Replace it only
with a list of the same kind and update the header.

`kn bootstrap`'s password is stored with `force_change = true`; 09b enforces the change at the
first sign-in.

No password expires: a password stays valid until the user changes it or it is reset (ASVS 5.0
V6.2.10). The forced change above applies only to the bootstrap password, a first-use secret.
