# kn-notify

Kelta Next tenant email delivery service, implementing the approved
[Phase 2 notification specification](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/07-notify-minimal.md).

The first increment supplies locale selection, bounded template composition, and delivery admission/retry policy. Templates preserve authored locale spelling; rendered content uses secret wrappers and a shared aggregate byte budget. Active sending leases defer redelivery until expiry, and persisted failure diagnostics contain only static categories and numeric SMTP status codes.

The service runtime, durable database/JetStream integration, SMTP transport, public/internal APIs, and both-topology acceptance tests are still under implementation. This foundation does not send mail.

Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, and `cargo nextest run --workspace --locked`. CI uses the shared kn-dev Rust workflow. Source dependencies use exact commits; no release or tag is produced by this increment.
