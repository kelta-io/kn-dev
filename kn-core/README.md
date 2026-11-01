# kn-core

The Kelta Next core service: one Rust workspace, one service, two ways to run it.
Plan: [`kn-dev/ROADMAP.md`](https://github.com/kelta-io/kn-dev/blob/main/ROADMAP.md) → Core.

| Binary | Topology | Built from |
|---|---|---|
| `kn-core` | split: the core service alone, one pod | this repo |
| `kn` | all-in-one: core, identity, edge and first-party modules in one process | kn-dev, from the same `kn_core::service` value |

```text
kn-core [serve]   # serve HTTP on SERVER_PORT until SIGTERM (the default)
kn-core migrate   # apply the core's schema migrations, then exit (slice p1/02)
```

Exit codes: `0` clean, `1` fatal or forced shutdown, `2` usage error, `78` bad bootstrap config.
The environment variables, health endpoints and shutdown sequence are the `kn-sdk-rust`
contracts ([README](https://github.com/kelta-io/kn-sdk-rust#readme)).

## Run locally

```bash
DATABASE_URL=postgres://kelta@localhost:5432/kelta \
NATS_URL=nats://localhost:4222 \
KELTA_ENCRYPTION_KEY=$(openssl rand -base64 32) \
cargo run -p kn-core
curl -s localhost:8080/actuator/health/readiness
```

Nothing connects to Postgres or NATS before slices p1/02 and p1/05.

## Develop

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets --locked -- -D warnings
cargo test --workspace --locked
cargo deny check
```

## License

Not decided yet (ROADMAP → Repos). Today's platform is AGPL-3.0-only.
