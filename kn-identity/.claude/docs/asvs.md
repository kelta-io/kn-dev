# OWASP ASVS (spec Q15)

kn-identity is checked against OWASP ASVS 4.0.3 level 2 for chapters V2 (authentication),
V3 (session management) and V51 (OAuth/OIDC, from ASVS 5). Each requirement maps to the spec
rule and the test that holds it.

| Area | Requirement | Where |
|---|---|---|
| V2.1 | password length ≥ 15 (configurable), ≤ 128, no truncation, common-password check | `password::policy`, `policy::tests` |
| V2.2 | lockout with a threshold, no account enumeration (equal body and timing) | `it::concurrent_failures_all_count`, `it::unknown_and_no_credential_logins_fail_alike`, `it::failure_timing_is_equal` |
| V2.4 | argon2id storage, salted; legacy bcrypt rehashed | `password::verify`, `it::bcrypt_is_rehashed_and_rehash_does_not_overwrite_a_changed_hash` |
| V2.5 | first-credential links: 256-bit, single use, expiring, revoked on change | `claim`, `it::claim_link_*`, `it::inval_event_revokes_older_links_only` |
| V3.4 | session cookie `__Host-`, `Secure`, `HttpOnly`, `SameSite` | `session` tests |
| V3.3 | session ends when the user's status changes | `it::session_older_than_status_change_gets_no_code` |
| V51 | PKCE S256, exact redirect rules, single-use codes, code reuse revokes the grant | `oidc::authorize` tests, `it::code_reuse_revokes_the_grant`, `it::concurrent_redemptions_one_wins_then_both_end` |
| V8 | no secret in logs | `it::full_flow_and_no_secret_reaches_tracing` |

The machine-readable map (`docs/asvs.json`) and the `asvs-map` check that every listed test
exists are a follow-up of the 09a build (spec §8, finding 10).
