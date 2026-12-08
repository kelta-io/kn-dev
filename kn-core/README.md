# kn-core

The Kelta Next core service: one Rust workspace, one service, two ways to run it.
Plan: [`kn-dev/ROADMAP.md`](https://github.com/kelta-io/kn-dev/blob/main/ROADMAP.md) → Core.

| Binary | Topology | Built from |
|---|---|---|
| `kn-core` | split: the core service alone, one pod | this repo |
| `kn` | all-in-one: core, identity, edge and first-party modules in one process | kn-dev, from the same `kn_core::service` value |

```text
kn-core [serve]   # serve HTTP on SERVER_PORT until SIGTERM (the default)
kn-core migrate   # apply the core's schema migrations, then exit; needs only DATABASE_*
```

Exit codes: `0` clean, `1` fatal or forced shutdown, `2` usage error, `78` bad bootstrap config.
The environment variables, health endpoints and shutdown sequence are the `kn-sdk-rust`
contracts ([README](https://github.com/kelta-io/kn-sdk-rust#readme)). Besides them, `serve` and
`migrate` read the optional issuer base `KELTA_AUTH_ISSUER_URI` (kn-identity's value and rules,
spec p1/09a): the first segment of its path, if it has one, is reserved as a tenant slug (spec
p1/10 Q7). A malformed value exits `78`.

## Run locally

The database must follow the role contract in [`docs/schema.md`](docs/schema.md): a new database
owned by `kn_platform`, and a `NOINHERIT` app role that is a member of it. kn-dev's compose
stack provisions one. Migrate first; `serve` stays not ready until the schema is at head.

```bash
export DATABASE_URL=postgres://kn_app:<password>@localhost:5432/kelta_next
cargo run -p kn-core -- migrate
NATS_URL=nats://localhost:4222 \
KELTA_ENCRYPTION_KEY=$(openssl rand -base64 32) \
cargo run -p kn-core
curl -s localhost:8080/actuator/health/readiness
```

Nothing connects to NATS before slice p1/05.

## Develop

```bash
eval "$(~/GitHub/kn-dev/scripts/test-db.sh up)"   # Postgres + PgBouncer for the database tests
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
```

## License

Apache-2.0, like the rest of Kelta Next (the root [`LICENSE`](../LICENSE)).
