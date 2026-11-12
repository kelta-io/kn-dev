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

## SMTP authentication through the vault (spec p3/05, security path)

[Spec p3/05](https://github.com/kelta-io/kn-dev/blob/main/specs/p3/05-credentials-vault.md) C14,
C17. `src/smtp.rs`, `src/core_client.rs` (`smtp_login`), `src/credential_test.rs`, `src/tls.rs`
and the credential-test handler in `src/api.rs` are security paths: CODEOWNERS review.

- **Delivery.** With `notify.smtp.credential` set, every attempt (`smtp::attempt`) calls core's
  `POST /internal/vault/capabilities/notify.smtp/reads` (body `{}`, internal token, deadline
  `notify.core-call.timeout-ms`). The request names nothing: core chooses the credential and checks
  its type (`smtp-login`), the TLS mode and the binding to `notify.smtp.host`. `secret.password`
  deserializes straight into `Secret<String>`; the login lives for that attempt only (no cache,
  so a rotated secret is used on the next attempt). The session connects to the credential's
  `host` on `notify.smtp.port` and authenticates with AUTH PLAIN or LOGIN, as offered. The
  credential read runs under the attempt's lease renewal.
- **TLS.** `starttls` is required STARTTLS (a relay that does not offer it fails `TLS_FAILED`,
  never a plaintext fallback); `tls` is TLS from the first byte. The certificate is verified
  against the host with the webpki roots plus `KN_TLS_EXTRA_CA_FILE` (optional bootstrap PEM of CA
  certificates; kn-sdk-rust `kn_egress::{EXTRA_CA_VAR, Roots}`, kn-core's declaration, read once
  in `Config::from_vars`; `tls::parameters` adds its extra certificates to lettre's webpki
  roots; a bad file refuses startup). No setting skips
  verification. With `none` a credential is never sent: the attempt fails
  `CREDENTIAL_NEEDS_TLS` before core is called or a connection is made. Without a credential,
  `none` still delivers (the Mailpit sink).
- **Delivery codes** (`lastError`, `delivery::Failure`): core's `422` refusal is permanent with
  its code, `CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NEEDS_TLS` or `CREDENTIAL_BINDING_MISMATCH` (an
  unknown code is `CREDENTIAL_UNAVAILABLE`). A core timeout, transport failure, `5xx`, other status
  or malformed answer is transient: `CREDENTIAL_UNAVAILABLE: The vault did not answer; the attempt
  is retried`, with the normal backoff, then `ATTEMPTS_EXHAUSTED`. A relay `535` is the permanent
  `RELAY_REJECTED (535)`. A failed handshake or certificate is `TLS_FAILED` (retried).
- **`POST /internal/notify/credential-tests`** (core's `smtp-login` test, C17; internal token
  first, `401` without a body; `503` until admitted): on the split internal listener and on the
  shared loopback in `kn serve`. The request (`credentialType: smtp-login`, `properties.host`,
  `properties.username`, `secret.password`, `timeoutMs` 1000–30000) is checked against the
  vendored `smtp-login` bounds; a bad one is `400 INVALID_PAYLOAD` with a static detail. With
  `notify.smtp.tls` `none` it answers `TLS_REQUIRED` without connecting; else it connects to
  `properties.host` on `notify.smtp.port` with the TLS rules above, EHLO, AUTH, NOOP, QUIT within
  `timeoutMs`. Answer `200 {status, code, durationMs}` with `Cache-Control: no-store`: `OK`,
  `TLS_REQUIRED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `REJECTED` (`535`),
  `UNEXPECTED_ANSWER`. Neither body nor relay reply text is logged or answered.
- **Vendored contracts** (`scripts/vendor-package.sh <kn-protocol> <ref>`): `package.json`,
  `platform/setting-definitions.json` (`guard: true` on `notify.smtp.host`, `.port`, `.tls`,
  `.credential`; the credential's `x-kn-ref` to `platform-credentials`),
  `records/credential-types.json` (`smtp-login`: `host` binding and `username` properties,
  `password` secret; `credential_types.rs`), `records/job-types.json` and
  `records/scheduled-jobs.json` (spec p3/04), `records/flow-tools.json` (spec p3/10) and
  `routes.json`, byte-identical to kn-protocol.
- **Tests**: `delivery::it` (vault auth, `tls none`, STARTTLS not offered, bad certificate,
  core timeout, refusal codes, rotated secret) and `credential_test::it` run against the
  in-process relay and vault stand-in of `src/test_smtp.rs` with the test-only CA and
  `localhost` certificate in `tests/fixtures/*.test-only.pem`.
- **Pins**: kn-sdk-rust v0.28.2 and kn-core v0.53.0 (spec p3/04's retention types, the module job
  port and `core.flow-runs.retention`; spec p3/08's wait states; spec p3/09's event triggers;
  spec p3/15's git connector; spec p3/06's record tools; spec p3/11's approvals; spec p3/14's
  inbound webhooks; spec p3/10's module tool port; spec p3/07's record triggers; spec p3/12's
  approvals in the app; spec p4/02's service authentication method, signing rings, signed calls
  and service principals; spec p4/01's manifest v2; spec p4/03's install and consent).

## Email log retention and the module job port (spec p3/04)

[Spec p3/04](https://github.com/kelta-io/kn-dev/blob/main/specs/p3/04-retention.md) C14, C15.

- **The job type.** `notify.email-log.retention` (`src/retention.rs`, vendored
  `records/job-types.json`, owner `module:kn-notify`; seeded row `email-log-retention`, 04:07 UTC,
  in `records/scheduled-jobs.json`) deletes `SENT` and `FAILED` rows of `notify.email_message`
  created before `notify.log-retention.max-age-days` (1–3650, 90). `QUEUED` and `SENDING` rows are
  delivery work and stay at any age. It runs like core's retention types: dry-run until
  `notify.log-retention.dry-run` is off; oldest first in batches of core's `retention.batch-size`,
  at most `retention.max-batches` (the `retention.` settings prefix), each batch its own `TenantTx`
  through `email_message_ended` (migration `0003`), `FOR UPDATE SKIP LOCKED` when armed; no
  statement counts the table; a delete publishes nothing. The metric `kn.retention.rows`
  (`type`, `outcome`) counts the rows. An idempotent send retried after its row is gone is a new
  message.
- **`POST /internal/jobs/runs`** (`api::job_runs`, kn-protocol `job-run.v1`): core's scheduler and
  queue own every run and post it here with the internal token (`401` without a body, before
  anything else) and the run's remaining timeout. `503` until admitted or while a dependency is
  down (core retries); `400` `INVALID_PAYLOAD`, `UNKNOWN_JOB_TYPE` or `PARAMETERS_INVALID` (the
  type takes `{}`); `404 TENANT_NOT_FOUND` for an unknown or inactive tenant; else `200
  {output}`, the shared retention output (`dryRun`, `cutoff`, `matched`, `deleted`,
  `remaining`). The run id is the idempotency key: a retried run deletes nothing twice. On the
  split internal listener and the shared loopback in `kn serve`, like the other internal routes.
- **Tests**: `retention::it` (statuses, bounds, tenant isolation, the index) and
  `api::tests::the_port_runs_a_tenant_job_and_answers_its_output`, `a_repeated_run_id_is_safe`.

## The email step and the module tool port (spec p3/10)

[Spec p3/10](https://github.com/kelta-io/kn-dev/blob/main/specs/p3/10-email-step.md) C1–C14.
Not a security path: SMTP authentication and the vault are unchanged.

- **The tool.** `notify.email` is the package's one `flow-tools` entry (vendored
  `records/flow-tools.json`: `kind: port`, `owner: module:kn-notify`, errors
  `Notify.UnknownTemplate`, `Notify.Invalid`, `Notify.LimitExceeded`, `Port.Unavailable`). Its
  parameters are `to`, `templateKey`, `locale`, `variables` and `record` (`admission::tool`).
- **`POST /internal/flow-tools/calls`** (`tools`, `api::flow_tool_calls`, kn-protocol
  `flow-tool-call.v1`): core's engine posts one task visit (`callId`, `tenantId`, `tool`,
  `runId`, `flowId`, `actor`, `record`, `parameters`, `timeoutMs`) with the internal token
  (`401` without a body, before anything else). `503` until admitted, past `timeoutMs` (the
  whole call runs under it) or while core or the database fails; `400` `INVALID_PAYLOAD` or
  `UNKNOWN_TOOL`; `404 TENANT_NOT_FOUND` for an unknown or inactive tenant; else `200` with
  `{output: {id, status, locale}}` or `{error: {name, cause}}`. On the split internal listener and
  the shared loopback in `kn serve`, like the other internal routes.
- **The send** is `notify.send`'s render and enqueue with `source` `flow`, `idempotencyKey`
  `flow:<callId>` (a repeated visit answers its first message: no render, no count, no mail),
  `flow_run_id` the run (migration `0004`), `sent_by` the actor and `record` the parameter's
  (absent: the call's `record`; `null`: none). No principal is read: `SEND_EMAIL` gates the public
  send only (C14). A key whose returned variants have a secret variable (`tools::secret`, any
  depth) is refused before rendering, cause `secretVariable at /templateKey` (C7).
- **Errors** (`tools::refusal`): `UNKNOWN_TEMPLATE` is `Notify.UnknownTemplate`; a field refusal
  (recipient, locale, a variable, a reserved name, a secret variable) or `TEMPLATE_RENDER_FAILED`
  is `Notify.Invalid`, `cause` the codes at their pointers relative to the send (`required at
  /variables/number`), never a value; core's template read failing or timing out stays `503`.
- **The cap** `notify.flows.max-sends-per-hour` (`Values::flow_hourly_limit`, at most inherited;
  default 1000) counts `source` `flow` in the rolling hour (`store::Cap::Flow`, index
  `email_message_flow_rate`); past it the call is `Notify.LimitExceeded`, `cause` the seconds until
  the oldest counted send leaves the hour. The API cap counts `api` only; system mail is uncapped.
- **The log** serves the `flowRun` relationship (`flow-runs`) and `filter[flowRun]`.
- **Tests**: `tools::it` (replay, secret variable, the record default, the error map, core
  timeout and deadline, the cap and replays, no `SEND_EMAIL`, `filter[flowRun]`) on the
  `api::tests` stand-in, whose core serves the non-secret `case.opened` and whose flow cap is 2.

## Initial settings lifecycle

The Notify config task subscribes before loading `Settings`, then runs its authoritative initial
reload. `Settings::apply(reloaded)` does not initialize an unloaded registry. Startup admission
and `settingsLoaded` require both the actual initialized registry and completed synchronization;
a failed initial HTTP load remains unready and the supervised task retries. The real Process,
HTTP-layers and JetStream regression in `wiring/tests.rs` covers initial failure, recovery with
configured relay values, and a later configuration event without a manual test-side load.
