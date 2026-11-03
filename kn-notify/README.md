# kn-notify

Kelta Next tenant email delivery implements the approved [Phase 2 notification specification](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/07-notify-minimal.md).

`kn-notify serve` (the default) serves the signed public `/TENANT/api/notify/email-messages` send/log API and a separate token-authenticated `/internal/notify/send` listener. Both read current tenant eligibility from Core; public requests also read current user permissions. Internal callers use a stable tenant/source/idempotency key and can retry ambiguous acceptance safely. `kn-notify migrate` applies only the private notification schema and provisions its work stream after Core migrations. Serve checks resources and never provisions them.

The service reads fresh, locale-filtered template variants from Core, validates variables, and renders through bounded shared `kn-template`. Queued content and its ID-only work event commit in one tenant transaction. The outbox relay publishes durable work; delivery uses fenced leases and bounded SMTP attempts. An active lease defers redelivery, and terminal outcomes clear rendered bodies atomically. Failure diagnostics contain only static categories and numeric SMTP status codes. SMTP delivery remains at least once if a process dies after relay acceptance but before committing SENT.

Startup waits for schema, initial settings resynchronization, outbox partitions and stream checks. The settings follower runs before readiness; delivery and outbox relay start afterward. The public and internal listeners share readiness and the process shutdown deadline. `/actuator/info` contains safe process information without SMTP addresses, credentials, recipients or content.

The split executable requires shared bootstrap configuration plus `KN_CORE_URL` and a distinct `KN_NOTIFY_INTERNAL_PORT`. Runtime SMTP, rendering, retry, concurrency and quota controls are the 18 `notify.*` settings owned by the protocol package. For the disposable development sink, configure Mailpit's SMTP host/port, TLS `none` and an explicit sender address. A named SMTP credential fails closed until the shared credential store is available; `.invalid` recipients never reach SMTP.

Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo nextest run --workspace --locked`, `cargo test --workspace --doc --locked` and `cargo deny check`. Shared CI tests use real PostgreSQL/NATS and a local test SMTP server. The Docker image is distroless; private dependency keys are ephemeral mounts and the Cargo target cache is locked with source refresh before building.

The deployed Mailpit acceptance suite in both topologies and the complete Phase 2 gate remain pending. Source dependencies use exact reviewed commits. No version tags or releases are created until Phase 2 is complete.
