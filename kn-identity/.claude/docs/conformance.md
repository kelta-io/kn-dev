# OpenID conformance (spec p1/09a Q2, p1/09b Q17)

The OpenID Foundation conformance suite runs three plans against one tenant issuer:

- the Basic OP plan (`oidcc-basic-certification-test-plan`, discovery, static clients;
  code flow with `client_secret_basic`, and `client_secret_post` in one module), with
  `oidcc-refresh-token` (spec 09b R7);
- the RP-Initiated Logout OP plan (`oidcc-rp-initiated-logout-certification-test-plan`,
  response type `code`, static clients; spec 09b Q17, R10): end-session with and without its
  parameters, and with a bad hint or a bad post-logout URI;
- the Config OP plan (`oidcc-config-certification-test-plan`).

**Gate** (`conformance/summarize.py`). In the basic and logout plans, every module must finish
with no FAILURE and no WARNING condition. REVIEW passes, because only a certification
submission needs its screenshots. A SKIPPED module passes only if
`conformance/expected-skips.json` lists it with its reason. In the config plan, every module
must PASS.

## How it runs

kn-identity's CI cannot fetch kn-dev, so it cannot build the all-in-one `kn` binary or the edge.
`crates/kn-identity-conformance` stands in for both. It is test only: no image is built from
it, and only `conformance/run.sh` runs it.

`conformance/run.sh <binary> <out dir>` runs everything as containers on one throwaway Docker
network. Each container and the network carries an expiry label: the script removes them on
exit, and removes expired leftovers of an earlier run before it starts.

| Container | What | Name on the network |
|---|---|---|
| `pg` | Postgres 15 (CI's image, locale C) with spec p1/02's role contract (`kn_platform`, `kn_app`, database `kelta_next`) | `postgres` |
| `nats` | NATS 2.11 with JetStream | `nats` |
| `mongodb`, `server`, `nginx` | the suite, from its own release images | `suite.conformance.test:8443` |
| `op` | the harness binary on distroless `cc-debian13:debug` | `op.conformance.test:8443` |
| `runner` | the suite's `scripts/run-test-plan.py` at the release's commit, on its Dockerfile's Python; also `first_sign_in.py` and `summarize.py` | — |

The harness runs, in order, what `kn` runs before `kn serve`, each with only the values it reads:

1. `migrate`: `kn migrate`'s migrations and steps.
2. `bootstrap`: `kn bootstrap`. It creates tenant `conformance` and admin `admin@example.test`,
   whose password is random and made per run (`KELTA_BOOTSTRAP_ADMIN_PASSWORD`).
3. `seed-clients conformance/clients.json`: the suite's two confidential clients. Their redirect
   rule is `exact`, with the suite's callback; `requirePkce` is false; there is no secret. Both
   have `refreshTokens` (the basic plan's `oidcc-refresh-token` uses both) and the post-logout
   rule `exact` with the suite's `…/post_logout_redirect` next to the callback (spec 09b Q17).
4. `client-secret conformance-1|2 --out …`: `kn identity-client-secret`. The script reads each
   file into the plan config.
5. `serve`: kn-core's and kn-identity's services in one process, wired as `kn serve` wires them,
   behind the in-process TLS test edge (`edge.rs`) on port 8443.
   - The edge maps the first path segment to a tenant through core's `/internal/tenants`. It
     drops hop-by-hop headers, `Host` and any incoming `Kn-Assertion`.
   - It signs a `Kn-Assertion` for kn-identity: the tenant, no subject, and the exact method,
     path and query it forwards.
   - It forwards to the process's own listener and returns the response unchanged. It never
     follows a redirect.
   - The issuer base is `https://op.conformance.test:8443`, so the tenant issuer is `…/conformance`.
`serve` makes its own per-process values, and the environment must not set them. These are the
assertion key pair (`TestSigner`), the internal token, the encryption key, and an RSA-3072
`JWK_SET`.

Before the plans, the admin's first sign-in (`conformance/first_sign_in.py`, in the runner
container, standard library only). `kn bootstrap` flags its password (`force_change`, spec 09b
R14), so that sign-in shows the change form instead of finishing at the client. The script
signs in once as a browser would (authorize, the sign-in form, the change form) and sets a
second per-run password; the plans' browser signs in with that one. If the sign-in finishes
without the change form (exit 3), the plans keep the first password. It prints statuses and
page titles only.

### Blocker (a): `identity.clients`

`identity.clients` cannot be written through a supported path today.
- kn-core does not install a module package's setting definitions yet (spec p1/04 Q5, a kn-core
  follow-up).
- Core's registry drops the value of an undefined key.

`seed-clients` therefore does that install **in test code only**, in one `PlatformTx`:
- it inserts kn-identity's package definitions that `setting_definition` lacks
  (owner `module:kn-identity`);
- it sets the platform value of `identity.clients`.

It sends no `ConfigChanged`, so it runs before `serve`. The test
`seeded_clients_reach_identitys_reader_through_core` proves that the value reaches
kn-identity's reader through core's registry. Once kn-core installs module definitions, the
harness should write the value through core's settings API instead, and `seed-clients` goes
away.

### Blocker (b): reaching the harness on kn-runner

The runner pod shares its node's Docker daemon. That daemon cannot see the pod's files, and the
pod reaches containers only through published ports. So the pod only orchestrates and builds:
- every party runs as a container on the one network and reaches the others by network alias;
- files go in and out with `docker cp`;
- nothing is bind-mounted or published.

`git`, `openssl` and `python3` on the runner prepare the inputs.

### Secrets

Every secret is made for this run only:
- the database password, the hash key and both admin passwords (kn bootstrap's and the one
  the first sign-in sets) come from the script;
- the client secrets come from `client-secret --out`;
- the harness's own keys and token come from `serve`.

They reach containers only through 0600 env files or `docker cp`. In Actions they are masked. They
are scrubbed from every output file, including each client's Basic credential. The output keeps
the summaries, the runner's logs and the harness's logs. It does not keep the suite's export,
which holds full HTTP exchanges. Tokens in a flagged entry are signed by the per-run key, which
never leaves the job.

## The suite's browser (`conformance/plan-config.json`)

Both plans run with one configuration. `browser` says what the suite's browser does on each
page it is sent to; `override` replaces it for one module.

- On `I/oauth2/authorize`: the optional "Login" task fills `#username` and `#password` and
  clicks `#submit`; "Verify Complete" waits on the suite's callback.
- On `I/connect/logout`: "Verify Complete" on the suite's `post_logout_redirect`
  (`oidcc-rp-initiated-logout`, `-no-state`; each then checks with `prompt=none` that the user
  is signed out).
- Overrides wait for a page text and take the module's screenshot (REVIEW):
  - "Sign In" on the second sign-in page: `oidcc-prompt-login`, `oidcc-max-age-1`;
  - "Sign-in error": `oidcc-ensure-registered-redirect-uri`,
    `oidcc-ensure-request-object-with-redirect-uri`;
  - "Sign-out error": the logout modules with a bad or missing hint, a bad or extended
    post-logout URI, no parameters, or only `state`;
  - "You are signed out.": `oidcc-rp-initiated-logout-no-post-logout-redirect-uri`.

A change to a page's title or text, or to the sign-in or change form's field ids, changes this
file with it.

## Pins (`conformance/pins.env`)

- The suite server and nginx images of `release-v5.3.4`, by digest.
- The runner scripts at that tag's commit `23353b36…`, fetched with git by commit and checked.
- mongo 6.0.13, as the suite's compose file uses.
- Postgres and NATS: CI's images.
- `python:3.13-alpine3.20` with `httpx` and `pyparsing` at fixed versions.
- distroless `cc-debian13:debug`.

All by digest. Bump the suite release, both digests and the commit together.

## CI

`.github/workflows/conformance.yml` runs nightly (03:17 UTC) and on `workflow_dispatch`, on
`kn-runner`. Its steps:
1. the template's private crate access step (the existing `KN_DEPLOY_KEYS`);
2. Rust;
3. `cargo build -p kn-identity-conformance`;
4. `conformance/run.sh`;
5. upload of `conformance-out/` as the artifact `conformance-<run id>`, even on failure.

The job and every step have a timeout. The job is not a required check.

## Results (local run, 2026-11-01, suite 5.3.4, slice 09b; about 3.5 minutes)

Config plan: `oidcc-discovery-endpoint-verification` PASSED.

RP-Initiated Logout plan: 11 modules, 0 FAILURE, 0 WARNING; gate passes.

- PASSED (3): `oidcc-rp-initiated-logout-discovery-endpoint-verification`,
  `oidcc-rp-initiated-logout`, `oidcc-rp-initiated-logout-no-state` (the return to
  `post_logout_redirect`, with and without `state`, then `prompt=none` answers
  `login_required`).
- REVIEW (8), which need screenshots for certification only:
  - the "Sign-out error" page, no redirect: `-bad-post-logout-redirect-uri`,
    `-query-added-to-post-logout-redirect-uri`, `-modified-id-token-hint`,
    `-bad-id-token-hint`, `-no-id-token-hint`;
  - the "Signed out" page: `-no-post-logout-redirect-uri`;
  - the "Sign-out error" page where the suite expects a sign-out: `-no-params`, `-only-state`.
    kn-identity requires `id_token_hint` (spec 09b R10) and signs nobody out without one.
    RP-Initiated Logout 1.0 §2 says the OP must then ask the user whether to sign out, so a
    certification submission needs these two explained, or a confirmation page. That is a
    product decision; the gate passes either way.

Basic plan: 35 modules.

- PASSED (23): `oidcc-server`, `oidcc-server-client-secret-post`,
  `oidcc-response-type-missing` (with 1 REVIEW condition, the optional error-page screenshot),
  `oidcc-userinfo-get`, `oidcc-userinfo-post-header`, `oidcc-userinfo-post-body`,
  `oidcc-ensure-request-without-nonce-succeeds-for-code-flow`, `oidcc-display-page`,
  `oidcc-display-popup`, `oidcc-prompt-none-not-logged-in`, `oidcc-prompt-none-logged-in`,
  `oidcc-max-age-10000`, `oidcc-ensure-request-with-unknown-parameter-succeeds`,
  `oidcc-id-token-hint`, `oidcc-login-hint`, `oidcc-ui-locales`, `oidcc-claims-locales`,
  `oidcc-ensure-request-with-acr-values-succeeds`, `oidcc-codereuse`,
  `oidcc-codereuse-30seconds`, `oidcc-ensure-post-request-succeeds`,
  `oidcc-ensure-request-with-valid-pkce-succeeds`, and `oidcc-refresh-token` (spec 09b Q17: a
  rotation for each client, the refreshed ID token's claims, and client 2's refresh token
  refused for client 1).
- REVIEW (4), which need screenshots for certification only: `oidcc-prompt-login`,
  `oidcc-max-age-1` (the second sign-in page), `oidcc-ensure-registered-redirect-uri`,
  `oidcc-ensure-request-object-with-redirect-uri` (the "Sign-in error" page).
- SKIPPED, expected (4):
  - `oidcc-unsigned-request-object-…`: no request objects.
  - `oidcc-scope-address`, `oidcc-scope-phone`, `oidcc-scope-all`: the scopes are not offered.
- **WARNING (4): the basic gate fails on these only, until kn-identity builds Craig's claim
  decisions (spec 09a → Claims, decided 2026-11-01).**

| Module | Condition | Cause in kn-identity |
|---|---|---|
| `oidcc-scope-profile` | `VerifyScopesReturnedInUserInfoClaims` | For `profile`, userinfo returns `name` and `preferred_username` only. The suite expects all 14 OIDC profile claims; the 12 missing ones (`given_name`, `family_name`, `middle_name`, `nickname`, `profile`, `picture`, `website`, `gender`, `birthdate`, `zoneinfo`, `locale`, `updated_at`) are attributes Kelta users do not have. |
| `oidcc-scope-email` | `VerifyScopesReturnedInUserInfoClaims` | For `email`, userinfo returns `email` without `email_verified`. |
| `oidcc-scope-email` | `EnsureIdTokenDoesNotContainEmailForScopeEmail` | The ID token carries the scope's claims (`oidc/claims.rs`: `email` for `email`; `name` and `preferred_username` for `profile`). The suite expects them only from userinfo when an access token is issued; a client's `idTokenClaims` list is the way to ask for them in the ID token. |
| `oidcc-alternate-happy-flow` | both conditions above | the same causes as `oidcc-scope-email`. |
| `oidcc-claims-essential` | `EnsureUserInfoContainsName` | userinfo ignores the `claims` request parameter (`{"userinfo": {"name": {"essential": true}}}` with scope `openid`), although discovery says `claims_parameter_supported: true`. Only `acr` is read from `claims`. |

The decisions (spec 09a → Claims): `email_verified` (`false`) joins userinfo for `email`; scope
claims stay out of the code-flow ID token (`idTokenClaims` adds them); the `claims` parameter is
not supported (`claims_parameter_supported: false`); userinfo returns the `profile` claims
Kelta holds (`name`, `given_name`, `family_name`, `preferred_username`, `updated_at`), and the
job accepts `VerifyScopesReturnedInUserInfoClaims` for the rest by name. Each is a code change
in kn-identity (Craig's review); the harness changes only for the last.

Not run: the 3 basic modules that need dynamic registration, which is not offered (spike e §2.4).
