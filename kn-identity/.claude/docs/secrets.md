# Secrets

Each value below is a `Secret<T>` (no `Serialize`, no `Debug` of the value) from parsing to last
use, and reaches no log line, trace attribute, metric label, error, snapshot, commit or PR.

- **Stored**: password hashes; claim-token hashes; client-secret hashes (HMAC-SHA-256); the code
  hash `identity.grant.code_hash`; the `JWK_SET` private key's DER; `KN_IDENTITY_HASH_KEY`;
  `KN_INTERNAL_TOKEN`; `KELTA_BOOTSTRAP_ADMIN_PASSWORD`.
- **In transit**: the submitted password (sign-in, claim, direct login); the session cookie's
  value and the anonymous id; the `auth_request` id; the authorization code; the
  `code_verifier`; a client secret in a request; the claim token (the mint's `url`, the claim
  form's field and post); the issued access and ID tokens; `id_token_hint`.

The bodies of `POST I/login`, `I/claim`, `I/oauth2/token` and `I/auth/direct-login` are never
logged or traced; no span records a query string or a cookie. The mint response exposes the
token in one place (the response writer).

Tests that hold this list: `it::full_flow_and_no_secret_reaches_tracing` (every tracing event of
a sign-in, token, userinfo, claim and direct login, at TRACE), kn-identity-admin's
`bootstrap::tests::link_never_reaches_stdout_or_stderr`, and the client-secret tests (the
secret only in its `--out` file, only the HMAC stored). A new secret joins this list and these
tests in the same PR.

`kn bootstrap --claim-link-out` and `kn identity-client-secret --out` write their value only to
a new file created exclusively with mode `0600` (`kn-identity-admin::out_file`), removed again
if the transaction does not commit.
