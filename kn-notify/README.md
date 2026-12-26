# kn-notify

Kelta Next tenant email delivery implements the approved [Phase 2 notification specification](https://github.com/kelta-io/kn-dev/blob/main/specs/p2/07-notify-minimal.md).

`kn-notify serve` (the default) serves the signed public `/TENANT/api/notify/email-messages` send/log API and, on a separate internal listener, the module-protocol routes under `/modules/kn-notify` that core calls with signed native calls (the `email` action, the `email-log.retention` job, the port `kn-notify.send` and the `smtp-login` credential test). Both read current tenant eligibility from Core; public requests also read current user permissions. Core's calls carry an idempotency key, so a retried call is answered by its first message. `kn-notify migrate` applies only the private notification schema, provisions its work stream and registers kn-notify's own module version (`seed-notify-module`) after Core migrations. Serve checks resources and never provisions them. Lowering stream capacity preserves already accepted work even above the new limit; new publication remains refused until acknowledged deliveries free capacity.

The service reads fresh, locale-filtered template variants from Core, validates variables, and renders through bounded shared `kn-template`. Queued content and its ID-only work event commit in one tenant transaction. The outbox relay publishes durable work; delivery uses fenced leases and bounded SMTP attempts. An active lease defers redelivery, and terminal outcomes clear rendered bodies atomically. Failure diagnostics contain only static categories and numeric SMTP status codes. SMTP delivery remains at least once if a process dies after relay acceptance but before committing SENT.

Startup waits for schema, initial settings resynchronization, outbox partitions and stream checks. The settings follower runs before readiness; delivery and outbox relay start afterward. The public and internal listeners share readiness and the process shutdown deadline. `/actuator/info` contains safe process information without SMTP addresses, credentials, recipients or content.

The split executable requires shared bootstrap configuration plus `KN_CORE_URL` and a distinct `KN_NOTIFY_INTERNAL_PORT`. Runtime SMTP, rendering, retry, concurrency and quota controls are the 18 `notify.*` settings owned by the protocol package. For the disposable development sink, configure Mailpit's SMTP host/port, TLS `none` and an explicit sender address. With `notify.smtp.credential` set, each attempt reads the platform credential through Core's `notify.smtp` vault capability and authenticates over required STARTTLS or TLS, verified against the webpki roots plus the optional `KN_TLS_EXTRA_CA_FILE`; a credential is never sent over `none`. `POST /modules/kn-notify/credential-tests/smtp-login` runs Core's `smtp-login` test. `.invalid` recipients never reach SMTP.

## Browser Web Push foundation

The P6.14 foundation introduces tenant/app-scoped versioned VAPID credentials and
`GET /{slug}/api/notify/web-push-keys/{appId}` for the authenticated public connected app's current
public key. It returns `appId`, `keyVersion` and `publicKey` only. The vault validates the key pair
and tenant's registered HTTPS app origin. Active retiring key versions remain scoped to exact
existing-device delivery reads. See [vault capability details](../kn-core/docs/vault.md).

The protected browser registry and vault DEK rotation are staged in the existing push-device
table. The guarded RFC Web Push transport boundary is staged with no approved production provider
origins. Worker delivery, signed public enrollment and browser acceptance remain pending. Keep browser enrollment prompts and legacy subscription import disabled until that gate
passes. APNs and FCM retain their existing delivery paths.

Run `cargo fmt --all --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo nextest run --workspace --locked`, `cargo test --workspace --doc --locked` and `cargo deny check`. Shared CI tests use real PostgreSQL/NATS and a local test SMTP server. The Docker image is distroless; private dependency keys are ephemeral mounts and the Cargo target cache is locked with source refresh before building.

Dependencies are released tags of kn-sdk-rust and kn-core. Each release is a `v<version>` tag on its merge commit with a GitHub release; the tag's CI run publishes the image.
