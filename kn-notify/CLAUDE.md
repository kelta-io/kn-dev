# kn-notify — agent guide

Read [kn-dev/CLAUDE.md](https://github.com/kelta-io/kn-dev/blob/main/CLAUDE.md) first.
The approved behavior is [Phase 2 slice 07](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/07-notify-minimal.md).

- Core owns the vendored `kn-notify` metadata package: template config, permission/grant rows,
  route declarations and setting definitions originate in kn-protocol. This repo owns the
  runtime `notify` schema, delivery work stream, SMTP adapter and email log.
- Every tenant statement uses a `TenantTx` with an explicit tenant predicate. Queue one message
  and its outbox work in one transaction. Only the outbox relay publishes to NATS.
- Public handlers verify the assertion's audience/path and fresh active principal/permission;
  internal send checks `KN_INTERNAL_TOKEN` in constant time. The internal listener is separate
  in split installations. No handler trusts caller-provided tenant/user headers.
- Render only through shared `kn-template`. Never serialize/log recipient, variables, rendered
  parts, credentials or SMTP error/reply text accidentally. Store only bounded allowlisted
  failure categories/status codes and static explanations.
- Active SENDING leases defer redelivery. Terminal/missing rows may ACK. Fence terminal updates
  to the claimed attempt; clear rendered parts on terminal status. SMTP delivery is at least
  once across acceptance-before-commit crashes.
- Runtime knobs are settings with actual readers, not new bootstrap variables. `serve` checks
  schema/stream/readiness; only `migrate` creates schema/streams. Shutdown shares the process
  deadline and leaves unfinished work recoverable by lease expiry.
- Preserve one Cargo source reference for every SDK crate and every Core crate. During the
  Phase 2 release hold use reviewed green exact source commits; do not create tags/releases.
- Verify formatting, Clippy, workspace tests, doctests and cargo-deny. Delivery integration
  tests use real Postgres/NATS and a local test SMTP server; acceptance uses Mailpit in both
  topologies. Never label unrun runtime checks successful.
- Docker's target cache is `sharing=locked`; refresh copied source/manifests inside that same
  locked RUN before building/copying the binary. Source labels cannot prove a stale binary.

Source-candidate builds capture `cargo metadata --locked --all-features --format-version 1`
in the existing authenticated, locked-cache build step. The scratch `candidate-metadata`
target exports only `cargo-metadata.json`; the final distroless runtime excludes this proof
and all temporary Git/SSH configuration. The publisher verifies the exported source graph
against this exact commit's lock before retaining immutable image evidence.

## Initial settings lifecycle

The Notify config task subscribes before loading `Settings`, then runs its authoritative initial
reload. `Settings::apply(reloaded)` does not initialize an unloaded registry. Startup admission
and `settingsLoaded` require both the actual initialized registry and completed synchronization;
a failed initial HTTP load remains unready and the supervised task retries. The real Process,
HTTP-layers and JetStream regression in `wiring/tests.rs` covers initial failure, recovery with
configured relay values, and a later configuration event without a manual test-side load.
