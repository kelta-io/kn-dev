# Spike (e): OIDC provider skeleton for `kn-identity`

**Verdict: PASS.** A 2,533-line Rust provider passes both OpenID Foundation plans with no
FAILURE and no WARNING. The fallback ("extend the time box, Rust stays") is not needed.

| Plan | Modules run | PASSED | WARNING | FAILURE | SKIPPED | REVIEW |
|---|---|---|---|---|---|---|
| `oidcc-basic-certification-test-plan` (`server_metadata=discovery`, `client_registration=static_client`) | 35 of 38 | 30 | 0 | 0 | 1 | 4 |
| `oidcc-config-certification-test-plan` | 1 of 1 | 1 | 0 | 0 | 0 | 0 |

The basic plan logged 1,910 SUCCESS conditions, 0 FAILURE and 0 WARNING in 46.4 s. The config
plan logged 32 SUCCESS conditions. The 4 REVIEW results need a human to look at a page; the
pages are correct (§2.2). The 1 SKIPPED result is the suite accepting "request objects not
supported" (§2.3). The 3 modules that did not run need dynamic client registration (§2.4).

| Criterion item | Result | Evidence |
|---|---|---|
| Discovery and JWKS | **PASS** | config plan: 1 PASSED, 32 SUCCESS; `oidcc-server` checks the JWKS |
| Code flow: `state`, `nonce`, `prompt` (`none`, `login`), `max_age`, `ui_locales` tolerated | **PASS** | `oidcc-prompt-none-*`, `oidcc-prompt-login`, `oidcc-max-age-1`/`-10000`, `oidcc-ui-locales` |
| PKCE S256, required for public clients | **PASS** | `oidcc-ensure-request-with-valid-pkce-succeeds`; `tests/flow.rs` refuses no PKCE and `plain` |
| Login form with documented selectors | **PASS** | `#username`, `#password`, `#submit` (§1.2) |
| Token endpoint: `client_secret_basic`, `client_secret_post`, public + PKCE | **PASS** | `oidcc-server`, `oidcc-server-client-secret-post`; `tests/flow.rs` (public client) |
| Userinfo GET and POST | **PASS** | `oidcc-userinfo-get`, `-post-header`, `-post-body` |
| ID token: RS256 with `kid`, `auth_time`, `at_hash` | **PASS** | every flow module validates the ID token |
| Scopes `openid profile email address phone` | **PASS** | `oidcc-scope-profile`, `-email`, `-address`, `-phone`, `-all` |
| `claims` parameter | **PASS** | `oidcc-claims-essential`; `tests/flow.rs` |
| Unsigned request objects refused | **PASS** (SKIPPED by design) | `request_not_supported` (§2.3) |
| Static clients from a config file; in-memory storage | **PASS** | `fixtures/seed.json`; `store.rs` |
| Today's verifiers accept the tokens | **PASS** | Spring `NimbusJwtDecoder` 7.0.8 accepts both tokens and refuses tampered copies (§3.3) |

**Crypto choice: `aws-lc-rs` directly**, with the key parsed once. The signature is
byte-identical to today's Nimbus signer for the same input. `rsa` is ruled out by
RUSTSEC-2023-0071. ES256 is not worth offering as the default (§3, §4).

Stack: rustc 1.99.1, edition 2024, `unsafe_code = "forbid"`. Crates: axum 0.8.9, hyper 1,
hyper-util 0.1.21, tokio-rustls 0.26.6 (aws-lc-rs provider), aws-lc-rs 1.19.0, serde_json,
jiff 0.2.38. `jsonwebtoken` 11.1.0 (`aws_lc_rs`) is a dev-dependency only. `cargo tree` has no
`rsa` and no `ring`. All 24 tests pass and clippy is clean.

Suite: the OpenID Foundation conformance suite, run locally from its own GitLab project. The
clone is at commit `e8d5167c84f1913a137c260f7ee991f03908ce8f`. The server image
(`registry.gitlab.com/openid/conformance-suite:latest`) reports version 5.3.4. The hosted
certification service was not used.

## Re-run

```bash
cd ~/GitHub/kn-dev/spikes/e-oidc-skeleton
export CARGO_BUILD_JOBS=6
~/.cargo/bin/cargo test                                  # 24 tests, < 1 s after the build
~/.cargo/bin/cargo clippy --all-targets -- -D warnings
~/.cargo/bin/cargo build --release
~/.cargo/bin/cargo run --release --example sign_bench    # writes out/bench.json
bash java/verify.sh                                      # Spring check; writes out/compat/

# Conformance suite (first use pulls about 835 MB of suite images; then about 50 s per run)
git clone https://gitlab.com/openid/conformance-suite.git ext/conformance-suite
bash scripts/certs.sh                                    # self-signed P-256 cert, fixtures/tls/
docker compose -p kn-spike-e -f suite/compose.yml up -d  # mongodb, server, nginx, op
bash scripts/run-plans.sh all                            # writes out/basic/ and out/config/
docker compose -p kn-spike-e -f suite/compose.yml down -v
```

Only 127.0.0.1 ports are published: 8443 (the suite's nginx) and 9443 (the provider). The
suite reaches the provider on the private bridge network as `https://kn-spike-e-op:8443`, which
is the issuer. Every container has the `kn-spike-e-` prefix. The run script uses the suite's
own runner (`scripts/run-test-plan.py`) in a throwaway `kn-spike-e-runner-*` container.

Results in `out/`:

| Path | Content |
|---|---|
| `out/basic/oidcc-basic-…-vyABG6vexOswy-31-Oct-2026.zip` | the runner's JSON export: one signed log per module |
| `out/basic/basic-plan-vyABG6vexOswy-html.zip` | the suite's HTML export of the same plan |
| `out/basic/summary.json` | per-module result, condition counts and every flagged entry |
| `out/basic/run.log` | the runner's console output |
| `out/config/…` | the same four files for plan `iHDQcEcjiOGsD` |
| `out/compat/tokens.json`, `verify.txt` | minted tokens and the Spring verifier's verdicts |
| `out/bench.json` | signing and verification cost (§3.2) |

## 1. What was built

```
crates/kn-oidc-spike   the provider (lib + bin) and `mint` (signs one ID token and one access
                       token for the Spring check)
  src/authorize.rs     /oauth2/authorize: ordered checks, prompt/max_age/id_token_hint, iss
  src/login.rs         /login: form and credential check, new session on every sign-in
  src/token.rs         /oauth2/token: client auth, code grant, refresh grant, token issue
  src/userinfo.rs      /userinfo: GET and POST, header or form-body token
  src/discovery.rs     metadata and JWKS
  src/keys.rs          JWK set loading, RS256 sign/verify on aws-lc-rs
  src/claims.rs        scope-to-claim map, `claims` parameter, Kelta claims
  src/store.rs         in-memory store (one map per future real store, §6)
  src/config.rs        bootstrap config and seed (clients, users, lifetimes)
  src/secret.rs        `Secret<T>`: no Serialize, redacted Debug, constant-time compare
tests/                 flow.rs (11 tests), nimbus_compat.rs (3 tests)
examples/sign_bench.rs signing and verification cost
java/                  VerifyWithSpring.java + verify.sh (Spring Security 7.0.8, JDK 25)
suite/                 compose.yml, oidcc-plan-config.json, expected-skips.json
scripts/               certs.sh, run-plans.sh, summarize.py, module-log.py
fixtures/              jwk_set.json (synthetic, from spike g), nimbus_token.json, seed.json,
                       bootstrap-suite.json
```

The provider is 2,533 lines in `src/`, plus 33 lines for `mint`. The integration tests are
662 lines, and `src/` holds 10 more unit tests.

### 1.1 Routes

| Method | Path | Notes |
|---|---|---|
| GET | `/.well-known/openid-configuration` | `Cache-Control: public, max-age=300` |
| GET | `/oauth2/jwks` | public members only; extra public-only keys are published for rotation |
| GET, POST | `/oauth2/authorize` | code flow only |
| GET, POST | `/login` | the sign-in form |
| POST | `/oauth2/token` | `authorization_code`, `refresh_token` |
| GET, POST | `/userinfo` | bearer token in the header, or in the form body for POST |

The paths are Spring Authorization Server's defaults, so they match today's `kelta-auth`.
`lib.rs` holds the route table in one constant, and a test snapshots it.

The discovery document advertises: `response_types_supported: [code]`,
`response_modes_supported: [query]`, `grant_types_supported: [authorization_code,
refresh_token]`, `subject_types_supported: [public]`, `id_token_signing_alg_values_supported:
[RS256]`, `token_endpoint_auth_methods_supported: [client_secret_basic, client_secret_post,
none]`, `code_challenge_methods_supported: [S256]`, `acr_values_supported: [password]`,
`claims_parameter_supported: true`, `request_parameter_supported: false`,
`request_uri_parameter_supported: false` and
`authorization_response_iss_parameter_supported: true`.

### 1.2 Sign-in page

| Element | Selector | Today's `login.html` |
|---|---|---|
| Username | `#username` (`name=username`) | same |
| Password | `#password` (`name=password`) | same |
| Submit | `#submit`, class `btn-primary`, text "Sign In" | `button.btn-primary`, "Sign In", no id |
| Request binding | hidden `auth_request` (opaque 256-bit id) | hidden `authorize_url` (the whole URL) |
| Page title | "Sign in" | "Sign In — Kelta Platform" |
| Error page | `<h1>Sign-in error</h1>`, `p#error`, title "Sign-in error" | — |

The form posts to `/login`. The `auth_request` id points at the saved authorization request,
so a forged post cannot choose the client, the scope or the redirect URI. The id works once.
The password check runs in constant time, also for an unknown user. Every successful sign-in
ends the old session and starts a new session id. The cookie is `kelta_auth_session` (today's
name), `HttpOnly`, and `Secure; SameSite=None` on https.

The suite's scripted browser (HtmlUnit) fills `#username` and `#password` and clicks `#submit`
(`suite/oidcc-plan-config.json`).

### 1.3 Authorization endpoint

`authorize.rs` checks in this order:

1. `client_id` and `redirect_uri`. Until both are trusted, every error is an HTML page with
   status 400, never a redirect.
2. Everything else. Each error redirects to the client with `error`, `state` and `iss`:
   - a repeated parameter: `invalid_request`. An empty parameter counts as absent.
   - `request`: `request_not_supported`. `request_uri`: `request_uri_not_supported`.
   - a missing `response_type`: `invalid_request`. Any value but `code`:
     `unsupported_response_type`. Any `response_mode` but `query`: refused.
   - no `openid` scope: `invalid_scope`.
   - PKCE: S256 only. `plain` is refused. A public client must send it.
   - a `claims` parameter that is not valid JSON of the right shape: `invalid_request`.
3. Session, `prompt`, `max_age` and `id_token_hint`. The result is a code now,
   `login_required` for `prompt=none`, or the sign-in form. `max_age=0` counts as
   `prompt=login`. The provider verifies `id_token_hint` with its own key and skips the
   expiry check.

The success redirect carries `code`, `state` and `iss` (RFC 9207). `ui_locales`,
`claims_locales`, `display` and `login_hint` are accepted. `login_hint` pre-fills the username.

### 1.4 Token endpoint and tokens

- **Client authentication.** `client_secret_basic` (with form-decoding of the id and secret),
  `client_secret_post`, or `none` for a public client. Two methods at once:
  `invalid_request`. A bad secret: 401 `invalid_client` with `WWW-Authenticate: Basic`. The
  secret compare runs in constant time.
- **Code grant.** Codes are single use and live 300 s. The checks are client, `redirect_uri`
  and PKCE. A failed check leaves the code unused. A second use of a code revokes every token
  issued from it.
- **Refresh grant.** Every use rotates the refresh token. A reused refresh token revokes its
  whole family. A narrower `scope` is allowed; a wider one is refused.
- **ID token.** `iss`, `sub`, `aud` (array), `azp`, `iat`, `exp`, `auth_time`, `nonce`, `sid`
  and `at_hash` always. `acr` when the request asked for it. Other claims come from the
  `claims` parameter or the client's `id_token_claims` list (§5).
- **Access token.** An RS256 JWT with today's claims: `email`, `preferred_username`,
  `tenant_id`, `profile_id`, `profile_name`, `user_type`, `auth_method`, plus `scope`, `jti`,
  `nbf`. Userinfo looks up the `jti` in the store, so a revoked token stops working there.
- **Headers.** Every token and error response sends `Cache-Control: no-store`.

Codes and refresh tokens are stored under their SHA-256, never as-is.

## 2. Conformance results

### 2.1 Basic plan: 30 PASSED, 4 REVIEW, 1 SKIPPED

Plan `vyABG6vexOswy`. Every module ran with `response_type=code` and `response_mode=default`.
All used `client_secret_basic` except `oidcc-server-client-secret-post`.

The 30 PASSED modules: `oidcc-server`, `oidcc-server-client-secret-post`,
`oidcc-response-type-missing`, `oidcc-userinfo-get`, `oidcc-userinfo-post-header`,
`oidcc-userinfo-post-body`, `oidcc-ensure-request-without-nonce-succeeds-for-code-flow`,
`oidcc-scope-profile`, `oidcc-scope-email`, `oidcc-scope-address`, `oidcc-scope-phone`,
`oidcc-scope-all`, `oidcc-ensure-request-with-unknown-parameter-succeeds`,
`oidcc-id-token-hint`, `oidcc-display-page`, `oidcc-display-popup`,
`oidcc-prompt-none-not-logged-in`, `oidcc-prompt-none-logged-in`, `oidcc-max-age-10000`,
`oidcc-login-hint`, `oidcc-ui-locales`, `oidcc-claims-locales`,
`oidcc-ensure-request-with-acr-values-succeeds`, `oidcc-codereuse`, `oidcc-codereuse-30seconds`,
`oidcc-ensure-post-request-succeeds`, `oidcc-claims-essential`, `oidcc-refresh-token`,
`oidcc-ensure-request-with-valid-pkce-succeeds`, `oidcc-alternate-happy-flow`.

`oidcc-response-type-missing` passes and still logs one REVIEW placeholder
(`ExpectResponseTypeMissingErrorPage`). The suite adds it before the request, in case the
provider shows an error page. The provider redirects back with `invalid_request` instead, so
the module passes and the placeholder stays empty. That is why the logs hold 5 REVIEW
conditions for 4 REVIEW modules.

The runner's last line says "ran 36 test modules". It counts one more than it lists. The plan
API and the export hold 35. The config plan shows the same off-by-one ("ran 2", lists 1).

### 2.2 The 4 REVIEW modules

REVIEW means the suite cannot judge a page by itself. A certification submission needs a
screenshot of that page. HtmlUnit renders no images, so the suite stored the page source in
the log instead. I read each stored page.

| Module | Condition | What the provider did | Stored page |
|---|---|---|---|
| `oidcc-prompt-login` | `ExpectSecondLoginPage` | showed the sign-in form again although a session existed, then issued a new code | "Sign in" form |
| `oidcc-max-age-1` | `ExpectSecondLoginPage` | after the suite waited, `auth_time` was older than `max_age=1`, so it showed the form again | "Sign in" form |
| `oidcc-ensure-registered-redirect-uri` | `ExpectRedirectUriErrorPage` | an unregistered `redirect_uri` got a 400 HTML error page and no redirect | "Sign-in error" |
| `oidcc-ensure-request-object-with-redirect-uri` | `ExpectRedirectUriErrorPage` | same: the URL's `redirect_uri` is not registered, so the request object is never read | "Sign-in error" |

All 4 are correct behavior. The plan config adds an `update-image-placeholder` browser step for
each, so the suite records the page (`suite/oidcc-plan-config.json` → `override`).

### 2.3 The SKIPPED module

`oidcc-unsigned-request-object-supported-correctly-or-rejected-as-unsupported` sends an unsigned
(`alg=none`) request object. The provider answers `request_not_supported`, as its metadata
says. The suite accepts that answer and marks the module SKIPPED. `suite/expected-skips.json`
lists it, so the runner exits 0.

### 2.4 Not run: 3 modules need dynamic registration

The basic plan has 38 modules. These 3 carry `@VariantNotApplicable(client_registration =
static_client)`, so the suite does not run them with static clients:

- `oidcc-idtoken-signature`
- `oidcc-idtoken-unsigned`
- `oidcc-request-uri-unsigned-supported-correctly-or-rejected-as-unsupported`

Today's `kelta-auth` offers no dynamic client registration, and the spike does not either.

### 2.5 Config plan: 1 PASSED

Plan `iHDQcEcjiOGsD`. `oidcc-discovery-endpoint-verification` passed with 32 SUCCESS
conditions. It checks the metadata against the issuer, the required fields and the JWKS.

### 2.6 Path to green

The first full run logged 1,873 SUCCESS, 3 FAILURE and 7 WARNING conditions. Each was fixed:

| First-run finding | Cause | Fix |
|---|---|---|
| `GetStaticClientConfiguration` FAILURE in `oidcc-server-client-secret-post` | the plan config lacked the `client_secret_post` client block | added it to `suite/oidcc-plan-config.json` (suite config, not provider) |
| `WebRunner: Timed out waiting` in `oidcc-ensure-request-object-with-redirect-uri` | the browser waited for a callback that never came: the provider correctly showed an error page | error-page browser step; the module is now REVIEW |
| `EnsureIdTokenDoesNotContainNonRequestedClaims` (`tenant_id`, `profile_id`, `user_type`) | the ID token carried today's Kelta claims for every client | per-client `id_token_claims` list (§5) |
| `EnsureIdTokenDoesNotContainEmailForScopeEmail` (2 modules) | the ID token carried `email` for every client | same list |
| `ValidateIdTokenACRClaimAgainstAcrValuesRequest` | no `acr` claim when `acr_values` was sent | `acr_values_supported: [password]`; `acr` returned when requested |

Two provider bugs also came up in unit tests before the suite ran: `max_age=0` did not force a
new sign-in within the same millisecond, and the seed parser refused its own `_comment` key.

## 3. Crypto: RS256 signing

### 3.1 Options

| Option | RS256 sign | Status | Verdict |
|---|---|---|---|
| `rsa` 0.9.10 (RustCrypto) | yes | RUSTSEC-2023-0071 (Marvin): private-key operations are not constant time; no fixed release | **no** for signing. Verification uses only the public key and is not affected, but the crate still fails `cargo deny check advisories` |
| `ring` | yes (`RsaKeyPair`) | constant time, maintained | not chosen. `jsonwebtoken` 10+ dropped its ring backend, and rustls already brings aws-lc-rs, so ring would be a second crypto library. Not measured |
| `jsonwebtoken` 11.1 + `aws_lc_rs` | yes | sound | works, but `encode` re-parses the DER key on every call (`RsaKeyPair::from_der` inside `try_sign_rsa`), so signing costs 1.9x more |
| **`aws-lc-rs` 1.19 directly** | yes | constant time; AWS-LC has FIPS 140-3 validated builds; the same provider rustls uses here | **chosen** |

`keys.rs` reads today's `JWK_SET` (Nimbus JWK set JSON with private members, spike g row 25).
It builds a PKCS#1 DER from `n, e, d, p, q, dp, dq, qi` once, and parses it once into an
`RsaKeyPair`. It signs with `RSA_PKCS1_SHA256` and verifies with `RsaPublicKeyComponents`. The
compact JWS header is `{"kid":…,"alg":"RS256"}` with no `typ`, which is what
`NimbusJwtEncoder` writes. The DER bytes sit in a `Secret`, so they never reach a log.

Keys under 2,048 bits are refused. Exactly one key must carry `d`. Public-only keys in the
same set are published in the JWKS and accepted by `verify`, for a rotation overlap. A key
with no `kid` gets its RFC 7638 thumbprint.

### 3.2 Cost

Release build, one thread, shared host (`out/bench.json`):

| Operation | µs per op |
|---|---|
| RS256 sign, aws-lc-rs, key parsed once (skeleton) | 489.2 |
| RS256 sign + JWT build (skeleton `keys.sign`) | 492.0 |
| RS256 encode, `jsonwebtoken` 11 `aws_lc_rs` | 929.7 |
| RS256 verify, aws-lc-rs (skeleton `keys.verify`) | 18.6 |
| RS256 decode, `jsonwebtoken` 11 `aws_lc_rs` | 20.7 |
| ES256 sign, aws-lc-rs | 14.6 |
| ES256 verify, aws-lc-rs | 47.6 |

A token response signs 2 JWTs (ID token and access token), so it costs about 1 ms of CPU. A
2,048-bit RS256 token with today's claims is 754 bytes.

### 3.3 Today's verifiers accept the tokens

- **Byte-identical to Nimbus.** RSA PKCS#1 v1.5 signatures are deterministic.
  `tests/nimbus_compat.rs` re-signs the signing input of a Nimbus-made token from spike g. The
  signature matches the Nimbus signature byte for byte. The skeleton's verifier also accepts
  that Nimbus token.
- **Spring verifier.** `java/verify.sh` mints an ID token and an access token in Rust with
  `fixtures/jwk_set.json`. It then decodes both with Spring Security's
  `NimbusJwtDecoder.withJwkSource(...)` and `JwtValidators.createDefaultWithIssuer(...)`
  (spring-security-oauth2-jose 7.0.8, nimbus-jose-jwt 10.4, JDK 25). Today's gateway verifies
  with the reactive twin, `NimbusReactiveJwtDecoder.withJwkSetUri(...)`, one per issuer. Both
  run the same Nimbus JWS verifier over the same JWK set. Both tokens are ACCEPTED. A copy with
  one flipped signature character is REFUSED ("Signed JWT rejected: Invalid signature"). See
  `out/compat/verify.txt`.
- **Third-party Rust verifier.** `tests/flow.rs` verifies the ID token with `jsonwebtoken`
  against the published JWKS.
- **Refusals.** `alg=none`, an unknown `kid` and a tampered payload are refused.

So during a cutover, both stacks can sign with the same key and `kid`, and every verifier
accepts either stack's tokens.

### 3.4 `openidconnect` pulls in `rsa`

The roadmap's library pick for identity is "`openidconnect` + `oauth2` types". `openidconnect`
4.0.1 depends on `rsa` 0.9 without a feature gate, so using it in `kn-identity` brings the
advisory back. Both crates are also client (RP) libraries. The skeleton uses its own serde
types and needs neither.

## 4. Is ES256 worth offering?

Not as the default. ES256 signs 33x faster (14.6 µs vs 489.2 µs), but signing happens only at
token issue. ES256 verifies 2.6x slower (47.6 µs vs 18.6 µs), and verification runs on every
request at `kn-edge`. An ES256 token is about a third smaller (its signature is 64 bytes, not
256), which matters little at 754 bytes. Every relying party today expects RS256, and RS256 is the only algorithm OIDC requires.

ES256 could come later as a per-client option (`id_token_signed_response_alg`), with a second
key in the JWKS. That needs a P-256 key in the key config and a second `alg` in discovery. It
is not in 09a scope.

## 5. Differences from today's `kelta-auth`

| Area | Today (Spring Authorization Server) | Skeleton |
|---|---|---|
| Issuer | derived from each request's host, so a tenant custom domain gets `iss=https://<that host>`; `KELTA_AUTH_ISSUER_URI` pins one | one fixed issuer from the bootstrap config |
| ID-token claims | `email`, `name`, `preferred_username`, `tenant_id`, `profile_id`, `user_type`, `profile_name` in every ID token, whatever the scope | scope-driven by default; a client's `id_token_claims` list adds claims. The SPA client in `seed.json` lists today's 7, so it gets today's token. The conformance clients list none |
| `acr` | not advertised or returned | `acr_values_supported: [password]`; returned when requested |
| Sign-in form | posts a hidden `authorize_url` | posts an opaque, single-use `auth_request` id |
| Endpoints | also `/connect/logout` (end-session), revocation, introspection, `client_credentials` | none of these (out of scope) |
| Refresh reuse | rotation (`reuseRefreshTokens(false)`); an old token gets `invalid_grant`. I found no family revocation | rotation, and a reused token revokes its whole family |

The access-token claim set matches today's `KeltaTokenCustomizer` for users: `email`,
`preferred_username`, `tenant_id`, `profile_id`, `profile_name`, `user_type`, `auth_method`.

## 6. What real stores need

Each in-memory map in `store.rs` stands for one real store. None is built.

| Map | Kelta Next store | What it needs |
|---|---|---|
| `pending` (saved authorization requests) | NATS KV bucket, TTL = pending-login setting (30 min default) | atomic take on sign-in (KV `delete` with expected revision), so one form post wins |
| `sessions` | NATS KV bucket (spike h), idle TTL (8 h default) | touch on use; sign-out deletes the key; every pod watches the bucket for revocation |
| `codes` | NATS KV with a 300 s TTL, or a Postgres row | single use needs compare-and-swap: KV `update` at the read revision, or `DELETE … RETURNING` |
| `access` (by `jti`) | identity's private Postgres schema | lookup by `jti` for userinfo and revocation; rows expire with the token; a KV revocation list for the edge (spike h) |
| `refresh` + `families` | identity's private Postgres schema | rotation in one transaction (`SELECT … FOR UPDATE` on the token, insert the next); revoke a family with one `UPDATE`; store SHA-256 only |
| clients | `core-identity-data` connected-app registry + seeded system clients | secrets as `{bcrypt}`/argon2 hashes (spike g), not plaintext as in `seed.json` |
| users | `core-identity-data` users | password check against `{bcrypt}` hashes (spike g); lockout and history (later slices) |

Code redemption already runs its checks inside a closure under the store lock. That closure
becomes the body of the compare-and-swap, so a failed check never burns the code.

## 7. Decisions for the `kn-identity` 09a slice spec

**Protocol surface**
1. **Paths.** Keep Spring Authorization Server's paths (§1.1). They match today and every
   client config.
2. **Flows.** `response_type=code` and `response_mode=query` only. No implicit, no hybrid.
   This is the OAuth 2.1 shape, and the basic plan needs nothing more.
3. **Request objects.** Refuse `request` and `request_uri` with the `*_not_supported` errors
   and advertise `false`. The suite accepts this (§2.3). Revisit only for FAPI.
4. **PKCE.** S256 only. Required for public clients. Keep it a per-client flag for
   confidential clients: only 1 of the 35 basic-plan modules sends PKCE, so requiring it for
   every client would fail the others.
5. **Errors before trust.** Validate `client_id` and `redirect_uri` before any redirect; show
   an HTML error page otherwise. Refuse repeated parameters.
6. **`iss` in the authorization response** (RFC 9207). Keep it; it costs nothing.
7. **Issuer per host.** Today derives the issuer from the request host for custom domains.
   Decide how: an allow-list from the domain registry, never the raw `Host` header. Discovery,
   `iss` and the token `iss` must all use the same resolved value.

**Tokens and claims**
8. **ID-token claims.** Scope-driven by default. A per-client `id_token_claims` list keeps
   today's 7 claims for the platform SPA. Default empty. Decide whether `kn-shell` reads these
   from userinfo instead; then the list can go.
9. **`acr`.** Advertise `password` in 09a. MFA slices add values. Decide whether to send
   `amr` (RFC 8176) too.
10. **Access tokens.** RS256 JWTs with today's claims, so `kn-edge` verifies them without a
    call. Keep a `jti` record for userinfo and revocation.
11. **Code and refresh reuse.** A reused code revokes its tokens. A reused refresh token
    revokes its family. Both follow the OAuth 2.0 Security BCP. Refresh lands in 09b.

**Crypto and keys**
12. **Signer.** `aws-lc-rs` directly, key parsed once, header `{"kid","alg"}`. Use
    `jsonwebtoken` only in tests, or at the edge with its `aws_lc_rs` feature.
13. **Ban `rsa`.** Add `rsa` to `cargo deny` bans in `kn-identity` and `kn-edge`. Drop
    `openidconnect`/`oauth2` from the OP's library picks (§3.4). For the federation RP later,
    choose: verify upstream tokens on aws-lc-rs, or allow `rsa` for public-key use only with a
    scoped advisory exception.
14. **Key config.** Read today's `JWK_SET` unchanged, so both stacks share one key and `kid`
    during cutover. Publish extra public-only keys for rotation overlap. Refuse keys under
    2,048 bits.
15. **ES256.** Not in 09a. A later per-client option (§4).

**Sign-in page**
16. **Selectors.** Keep `#username`, `#password` and `button.btn-primary` "Sign In"; add
    `id="submit"`. Replace the hidden `authorize_url` with an opaque, single-use request id.
    Check that no acceptance test reads `authorize_url`.
17. **Title.** Today's title is "Sign In — Kelta Platform". The suite's browser steps match on
    a regular expression, so the CI plan config must match whatever title the themed template
    renders.
18. **Session.** Constant-time password check, also for unknown users. New session id on every
    sign-in. Keep today's cookie name and `Secure; SameSite=None`.

**Config, stores and CI**
19. **Bootstrap config.** Refuse an invalid issuer at start: https needs TLS (or a trusted TLS
    terminator, to decide), http only on loopback, no trailing slash, query or fragment.
20. **Stores.** As in §6. Single-use codes and pending requests need compare-and-swap.
21. **Conformance in CI.** Run the basic and config plans on every `kn-identity` PR with this
    spike's runner setup. One run takes about 50 s after the stack is up. Gate on FAILURE and
    WARNING; keep REVIEW as pass in CI. A formal certification later needs real screenshots
    (a Playwright browser instead of HtmlUnit) and the hosted service.
22. **Dynamic registration.** Not offered, so 3 basic modules never run (§2.4). Decide
    whether certification with static clients only is enough.

## 8. Limits of this spike

- Static clients from a file and in-memory stores. No Postgres, no NATS.
- One issuer. Per-host issuers for custom domains were not built.
- Plaintext passwords and client secrets in `fixtures/seed.json` (synthetic placeholders). The
  hash formats were proved in spike g.
- No end-session, revocation, introspection, `client_credentials`, consent page, MFA or
  federation.
- The suite's browser is HtmlUnit, so the 4 REVIEW pages were checked from stored page source,
  not screenshots.
- The suite trusts any provider certificate, so TLS used a self-signed P-256 certificate.
- Bench numbers come from one shared host. The ratios hold; re-measure absolute numbers on a
  quiet node.
- The suite image is `latest` (5.3.4); the runner scripts come from clone `e8d5167c`.
- Teardown removed every `kn-spike-e-*` container, network, volume and image, and the two
  suite images. `ext/` (the 56 MB clone) and `target/` stay on disk; both are gitignored.
