# kn-identity — agent guide

Shared rules for every `kn-*` repo: [`kn-dev/CLAUDE.md`](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md).
Read it first. This file adds what is specific to this repo. The slice spec is
[`kn-dev/specs/p1/09a-identity-core.md`](https://github.com/kelta-io/kn-dev/blob/main/specs/p1/09a-identity-core.md).

**Security repo** (rule 10). Every path needs Craig's review (`.github/CODEOWNERS`) and no PR is
ever auto-merged. Every PR body starts with
`**Security path (rule 10): needs Craig's review; do not auto-merge.**` Check each PR ~10
minutes after creating it that auto-merge is still off.

## Package map

| Crate / path | Owns | Spec |
|---|---|---|
| `crates/kn-identity` | `service()` (the identity `Service` value, used by `kn-identity serve` and kn-dev's `kn`), `cli` (`serve`/`migrate`), the `kn-identity` binary | p1/09a, p1/01 |
| `crates/kn-identity` `config` | the bootstrap values (`KELTA_AUTH_ISSUER_URI`, `JWK_SET`, `KN_IDENTITY_HASH_KEY`, `KN_CORE_URL`, `KN_IDENTITY_INTERNAL_PORT`, `KN_IDENTITY_DIRECT_LOGIN_ALLOWED`, the `KN_BOOTSTRAP_*` values); `split_vars` keeps them away from `kn_config`, which does not list them yet | p1/09a → Bootstrap config |
| `routes`, `internal` | the public router (`/{slug}/…`, route-table snapshot) and the internal listener (`GET /internal/jwks` only, on `KN_IDENTITY_INTERNAL_PORT`) | rule 7; spec 10 X8 |
| `web` | the state (`Identity`), the tenant from the edge's `Kn-Assertion` (`resolve`: 401 without it, 404 for an unknown slug), CORS, the JSON answers | p1/09a → Topology |
| `oidc/*` | discovery, JWKS, `authorize`, `signin` (the form and the password check), `token` (code + PKCE, client auth, redemption under the user lock), `claims` (ID and access tokens), `userinfo` (bearer verification) | p1/09a → OIDC contract |
| `keys` | `SigningKeys` (today's `JWK_SET`, RS256 through `aws-lc-rs`), the public set | p1/09a → Keys |
| `password/*` | `verify` (`{argon2}` argon2id, `{bcrypt}` and bare bcrypt), `policy` (length, `data/common-passwords.txt`, personal data), `Hasher` (the bounded hashing pool, equal work for every failure) | p1/09a → Passwords |
| `session` | the per-tenant session cookie and its KV record | p1/09a → Sessions |
| `claim` | claim links: the mint route, the claim page, redemption, revocation on `kn.inval.principal.>` and the gap sweep | p1/09a → Claim links |
| `direct` | `POST I/auth/direct-login` (test only: `KN_IDENTITY_DIRECT_LOGIN_ALLOWED` and the setting) | p1/09a → Direct login |
| `clients` | `identity.clients`: the client object, the validator's problems, the redirect URI rules | p1/09a → Clients |
| `settings` | the `identity.*` definitions (`package/platform/setting-definitions.json`, compiled in as the fallback) and typed readers over `kn_settings` (core's `/internal/settings/layers`) | p1/09a → Settings |
| `registry`, `core_client` | the tenant registry (core's `/internal/tenants`, changed only by `tenants` deliveries) and every call to core (`KN_INTERNAL_TOKEN`, a live timeout) | p1/09a → Internal calls |
| `store/sql`, `store/kv` | every SQL statement (schema `identity`, `migrations/`) and the three KV buckets (`KN_IDENTITY_PENDING`, `_CODES`, `_SESSIONS`) | p1/09a → Storage |
| `migrate`, `wiring` | `kn-identity migrate` (migrations + the `provision-identity-buckets` step) and the lifecycle parts: schema and bucket checks, settings load, config events, claim-link revocations, NATS health, shutdown | p1/02, p1/05 |
| `pages`, `templates/` | the seeded sign-in, claim and message pages (autoescaped) and their security headers | p1/09a → Security headers |
| `crates/kn-identity-admin` | `kn bootstrap` (`bootstrap::main`/`run`) and `kn identity-client-secret` (`clients::main`/`set_secret`); only kn-dev's `kn` links it, through `kn/src/identity_commands.rs`, which only parses arguments | p1/09a → Bootstrap, Clients |
| `docs/asvs.json`, `crates/asvs-map` | the OWASP ASVS 5.0.0 L2 map (every id of Q15's chapters → tests, files, planned or not applicable) and its check: tests only, run by `ci / Quality Gate` | p1/09a Q15; `.claude/docs/asvs.md` |
| `crates/kn-identity-conformance` | test only, never deployed: the OpenID conformance harness `kn-identity-conformance` (`migrate`, `bootstrap`, `seed-clients`, `client-secret`, `serve`: core and identity in one process behind `edge`, a TLS test edge signing `Kn-Assertion` with a per-process `TestSigner`) | p1/09a Q2 |
| `conformance/` | `run.sh` (the whole run on a throwaway Docker network), `pins.env` (every image and the suite's runner commit), the suite's `clients.json`, `plan-config.json` and `expected-skips.json`, `summarize.py` (the gate); `.github/workflows/conformance.yml` runs it nightly and on demand | p1/09a Q2 |

Deep dives in [`.claude/docs/`](.claude/docs/): `oidc.md`, `keys.md`, `passwords.md`,
`claim-links.md`, `kv.md`, `secrets.md`, `asvs.md`, `conformance.md`.

## Binaries and wiring

- `kn-identity` (`src/main.rs` → `cli::main()`): `serve` (default) or `migrate`. `serve` reads
  `kn_config::Bootstrap` from every variable but this crate's, then `IdentityConfig` (exit `78`
  on any problem, never a value), and runs `kn_service::serve` with
  `service(b, &identity, Topology::Split, "kn-identity", "kn-identity migrate")`.
- kn-dev's `kn` calls the same `service()` with `Topology::AllInOne`, `"kn"` and `"kn migrate"`,
  and core's loopback address as `KN_CORE_URL`. In the all-in-one binary the internal route
  joins the process's one listener (next to core's `/internal/**`); a set
  `KN_IDENTITY_INTERNAL_PORT` also starts the separate listener.
- Two listeners in the split binary: the public one (`SERVER_PORT`, every `/{slug}/…` route and
  `/actuator/**`) and the internal one (`KN_IDENTITY_INTERNAL_PORT`, `GET /internal/jwks` only,
  `KN_INTERNAL_TOKEN`, `Cache-Control: no-store`). Neither serves the other's routes (tested).
- `migrate` is the only schema and bucket writer. It reads `DATABASE_*` and `NATS_*` only.
  `serve` never migrates: its `schema check` and `bucket check` startup tasks keep it not ready
  and name the migrate command.
- Startup: `schema check`, `bucket check`, `settings load` (subscribe to `KN_CONFIG` first, then
  load the tenant registry and the settings). Background: `settings events` (critical),
  `claim-link revocations` (restartable: sweep, then the durable consumer on `KN_INVAL`), the
  `internal listener` (critical, when its port is set). Shutdown drains NATS, then closes the
  pool.
- Every `/{slug}/…` route reads the tenant only from the edge's `Kn-Assertion` (audience
  `kn-identity`); the URL's slug must be that tenant's.

## Rules of this repo

- **No secret in a log, a snapshot, a commit or a PR.** Server-only values are `Secret<T>`
  (no `Serialize`): password hashes, token and code hashes, the client-secret hash, the hash key,
  the private key. The integration test `full_flow_and_no_secret_reaches_tracing` and the
  bootstrap test `link_never_reaches_stdout_or_stderr` capture every tracing event and refuse any
  value of `.claude/docs/secrets.md`. A claim link or a client secret goes only to a new `0600`
  file (`kn-identity-admin::out_file`).
- **Tenant tables only in a `TenantTx`** (`store::scope(tenant)`: data schema `identity`);
  `identity.client_secret` only in a `PlatformTx`. kn-identity reads no core table: core data
  comes through `core_client` (spec 06's internal routes). Only `kn-identity-admin` links kn-core,
  for bootstrap's provisioning and grant.
- **Equal work for every sign-in failure**: one argon2id and one bcrypt verification, then the
  failure floor `identity.sign-in.min-failure-ms` plus jitter. A change to `password/` or
  `oidc/signin.rs` keeps `it::failure_timing_is_equal` green (it runs alone, `.config/nextest.toml`).
- **Every remote call is bounded**: core calls by `identity.core-call.timeout-ms`, KV calls by
  `identity.kv.timeout-ms`, the settings layers call by `wiring::SETTINGS_CALL_TIMEOUT`.
- **Settings change only in `ConfigChanged` handlers** (`wiring::dispatcher`). `identity.*`
  definitions live in `package/platform/setting-definitions.json`; the protocol copy is
  kn-protocol `packages/system-modules/kn-identity/platform/setting-definitions.json`. Change both together.
- **Add a route**: `routes::table()` (public) or `internal::table()` (internal), then accept the
  `route_table` snapshot (`cargo insta review`). No route under `/api`; no catch-all.
- **Keep `docs/asvs.json` true** (`.claude/docs/asvs.md`): a renamed or removed test fails the
  `asvs-map` check until its entry follows; a test that holds an ASVS requirement joins that
  entry; a change that closes a `planned` entry replaces it with its tests.
- **Add a migration**: `crates/kn-identity/migrations/<head + 1>_<description>.sql`, the
  conventions of kn-core `docs/schema.md` (tenant tables: `tenant_id`, `tenant_isolation`, RLS
  forced). Never edit an applied file.

- **Keep the conformance job true.** A change to discovery, `authorize`, the sign-in page's
  field ids or texts, `token` or `userinfo` runs `conformance/run.sh` locally (below) or the
  workflow by hand, and updates `conformance/` and `.claude/docs/conformance.md` with it. A new
  expected skip names its reason; a FAILURE or WARNING is fixed, or listed as expected only with
  Craig's approval.

## Test commands

```bash
eval "$(~/GitHub/kn-dev/scripts/test-db.sh up)"   # Postgres + PgBouncer, exports DATABASE_URL
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo nextest run --workspace                      # or cargo test --workspace
cargo test --workspace --doc
cargo deny check
~/GitHub/kn-dev/scripts/test-db.sh down
```

OpenID conformance (Docker, git, openssl, python3; about 3 minutes; output in `conformance-out/`):

```bash
cargo build --locked -p kn-identity-conformance
conformance/run.sh target/debug/kn-identity-conformance conformance-out
```

The NATS tests (`it::provisions_identity_buckets`, `it::nats_kv_*`, `it::sweep_runs_at_start_*`)
start their own NATS 2.11 container through `kn_nats::testing::NatsServer` (Docker). CI runs the
org template with `postgres: true` and `nats: true`. `conformance.yml` runs the OpenID
conformance plans nightly and on demand (not a required check; `.claude/docs/conformance.md`).

## Dependencies

kn-sdk-rust and kn-core are private git dependencies pinned by tag in the workspace
`Cargo.toml` (kn-sdk-rust `v0.8.1`, kn-core `v0.11.0`). CI reads them with the deploy keys in
the `KN_DEPLOY_KEYS` secret (read-only keys titled `kn-identity-ci` on each). kn-dev's `kn` pins
this repo by tag and reads it with its own deploy key.
