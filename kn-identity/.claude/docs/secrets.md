# Secrets

Each value below is a `Secret<T>` (no `Serialize`, no `Debug` of the value) from parsing to last
use, and reaches no log line, trace attribute, metric label, error, snapshot, commit or PR.

- **Stored**: password hashes; claim-token hashes; client-secret hashes (HMAC-SHA-256); the code
  hash `identity.grant.code_hash`; the `JWK_SET` private key's DER; `KN_IDENTITY_HASH_KEY`;
  `KN_INTERNAL_TOKEN`; `KELTA_BOOTSTRAP_ADMIN_PASSWORD` (public on the dev stack alone, where it
  signs in only at the stack's own loopback address: kn-dev spec ops/dev-quickstart C1, C2,
  `passwords.md` → The password of a local stack).
- **In transit**: the submitted password (sign-in, claim, direct login); the session cookie's
  value and the anonymous id; the `auth_request` id; the authorization code; the
  `code_verifier`; a client secret in a request; the claim token (the mint's `url`, the claim
  form's field and post); the issued access and ID tokens; `id_token_hint`; (spec p1/09b)
  `currentPassword`, `newPassword` and `confirmPassword` of both password changes, the change
  ticket (`change_request`), the bearer token of `POST I/auth/password/change`, the refresh
  cookie's value, and (P4) the sign-out ticket (`logout_request`). (spec p5/05 C16) The TOTP seed (sealed
  in `identity.mfa_factor` and in the MFA ticket, open only while a code is checked or the
  enrolment page is rendered), the submitted TOTP and recovery codes, the recovery codes shown
  once, and the MFA ticket (`mfa_request`). (spec p5/09 C5) The consent request id (`request`):
  stored only as the key `c.<sha256(id)>` in `KN_IDENTITY_PENDING`, bound to the session cookie
  value, carried in `I/consent`'s query (the edge records no query, kn-identity's request logs
  record the path only) and the page's hidden field; it is useless without the bound session.

The bodies of `POST I/login`, `I/claim`, `I/oauth2/token`, `I/oauth2/revoke`,
`I/auth/direct-login`, `I/auth/password/change`, `I/change-password` and
`I/connect/logout/confirm`, `I/mfa/challenge`, `I/mfa/recovery`, `I/mfa/enrol`,
`I/mfa/continue` and `I/mfa/cancel`, `I/consent`, and the body and query
string of `I/connect/logout` (the `id_token_hint`, spec p1/09b X19), are never logged or
traced; no span records a query string or a cookie. A ticket is stored only as its hash (the
key `t.<sha256(ticket)>`, `l.<sha256(ticket)>` or the MFA ticket's `m.<sha256(ticket)>`); the parsed bodies (`password::change::ChangeBody`,
`password::forced::ForcedForm`) hold every password as a `Secret<String>`. The mint response exposes the
token in one place (the response writer).

(spec p1/09b, review finding 6) The form tokens leave the parsed pairs at once:
`web::take_secret(&mut pairs, name)` moves every value of `name` out of the form into a
`Secret<String>` and refuses a repeat, so no plain `String` of the token outlives parsing and
no later lookup of the form reaches it. It takes `refresh_token` (token endpoint), `token`
(revocation endpoint), `id_token_hint` (end-session) and `logout_request` (the sign-out
confirmation); the raw body is dropped right after
parsing.

Tests that hold this list: `it::full_flow_and_no_secret_reaches_tracing` (every tracing event of
a sign-in, token, userinfo, claim and direct login, at TRACE), `it::logout::end_session_logs_no_hint`
(end-session by `GET` and `POST`), `it::secrets::new_route_bodies_are_not_logged` (marker values
through the refresh grant, revocation, end-session, the sign-out confirmation and both password
changes), `mfa::it::mfa_route_bodies_are_not_logged` (the five MFA posts),
`it::consent::request_id_is_never_logged` (the consent request id and its code),
`it::secrets::refresh_cookie_is_not_logged`, `store::tests::passwords_and_ticket_have_no_serialize`
(a compile-time check that the secrets and the bodies holding them have no `Serialize`),
kn-identity-admin's
`bootstrap::tests::link_never_reaches_stdout_or_stderr`, and the client-secret tests (the
secret only in its `--out` file, only the HMAC stored). A new secret joins this list and these
tests in the same PR.

`kn bootstrap --claim-link-out` and `kn identity-client-secret --out` write their value only to
a new file created exclusively with mode `0600` (`kn-identity-admin::out_file`), removed again
if the transaction does not commit.

`/actuator/info` carries only `build` and `identity.directLogin` (`allowed`, `enabled`: two
booleans, finding 24); `wiring::tests::info_shows_the_direct_login_switches` asserts the whole
body, so a new key there is a reviewed test change.

(spec p8/03) A DPoP proof (only its `jti` hash is stored, `p.<sha256>`), the `device_code` and
the `user_code` (stored only as `dc.`/`uc.` + SHA-256 in `KN_IDENTITY_PENDING`), and a key's
thumbprint `dpop_jkt` (stored on the grant; never in an event, a log or a JSON:API answer:
`it::audit::no_event_holds_a_token_code_or_thumbprint`).
