# kn-notify — agent guide

`kn-notify/` is a directory of the kn-dev monorepo (kn-dev spec ops/monorepo). Read the root
[`CLAUDE.md`](../CLAUDE.md) first. Git, CI and releases follow the root guide and
[`.claude/docs/ci.md`](../.claude/docs/ci.md); this file adds what is specific to kn-notify.
Paths below are relative to `kn-notify/` unless they start at the kn-dev root.
The approved behavior is [Phase 2 slice 07](../specs/p2/07-notify-minimal.md).

**Security path** (rule 10). All of `kn-notify/` is listed in the root
`.github/security-paths.yaml`, so every PR that touches it gets Craig's review and never
auto-merges.

- kn-notify is a native module on module protocol v2 (spec p4/07). Its manifest and package
  (`crates/kn-notify/module/`, a link to kn-protocol `modules/kn-notify/`) are registered by
  its own `migrate` step `seed-notify-module`; kn-core carries no copy. Message templates are
  core's (`message-templates`, read over core's internal route). kn-notify owns the runtime
  `notify` schema, delivery work stream, SMTP adapter and email log.
- Every tenant statement uses a `TenantTx` with an explicit tenant predicate. Queue one message
  and its outbox work in one transaction. Only the outbox relay publishes to NATS.
- Public handlers verify the assertion's audience/path and fresh active principal/permission.
  The module-protocol routes verify core's signed native call (below). `KN_INTERNAL_TOKEN` is
  only presented on kn-notify's own reads from core; no route accepts it. The internal listener
  is separate in split installations. No handler trusts caller-provided tenant/user headers.
- Render only through shared `kn-template`. Never serialize/log recipient, variables, rendered
  parts, credentials or SMTP error/reply text accidentally. Store only bounded allowlisted
  failure categories/status codes and static explanations.
- Active SENDING leases defer redelivery. Terminal/missing rows may ACK. Fence terminal updates
  to the claimed attempt; clear rendered parts on terminal status. SMTP delivery is at least
  once across acceptance-before-commit crashes.
- Runtime knobs are settings with actual readers, not new bootstrap variables. `serve` checks
  schema/stream/readiness; only `migrate` creates schema/streams. Shutdown shares the process
  deadline and leaves unfinished work recoverable by lease expiry.
- The SDK and core crates are path dependencies of the one kn-dev workspace: a change to
  either reaches kn-notify in the same commit. The service has no version or tag of its own; the
  root `ci.yml`'s `Images` job pushes `ghcr.io/kelta-io/kn-notify:<commit sha>` on a push to
  `main` that changed its inputs, and a platform release (`release.yml`, kn-dev spec ops/monorepo
  D8) is one kn-dev commit plus its image digests.
- Verify formatting, Clippy, tests, doctests and cargo-deny. Delivery integration
  tests use real Postgres/NATS and a local test SMTP server; acceptance uses Mailpit in both
  topologies. Never label unrun runtime checks successful.
- Docker's target cache is `sharing=locked`; refresh copied source/manifests inside that same
  locked RUN before building/copying the binary. Source labels cannot prove a stale binary.

## Browser push (P6.14, security path)

[Spec p6/14](../specs/p6/14-browser-push-alerting.md) R1–R16 and its
[enrollment amendment](../specs/p6/14-browser-enrollment-authority.md) A1–A8.

- **The push services** are core's `core_vault::web_push::provider::PROVIDERS`, three exact origins
  that enrollment, core's check and the worker share. No setting or request adds to it. Any other
  origin is `422 PUSH_PROVIDER_UNSUPPORTED` with no address in the answer. `KN_WEB_PUSH_STANDIN`
  (`<https origin>,<CA PEM path>`, test stacks only) replaces the whole list with the stand-in of
  `compose/push-stand-in.yaml`; startup exits `78` when the host of `KELTA_AUTH_ISSUER_URI` is not
  local. The stand-in's CA is trusted by its own egress client and by nothing else.
- **The key**: `GET /{slug}/api/notify/web-push-keys/{appId}` answers the current public VAPID key to
  a member whose signed connected-app claim names that app, with `notify.push.enabled` on.
- **Enrollment** (`push::api`, `platform: web`): a closed body; kn-notify checks the caller and the
  app, checks that the push service resolves to public addresses only, then forwards the caller's original
  assertion and the exact body to core's enrollment handler, which is the authority (A1–A8). kn-notify
  writes no browser row. `409 PUSH_KEY_STALE`: the app reads the key again and subscribes again.
  The list and delete routes answer only the signed member's browsers of the signed app, also while
  push is off, and never subscription material.
- **Sending** (`push::worker`, the `web` arm, beside APNs and FCM under one lease and tally): core
  opens one named enrollment revision per attempt (`core_client`, capability
  `notify.web-push-delivery`); its `404` is `CREDENTIAL_UNAVAILABLE` for that browser. `404` and `410` from the
  service delete only the revision that was sent to (`push::store::prune_web`). `429`, `5xx` and a
  service at a refused address are retried. A title and body over the transport's limit fail once.
- **What counts as a device**: `push::store::reachable` counts browser rows while the provider list is
  usable; a user with none is `SKIPPED` `NO_DESTINATION`.
- **The path** (R14): the template's `channels.push.webPath`, stored on the message (migration
  `0016_push_web_path.sql`). An empty, missing or refused result is `/`. Native devices ignore it.
- **The time to live** is `notify.push.web.ttl-seconds` (0–86400, default 3600).
- **The transport** (`push::web_push`): RFC 8291 encryption and RFC 8292 VAPID on AWS-LC, a stable
  `Topic`, bounded body and `Retry-After`, every resolved address checked, no redirects.
- **Tests**: `push::web_push::tests`, `push::worker::tests`, `push::store::tests`, `api::tests`,
  `channels::render::tests`; black-box `acceptance/api/tests/web-push.spec.ts`.

## The task-assigned notice (kn-dev spec p8/25 R19)

The module's package carries the category `record-task-assigned`, the template `record.task_assigned` (in-app and push, the route `core.app.record`) and the flow `core-record-entry-assigned` (`records/flows.json`: a record trigger on `record-entries` created or `assignee` changed; it calls `kn-notify.notify` for an assignee other than the actor). The tool takes a wire id for `recipient` and `record.id`; `notifications::route_params` fills the route's `{collection, id}` from the delivery's record. Tests: `notifications::tests::{the_record_route_takes_the_record, a_flows_wire_ids_name_the_recipient_and_the_record}`, kn-core `authz_it::notify_seed`.

## Test commands

From the kn-dev root (never the whole workspace locally; `python3 scripts/affected.py --base
origin/main` prints what a change affects). CI runs the crate as the `notify` shard of the root
`.github/workflows/ci.yml`, with Postgres and NATS.

```bash
eval "$(scripts/test-db.sh up)"   # Postgres + PgBouncer, exports DATABASE_URL
cargo fmt --all --check
cargo clippy --locked --all-targets -p kn-notify -- -D warnings
cargo nextest run --locked -p kn-notify
cargo test --locked --doc -p kn-notify
cargo deny check
docker build -f kn-notify/Dockerfile -t kn-notify .   # the image; no SSH key or token
```

## Rendering and designed mail (spec p8/45 R34, R36, R40)

[Spec p8/45](../specs/p8/45-one-authoring-system.md) part F; operators:
[`docs/runbooks/message-templates.md`](docs/runbooks/message-templates.md).

- `template` is core-metadata's `message_templates::render` under its old name, with the packaged
  mails' own tests: a send, an in-app or push part and core's preview
  (`POST /{slug}/api/message-template-previews`) render with the same functions. Change them there.
- A template may have a `body` of blocks in place of `html` and `text`. kn-notify never sees one:
  core's internal read answers the sources a body makes.
- The packaged account, report and notice mails are bodies (3.7.0). `report.delivery` (`cid:` chart,
  tables) and the pages `notify.unsubscribe.*` and `notify.stop.*` stay HTML.

## The tenant's brand in mail (spec p5/02 C17)

[Spec p5/02](../specs/p5/02-sign-in-methods.md) C17.

- Core's template read (`message-template-variants.v1`) carries `brand: {logoUrl, primaryColor}`
  (`core_client::Templates::brand`); an answer without it, from an older core, is both `null`.
- `template::Brand::checked` (core-metadata's `message_templates::render`) re-checks both before rendering, since the color lands in a CSS
  context where HTML escaping protects nothing: `logoUrl` must parse (WHATWG, `url`) as `https`
  with a host and no userinfo, at most 2048 bytes, and the serialized URL is written;
  `primaryColor` must match `^#[0-9a-f]{6}$`. A failing value becomes `null`, never an error.
- The render context has `tenant.brand.logoUrl`, `tenant.brand.primaryColor` and (spec p9/08
  R18, below) `tenant.brand.name` beside
  `tenant.name` and `tenant.slug` (`tenant` stays reserved: a caller cannot set it).
- `tenant.appUrl` (spec p6/07 C16) is `template::app_url`: `{platform.ui-base-url, else
  platform.public-base-url}/{slug}`, no trailing slash, empty when both are blank; read per render
  from the tenant's settings view (`Values::tenant_app_url`, `settings::UI_BASE_URL` in
  `PREFIXES`). A module or flow mail links into the tenant's app with it. Tests:
  `template::tests::{tenant_app_url_from_ui_base_url_else_public, app_url_empty_when_unset,
  app_url_is_reserved}`.
- The packaged identity templates (`user.invite`, `user.password_reset`,
  `user.password_changed`, `user.account_locked`, `user.account_unlocked` (spec p5/04 C10), `user.impersonation_notice` (kn-dev spec p10/14 R52: variables `openedAt`, `until`, `mode`; never names the staff user or the reason), `user.password_recovery` and `user.email_verification` (spec p5/03 C17: the self-service reset, "Reset password", and the verification mail, "Verify my email"; the link is never in a subject), `user.magic_link`, `user.portal_invite` (spec p5/10 C19), `user.mfa_enrolled`, `user.mfa_reset`, `user.mfa_locked` (spec p5/05 C12), `user.portal_signup` (spec p5/11), `user.access_granted` (kn-dev spec p9/07 R22: the linkless notice of an invitation to an org node, variables `nodeName`, `signInUrl` and optional `firstName`); kn-protocol `modules/kn-notify/` 2.11.0 (spec p6/06 C13: the port version 2; spec p6/08 C14: version 3; 2.12.0, spec p8/02 R52: push; 2.13.0, spec p9/07 R22: `user.access_granted`; 2.14.0, spec p9/08 R9: `notify.from.name` at a node; 2.15.0, kn-dev spec p9/10 R34: `notify.relay.from-address` at a node), so the crate is 2.15.0:
  `package::tests` requires the two to match) show
  the logo (a `logo` block, `alt` the tenant name) when set and color their one button (invite, reset,
  recovery, verification, sign-in link and portal invite) with it; without a brand the button is dark
  grey and there is no logo.
- Tests: `template::tests::tenant_brand_is_in_the_context`, `::an_invalid_brand_value_is_dropped`,
  `::recovery_and_verification_templates_render_the_brand`, `::portal_templates_render_the_brand`,
  `core_client::tests::template_answer_carries_the_brand`.

## The message's node (kn-dev spec p9/08 R18–R20, C12)

[Spec p9/08](../specs/p9/08-node-settings-and-branding.md) R18, R19, R20, C12.

- **The node** (`notify.email_message.org_node_id`, migration `0011`, no foreign key; `NULL` the
  root, as every message before): a public send stores the caller's `nid` (`api::Caller::org_node`,
  from the assertion's binding; a root binding is `NULL`); a port call from kn-identity's system
  call (`ports::IDENTITY`) its input `orgNode` (`admission::port_from`; the tenant's own id is
  the root). Stored as given: core answers an unknown node as the root. Any other port caller
  naming `orgNode` is `Notify.Invalid`, `unknown at /orgNode`; flow mail has no node.
- **The brand** (R18): `Api::render` passes `orgNode` on core's template read
  (`core_client::Client::templates`); `brand.name` (absent from an older core: `null`) is
  re-checked by `template::Brand::named` (1–100 characters, no control or format character) and
  is `tenant.brand.name` in the render context; `tenant.name` stays the tenant's name. The
  unsubscribe pages read the root's brand.
- **The From name** (R20, C12): at each attempt `worker::Worker::node_from_name` reads
  `notify.from.name` at a non-root message's node from core's `GET
  /internal/settings/effective/{tenantId}?orgNode=…&key=notify.from.name`
  (`core_client::Client::from_name_at`, internal token, `notify.core-call.timeout-ms`); a `null`
  there is the root's name. A root message reads kn-notify's own view, as before. A failed read
  fails the attempt `TENANT_UNAVAILABLE` (`delivery::Failure::SettingsUnavailable`), retried
  with backoff; the relay is not contacted. A port v2 `fromName` wins (no read).
- **The From address** ([spec p9/10](../specs/p9/10-custom-domains.md) R34, C13): only through
  the tenant's own relay (`settings::Relay::tenant()` set). There `worker::Worker::node_from_address`
  reads `notify.relay.from-address` (scopes `tenant` and `org-node`, not node-admin editable) at a
  non-root message's node the same way (`core_client::Client::relay_from_address_at`: at most 254
  characters, an `@`, no control character); the node's effective value falls back to its
  ancestors, then the tenant's. A `null` there is no address: `RELAY_NOT_CONFIGURED`, as at the
  root. A failed read retries the attempt as for the name. A port `fromAddress` header wins (no
  read). With the platform relay nothing is read: the address stays `notify.from.address`
  (spec p5/12 C10); the tenant's relay decides which senders it accepts.
- **Tests**: `settings::tests::{from_name_takes_the_org_node_scope,
  relay_from_address_takes_the_org_node_scope}`,
  `template::tests::brand_name_is_in_the_context`,
  `core_client::tests::{template_answer_carries_the_brand, from_name_at_reads_the_effective_route}`,
  `api::tests::public_send_takes_the_callers_node`, `ports::it::{identity_port_call_takes_its_node,
  stores_the_node_as_given, a_module_port_call_cannot_name_a_node}` (the stand-in core's
  `node.notice` template answers a brand name at a named node), `worker::tests::{
  from_name_at_the_messages_node, a_failed_read_retries_the_attempt,
  a_root_message_reads_its_own_view, from_name_header_still_wins,
  from_address_at_the_messages_node, the_platform_relay_keeps_its_address}` (a stand-in effective
  route; the address test sends through `test_smtp::Relay`, which records `MAIL FROM` and the
  `From:` line), `core_client::tests::relay_from_address_at_reads_the_effective_route`.

## SMTP authentication through the vault (spec p3/05, security path)

[Spec p3/05](../specs/p3/05-credentials-vault.md) C14,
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
- **`POST /modules/kn-notify/credential-tests/smtp-login`** (core's `smtp-login` test, spec
  p4/07 C23): a platform-scope native call (`scope: platform`), or since spec p5/12 C11 a tenant
  call that tests against that tenant's relay (below); `503` until admitted. The request (`credentialType: smtp-login`, `properties.host`,
  `properties.username`, `secret.password`, `timeoutMs` 1000–30000) is checked against the
  `smtp-login` bounds of `records/credential-types.json`; a bad one is `400 INVALID_PAYLOAD` with a static detail. With
  `notify.smtp.tls` `none` it answers `TLS_REQUIRED` without connecting; else it connects to
  `properties.host` on `notify.smtp.port` with the TLS rules above, EHLO, AUTH, NOOP, QUIT within
  `timeoutMs`. Answer `200 {status, code, durationMs}` with `Cache-Control: no-store`: `OK`,
  `TLS_REQUIRED`, `UNREACHABLE`, `TIMEOUT`, `TLS_FAILED`, `REJECTED` (`535`),
  `UNEXPECTED_ANSWER`. Neither body nor relay reply text is logged or answered.
- **Contracts in place** (`crates/kn-notify/module` is a link to kn-protocol `modules/kn-notify/`,
  kn-dev spec ops/monorepo D6: `kn-module.json` and `kn-package.json` are read there; `package.rs`
  reads each file of the package document): `package.json`,
  `platform/setting-definitions.json` (`guard: true` on `notify.smtp.host`, `.port`, `.tls`,
  `.credential`; the credential's `x-kn-ref` to `platform-credentials`),
  `records/credential-types.json` (`smtp-login`: `host` binding and `username` properties,
  `password` secret; `credential_types.rs`), `records/job-types.json` and
  `records/scheduled-jobs.json` (spec p3/04), `records/flow-tools.json` (spec p3/10) and
  `routes.json`. There is one copy of each file.
- **Tests**: `delivery::it` (vault auth, `tls none`, STARTTLS not offered, bad certificate,
  core timeout, refusal codes, rotated secret) and `credential_test::it` run against the
  in-process relay and vault stand-in of `src/test_smtp.rs` with the test-only CA and
  `localhost` certificate in `tests/fixtures/*.test-only.pem`.

## The tenant's own relay (spec p5/12, security path)

[Spec p5/12](https://github.com/kelta-io/kn-dev/blob/main/specs/p5/12-tenant-mail-relay.md).
`src/smtp/tenant.rs`, `core_client::relay_login` and the tenant branch of the credential-test
handler are security paths: CODEOWNERS review.

- **Settings** (tenant scope, `MANAGE_EMAIL_RELAY`, `guard: true`): `notify.relay.host`, `.port`
  (587), `.tls` (`starttls`|`tls`, no `none`), `.credential` (a tenant `smtp-login` key) and
  `.from-address`; the platform's `notify.relay.allowed-ports` (`[465, 587, 2525]`). A tenant has
  its own relay exactly when `notify.relay.host` is set (`Values::relay`, `Relay::tenant()`);
  the relay is chosen per attempt from the values then in effect (`ConfigChanged`, rule 3) and a
  tenant relay failure never falls back to the platform relay.
- **An attempt** (`smtp::deliver` → `tenant::attempt`), in order: no `from-address` is
  `RELAY_NOT_CONFIGURED`; a port outside `allowed-ports` is `DESTINATION_BLOCKED` before the
  vault; then core's `notify.relay` read (`POST /internal/vault/capabilities/notify.relay/reads`,
  body `{tenantId}` only: core picks the credential and checks the host binding; a `422` is
  permanent with its code, a timeout or `5xx` transient `CREDENTIAL_UNAVAILABLE`); then the TCP
  connection through kn-egress `connect_tcp` under the `net.egress.*` policy (refused:
  `DESTINATION_BLOCKED`; failed: `CONNECTION_FAILED`); TLS as on the platform relay (STARTTLS
  required, certificate verified against the host); AUTH PLAIN/LOGIN, where `535` or no offered
  mechanism is `RELAY_AUTH_REJECTED`; no AUTH without a credential. No relay reply text is
  stored or logged. An egress client that cannot be built fails `TLS_FAILED`.
- **The log and metrics**: `notify.email_message.relay` (migration `0006`, `platform`|`tenant`,
  the last attempt's) is the log's `relay` with `filter[relay]`; `notify_delivery_seconds` and
  `notify_delivery_failures_total` carry the label `relay`.
- **The credential test for a tenant** (`credential_test::run_tenant`): reads that tenant's
  `notify.relay.port` and `.tls`, checks the port against `allowed-ports`, and connects through
  egress like delivery (`DESTINATION_BLOCKED` for a refused port or address).
- **Tests**: `delivery::it::tenant_relay_*`, `relay_is_chosen_per_attempt`,
  `a_tenant_relay_failure_never_uses_the_platform_relay`, `a_core_timeout_on_the_relay_read_is_transient`,
  `a_relay_read_refusal_is_permanent_with_its_code`, `no_auth_without_a_credential`,
  `relay_offering_no_auth_is_auth_rejected`, `last_error_holds_no_reply_text`;
  `credential_test::it::tenant_scope_reads_the_tenant_port_and_tls`;
  `settings::tests::relay_values_follow_config_changed`;
  `email_log::tests::email_messages_filter_by_relay`.
- **The page** (spec p5/12 C13, Annex B): the package's `records/ui-routes.json`, `ui-views.json`
  and `ui-messages.json` seed the setup view `kn-notify.email-relay` (`/m/kn-notify/email-relay`,
  hub category `administration`): the `email` settings, a button to `core.credentials` for the
  `smtp-login` login, and kn-shell's block `kn.email-test-send`, which sends `notify.relay_test`.
  kn-protocol's `notify-contract.test.mjs` and kn-core's
  `core_modules::package::tests::a_distribution_package_seeds_its_setup_view` check the rows.

## Suppression, one-click unsubscribe and SES feedback (spec p5/13, security path)

[Spec p5/13](../specs/p5/13-suppression-unsubscribe-feedback.md); operators:
[`docs/runbooks/feedback.md`](docs/runbooks/feedback.md). `src/unsubscribe/` (the token and the
pages) and `src/feedback/` (the route that uses kn-sdk-rust's SNS verifier `kn-sns`) are security paths: CODEOWNERS review.

- **The list** is core's system collection `email-suppressions` (address lower case, unique;
  reason `UNSUBSCRIBE`|`BOUNCE`|`COMPLAINT`|`MANUAL`). kn-notify reads and writes it only through
  core's internal module-record routes (`core_client::suppression`, `::suppress`: `POST
  /internal/tenants/{id}/module-records/email-suppressions/lookups|upserts`, internal token,
  `notify.core-call.timeout-ms`). A `BOUNCE` upsert widens another reason; nothing else changes an
  entry.
- **The check** (`api::suppression`, in every send path: API, port, action) runs after the render:
  core's template answer carries `transactional` (default true); bulk is `!transactional`.
  `Reason::stops(bulk)`: `BOUNCE` stops all mail, the others bulk only. A stopped message is stored
  `SUPPRESSED` (migration `0007`: `suppression_reason`, `bulk`), `attempts` 0, no bodies, no outbox
  event, answered `201` (port and action output `status: SUPPRESSED`) and counted toward the caps.
  A failed lookup is `503`. Retention deletes `SUPPRESSED` rows like `SENT` and `FAILED`.
- **The headers** (`smtp::prepare`): a bulk attempt gets `List-Unsubscribe: <{public base}/{slug}/
  notify/unsubscribe?t=…>` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click`; the token is
  minted per attempt (`worker`, `delivery::unsubscribe_link`), never stored. A blank
  `platform.public-base-url` fails `UNSUBSCRIBE_NOT_CONFIGURED` (permanent); a failed tenant read
  `TENANT_UNAVAILABLE` (retried).
- **The token** (`unsubscribe::token`): AES-256-GCM-SIV under `FieldKeys::unsubscribe_token_key`
  (HKDF of the ring's master, salt `kn-notify/unsubscribe/v1`, info `token-key`), random 12-byte
  nonce, AAD `kn-notify/unsubscribe/v1`; `base64url(1 ‖ kid(8) ‖ nonce ‖ sealed)`, at most 460
  characters. It names the tenant, the message and the address; any failure to open is invalid.
  Version 2 stops one report schedule (Report deliveries below).
  `cli::read_split` and `kn serve` pass the ring (`Arc<FieldKeys>`) to `service`.
- **`GET`/`HEAD`/`POST /{slug}/notify/unsubscribe?t=`** (`unsubscribe::page`, `::unsubscribe`;
  edge route `notify.unsubscribe`, `auth: public`, profile `notify-page`): the tid-only assertion,
  then an `ACTIVE` tenant of the path's slug, then a token of that tenant. `GET`/`HEAD` never write;
  any `POST` (≤ 4096 bytes, else an empty `413`) upserts `UNSUBSCRIBE`. Pages: the tenant's
  `notify.unsubscribe.{confirm,done,invalid,unavailable}` templates in the `Accept-Language`
  variant, the subject text-escaped, the HTML through `sanitize`'s allowlist (html5ever's tokenizer, D19), else the
  fixed English page; `400` invalid, `503` + `Retry-After: 60` unavailable. kn-notify sets every
  page header itself, the CSP's `form-action` built from the public base (`headers`).
- **`POST /{slug}/notify/ses-feedback`** (`feedback::ses_feedback`; edge route
  `notify.ses-feedback`, `auth: public`): empty answers. In order: ≤ 512 KiB (`413`), the SNS shape
  (`400`), the tenant's `notify.feedback.ses.topic-arns` (`403`), the signature version against
  `min-signature-version`, the timestamp within `max-age-seconds` (and ≤ 300 s ahead), the
  `SigningCertURL` (`kn_sns::cert_url`: `https`, a `cert-hosts` entry, `{region}` one label, path
  `/SimpleNotificationService-*.pem`), each `403` before any fetch; then the certificate
  (`kn_sns::Verifier`, built by `feedback::verifier`: fetched through kn-egress under the platform
  `net.egress.*` policy, ≤ 16 KiB, single flight, at most 4 fetches at once and 1 per tenant (the
  fetch scope; `503` beyond), 32 entries keyed by URL and `cert-subjects`, a failure remembered
  60 s; the chain
  to kn-notify's roots (webpki plus `KN_TLS_EXTRA_CA_FILE`), a SAN DNS name of `cert-subjects`,
  RSA ≥ 2048) and the signature (`403`). Steps 1–6 are kn-sdk-rust's `kn-sns` (kn-dev spec p6/05
  C17, C18): `feedback/` builds a `kn_sns::Policy` from the tenant's settings per request and maps
  each `kn_sns::Refusal` to its outcome label. Then: a `SubscriptionConfirmation` fetches its checked
  `SubscribeURL` once; an `UnsubscribeConfirmation` is logged; a `Notification` upserts each
  permanent-bounce recipient `BOUNCE` and each complaint recipient (not `not-spam`) `COMPLAINT`
  (`parse_event`: at most 100, valid addresses only). A failed upsert is `503` + `Retry-After: 1`.
- **Metrics**: `notify_unsubscribe_requests_total{method, outcome}`,
  `notify_feedback_messages_total{type, outcome}`, `notify_messages_total{status="SUPPRESSED"}`.
  No label or log line carries a tenant, an address, a topic or a token.
- **Tests**: `unsubscribe::token::tests`, `unsubscribe::tests` (headers, locale, fixed page,
  escaping, sanitizing, `503`, no logged address or token), `kn_sns::cert_url::tests`,
  `kn_sns::signature::tests` and `kn_sns::tests` (in kn-sdk-rust: fixture-signed v1/v2 vectors with
  the test-only `tests/fixtures/sns-*.test-only.pem` chain, key length, chain, subject, the cache,
  the step order, the `SubscribeURL` rule), `feedback::tests`, `delivery::tests::bulk_without_public_base_url_fails_unsubscribe_not_configured`,
  `smtp::tests::bulk_mail_carries_one_click_unsubscribe`, `tools::it::suppressed_send_outputs_suppressed`,
  `ports::it::suppressed_sends_count_toward_the_module_cap`, `settings::tests::feedback_settings_definitions`,
  `metrics::tests::no_tenant_or_address_label`. The `api::tests` stand-in core serves the two
  module-record routes, the bulk template `news.weekly` and the page templates. The black-box cases
  are `acceptance/platform-modules/tests/{suppression,ses-feedback}.spec.ts`.

## Email log retention (spec p3/04, p4/07)

[Spec p3/04](../specs/p3/04-retention.md) C14, C15.

- **The job type.** `notify.email-log.retention` (`src/retention.rs`,
  `records/job-types.json` through the link, owner `module:kn-notify`; seeded row `email-log-retention`, 04:07 UTC,
  in `records/scheduled-jobs.json`) deletes `SENT`, `FAILED` and `SUPPRESSED` rows of `notify.email_message`
  created before `notify.log-retention.max-age-days` (1–3650, 90). `QUEUED` and `SENDING` rows are
  delivery work and stay at any age. It runs like core's retention types: dry-run until
  `notify.log-retention.dry-run` is off; oldest first in batches of core's `retention.batch-size`,
  at most `retention.max-batches` (the `retention.` settings prefix), each batch its own `TenantTx`
  through `email_message_ended` (migration `0003`), `FOR UPDATE SKIP LOCKED` when armed; no
  statement counts the table; a delete publishes nothing. The metric `kn.retention.rows`
  (`type`, `outcome`) counts the rows. An idempotent send retried after its row is gone is a new
  message.
- **`POST /modules/kn-notify/jobs/email-log.retention`** (`api::job_retention`, kn-protocol
  `job-call.v1`, the manifest's job `email-log.retention`): core's scheduler and queue own every
  run and send it as a signed native call, `Idempotency-Key` the run id. `503` until admitted or
  while a dependency is down (core retries); `400 INVALID_PAYLOAD` for another body, a key other
  than `runId` or parameters other than `{}`; `401` for a tenant that is unknown or not active;
  else `200 {output}`, the shared retention output (`dryRun`, `cutoff`, `matched`, `deleted`,
  `remaining`). The cutoff is the call's `dueAt` less the window (`retention::cutoff`), never the
  time an attempt arrives, so every attempt of a run selects against one instant and a repeat
  with nothing left to delete answers the first body exactly (the kit's `job.idempotent`). A
  retried run deletes nothing twice; an armed repeat after a delete answers `deleted: 0`.
- **Tests**: `retention::it` (statuses, bounds, tenant isolation, the index,
  `the_cutoff_is_the_due_time_less_the_window`) and `api::tests::the_job_route_runs_retention`,
  `a_repeated_run_id_is_safe`, `a_repeated_run_id_answers_the_same_output`.

## The email action (spec p3/10, p4/07)

[Spec p3/10](../specs/p3/10-email-step.md) C1–C14.
Not a security path: SMTP authentication and the vault are unchanged.

- **The action.** `email` is the manifest's one action (`runtime: native`; the flow tool
  `kn-notify.email` in `records/flow-tools.json`, errors `Notify.UnknownTemplate`,
  `Notify.Invalid`, `Notify.LimitExceeded`, `Port.Unavailable`). Its parameters are `to`,
  `templateKey`, `locale`, `variables` and `record` (`admission::tool`).
- **`POST /modules/kn-notify/actions/email`** (`tools`, `api::action_email`, kn-protocol
  `action-call.v1`): core's engine sends one task visit (`callId`, `visitId`, `action`, `runId`,
  `flowId`, `step`, `attempt`, `record`, `parameters`, `settings`, `timeoutMs`) as a signed
  native call. `503` until admitted, past `timeoutMs` (the whole call runs under it) or while
  core or the database fails; `400 INVALID_PAYLOAD` for another body or action; `401` for a
  tenant that is unknown or not active; else `200` with `{output: {id, status, locale}}` or
  `{error: {name, cause}}`. `sent_by` is the `caller` claim's user.
- **The send** is `notify.send`'s render and enqueue with `source` `flow`, `idempotencyKey`
  `flow:<visitId>` (a repeated visit answers its first message: no render, no count, no mail),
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
- **Tests**: `tools::it` (a retried visit, `sent_by`, secret variable, the record default, the error map, core
  timeout and deadline, the cap and replays, no `SEND_EMAIL`, `filter[flowRun]`) on the
  `api::tests` stand-in, whose core serves the non-secret `case.opened` and whose flow cap is 2.

## Core's signed calls (spec p4/07, security path)

[Spec p4/07](../specs/p4/07-ports-notify.md) C15, C18,
C22, C24, C27. `src/module_calls.rs` and `src/ports.rs` are security paths: CODEOWNERS review.

- **Routes** (`api::modules`, under `module_calls::BASE_PATH` `/modules/kn-notify`, on the split
  internal listener and the shared loopback in `kn serve`): `GET /health`, `POST /actions/email`,
  `POST /jobs/email-log.retention`, `POST /ports/kn-notify.send/send` and
  `POST /credential-tests/smtp-login`. No `/internal/**` route is served.
- **Verification** (`module_calls::Calls`): a `kn-module-call+jwt` signed by core's
  `module-call` ring, audience the native base `kn-native://kn-notify`, issuer
  `{platform.public-base-url}/api/modules`. `admit` runs M1–M3 from the headers, so a refused
  call reads no body; `verify` runs kn-jose's M1–M14 (htm, htu below the native base,
  `body_sha256`, `hct`, `idk`, no `Kn-Access-Token`, the `jti` replay guard), then the rest of
  M13: the tenant is `ACTIVE` with the claim's slug, or the call is the platform-scope credential
  test. A refusal is `401` with no body, or `503` with `Retry-After: 1` while the keys or the
  issuer cannot be read.
- **Keys**: core's `GET /internal/modules/module-call-jwks` (internal token, 5 s deadline),
  cached by kn-jose's `JwksCache`: an unknown `kid` refetches at most once per 10 s. The
  `ConfigChanged` handler of `module-signing-keys` (`wiring::config_task`) refetches at once; the
  new set replaces the old. Nothing fetches them before the first call or the first reload, and
  a failed reload fails nothing, so readiness never waits on the keys.
- **`KN_NOTIFY_MODULE_CALL_JWKS_URL`** (kn-dev spec p4/15 C6, optional): another address of the
  key set, read with the same internal token, deadline, cap and no redirect
  (`core_client::Client::with_module_call_jwks`). Set, core's own calls are refused, and serve logs
  one `warn` naming the variable, never its value (`Config::warnings`). Only the Phase 4 gate's
  `kn-notify-conformance` replica sets it, to the conformance kit's
  `/internal/modules/module-call-jwks`; no install does. Test:
  `config::tests::module_call_jwks_url_defaults_to_core_and_warns_when_set`,
  `core_client::tests::module_call_jwks_reads_the_override_when_set`.
- **The port `kn-notify.send` v1** (`ports`, kn-protocol `port-call.v1`): core's broker sends
  `{callId, port, version, op, input, caller, timeoutMs}` with `Idempotency-Key` the `callId`.
  A `system` caller (the claim's `user_type` `SYSTEM`, `sub` its module id) sends as its module
  id, secrets allowed, uncapped. Any other caller sends as `source` `module` with `module` its
  id (migration `0005`, `filter[module]`), `sentBy` its principal; a template with a secret
  variable is `Notify.Invalid` (`secretVariable at /templateKey`), and its mail counts toward
  `notify.modules.max-sends-per-hour` (`store::Cap::Module`, every module of the tenant
  together), past which it is `Notify.LimitExceeded`. A repeated key answers the first message
  with `replayed: true`: no render, no count, no mail. The input is never logged.
- **The port `kn-notify.send` v2** (spec p6/06 C13; kn-protocol `kn-notify.send.v2.schema.json`;
  the manifest `provides` version 2, which serves v1 calls unchanged, spec p4/07 C1). `ports::VERSION`
  is 2 and the body's `version` (the caller's `requires`) decides the input and the output.
  `admission::port(input, max, version)` takes six optional members into `admission::Headers`,
  each checked before anything is stored (`Notify.Invalid`, `cause` the code at the member's
  pointer: `format at /inReplyTo`, `size at /references`, `format at /references/2`, `enum at
  /autoSubmitted`): `replyTo` an addr-spec; `fromName` 1–100 characters, no control character
  (it replaces `notify.from.name`); `fromAddress` an addr-spec; `inReplyTo` one msg-id
  (`admission::msg_id`: `<` 1–250 of `[!-;=?-~]` `@` 1–250 `>`); `references` 1–20 msg-ids, ≤ 998
  characters joined; `autoSubmitted` `auto-generated` (default), `auto-replied`, `no` (no header).
  `ports::from_address`: a `fromAddress` only with the tenant's own relay (`notify.relay.host`)
  and in `notify.relay.from-address`'s domain, ignoring case, else `Notify.Invalid` `cause`
  `tenantRelay at /fromAddress`; every attempt checks it again against the relay then in effect
  and fails `RELAY_NOT_CONFIGURED` (permanent) when it no longer holds. `ports::message_id`: the
  Message-ID `<{id}@{From domain}>` is fixed when a port call queues the message (v1 too, stored
  only), from `fromAddress` or the relay's From address; null without one. v2's output adds
  `messageId` (brackets included; null then). Migration `0008` stores `reply_to`, `from_name`,
  `from_address`, `in_reply_to`, `reference_ids`, `auto_submitted` and `message_id`; the worker
  passes them to `smtp::prepare_with`, which checks each again (`RELAY_PROTOCOL` on a bad stored
  value) and writes From, Reply-To, In-Reply-To, References, Auto-Submitted and the fixed
  Message-ID. The log serves `replyTo`, `fromAddress`, `autoSubmitted`; never the threading
  headers, the name or the Message-ID. Public-send and flow mail keep the defaults and derive the
  Message-ID per attempt. Tests: `ports::tests` (`send_v2_members_checked_against_their_grammar`,
  `from_address_needs_the_tenant_relay_and_its_domain`, `auto_submitted_no_sends_no_header`,
  `message_id_fixed_at_queue_and_answered`, `v1_calls_unchanged`),
  `smtp::tests::reply_headers_written`.
- **Seed** (`migrate::seed_step`, `seed-notify-module`): kn-core's `module_seed::seeder_step` over
  `package::seed_module()`; serve's startup task (`module_seed::version_check`) waits until the
  version is stored, naming `kn-notify migrate`. The step runs after `provision-notify-stream`.
  Every process that builds core's registry reads the distribution set first
  (`kn_core::module_seed::load_distribution`): `kn-notify migrate` (`cli::migrate`) and serve
  (`service`).
- **Tests**: `module_calls::tests` (M1–M13, keys and rotation, no body read on refusal, platform
  scope), `ports::it` (source, secret variables, the cap and replays, dedupe, no logged body),
  `migrate::tests::registers_its_version_and_content`, and `api::tests` (the credential test, the
  internal token opens nothing, the startup gate).

## Delivery states for the sending module (spec p6/08 C14, security path)

[Spec p6/08](../specs/p6/08-campaigns.md) C14; kn-protocol `kn-notify.send.v3.schema.json`. The
manifest `provides` `kn-notify.send` version 3 with the operations `send` (version 2's, unchanged)
and `statuses`; `ports::VERSION` is 3 and v1 and v2 calls are served as before.

- **`POST /modules/kn-notify/ports/kn-notify.send/statuses`** (`api::port_statuses`,
  `ports::statuses`): the same signed native call as `send` (`port-call.v1`, `op: statuses`,
  `version` 3 or later, else `400 INVALID_PAYLOAD`). Input `{ids}`: 1–200 distinct UUIDs
  (`ports::status_ids`; else `Notify.Invalid` with `cause` `required at /ids`, `size at /ids`,
  `unique at /ids`, `format at /ids/<n>`, `unknown at /<member>`).
- **Only the caller's own mail**: `store::module_statuses` reads, in the call's `TenantTx`, the
  rows with those ids whose `source` is `module` and `module` the caller's id (from the body core
  signed). Every other id (another module's, system, API or flow mail, another tenant's, unknown) is
  absent. A system caller is answered no message. No cap is consumed and nothing is deduplicated.
- **Output** `{messages: [{id, status, error}]}`: `error` is `ports::error_code` of `last_error`,
  its leading `[A-Z0-9_]` code (`RELAY_REJECTED`, `ATTEMPTS_EXHAUSTED`), never the static text.
- Tests: `ports::tests::{statuses_answer_only_the_calling_modules_messages,
  statuses_of_another_tenant_are_absent, v1_and_v2_calls_unchanged, statuses_input_rules}`.

## Attachments (kn-dev spec p11/05 R20–R25, security path)

Port version 5: the operation `notify` takes `attachments`, at most five `{kind, id, name}`, of `kind` `report-file`
(version 6 adds `report-delivery`: Report deliveries below). `src/attachments.rs`.

- **Core alone names a file** (`ports.rs`): any other caller, a module included, is `Notify.Invalid`. The REST
  route, the flow actions and the other operations have no such member. `recipient` is then a user id.
- **Never bytes, never an address.** The queue, the database and the logs hold the reference only (migration
  `0017`); it goes when the delivery is over, and the email log never serves it.
- **Read for each attempt** (`worker.rs`, inside the lease renewal): `core_client` reads core's
  `GET /internal/report-files/{tenantId}/{id}/content?recipient=<user>` under
  `notify.core-call.attachment-timeout-ms`, and stops at `notify.email.max-attachment-bytes` for all files of the
  mail together. A PDF and a workbook are checked by their first bytes, a CSV for being UTF-8.
- **All or nothing.** Refused, gone, too large or not what it says: the delivery is `FAILED` `ATTACHMENT_UNAVAILABLE`, no
  mail. Core out of reach is an attempt that is tried again.
- **Email alone** carries files. The in-app row and the push of the same notice link to the report.
- `notify.message.max-bytes` still judges the words; files have their own limit (`smtp::encoded`).
- Tests: `smtp::tests::files_are_attached`, `worker::tests::files_are_read_for_each_attempt`,
  `ports::it::files_are_cores_alone_to_name`, `acceptance/automation/tests/notify-attachments.spec.ts`.

## Report deliveries (kn-dev spec p11/06 R11, R14, R17–R20, R25, security path)

Port version 6 (`ports::VERSION`): what core's scheduled reports need of `notify` and `statuses`. Migration `0018`.

- **Core's alone** (`notifications::ops::core_only`, `CoreOnly`): `address`, `stop`, `purpose`, `unlisted`, and the
  attachment kind `report-delivery`. Any other caller, and any earlier version, is `Notify.Invalid`
  `not allowed at /<member>`; REST and the flow actions have no such member.
- **`address`** in place of `recipient` or `target`: an address of nobody in the tenant. Only `email` goes there, no
  preference or daily cap applies, and it is bulk mail whatever the template says, so any suppression stops it.
- **`stop: {kind: report-schedule, id}`** is kept on the mail. Each attempt mints a link (`worker::unsubscribe`,
  `unsubscribe::token::seal_stop`) and puts it in the one-click headers and wherever the template wrote `{{ stopUrl }}`;
  until then the stored parts hold `worker::stop_marker`. A template without `stopUrl` still has the headers. Channels
  other than mail have no such link.
- **The stop token** is version 2 of the unsubscribe token: the same key, its own associated data
  (`kn-notify/stop/v2`), and inside it the tenant, the schedule, the user (or none) and the address. `GET` and `HEAD`
  only show `notify.stop.confirm`; `POST` asks core (`POST /internal/report-schedule-stops`) and shows
  `notify.stop.done`. When core does not answer `204` the page is `503`: **never** suppress the address instead, which
  would stop other mail. To a person the mail is not bulk, so an opt-out from news does not stop it; a bounce or a
  complaint does.
- **Files** of kind `report-delivery` have a `part` (`pdf`, `xlsx`, `csv`, `chart`) and are read for each attempt from
  core's `GET /internal/report-deliveries/{tenantId}/{id}/files/{part}` (`?recipient=` for a user, none for an address),
  under the rules of Attachments above. Each must be what its part is. `chart` is a PNG the HTML shows as `cid:chart`:
  `multipart/related` inside `multipart/alternative` inside `multipart/mixed` (`smtp::prepare_with`).
- **The budget** `notify.reports.max-sends-per-hour` (`Values::reports_hourly_limit`, `store::Counted::Purpose`) counts
  calls of `purpose: report-delivery` and nothing else; such a call counts in no other hourly cap. Past it:
  `Notify.LimitExceeded`, nothing stored.
- **`unlisted`** rows are in neither admin log: each query of `email_log`, `notifications::deliveries` and
  `push::store::message` has `NOT unlisted`. A new reader of a message table needs it too. Usage counts include them.
- **`statuses` with `notifications`** answers each channel's status and error code of the notifications the caller itself
  sent (`notification_send.source` and `.module`), a system caller included. Never an address or a relay's words.
- **Templates** `report.delivery` and `report.schedule_problem` (category `reports`): no subject names a figure or the
  report, no push names a figure. Every variable but the title is optional.
- Tests: `ports::it::{a_deliverys_members_are_cores_alone, mail_to_an_address_is_suppressed_as_news_is,
  statuses_of_my_notifications_only, reports_have_their_own_budget, an_unlisted_message_is_in_no_log}`,
  `unsubscribe::tests::a_stop_names_one_schedule`, `unsubscribe::token::tests::a_stop_token_round_trips_and_is_no_unsubscribe`,
  `worker::tests::a_delivery_shows_its_chart_and_its_stop`, `smtp::tests::a_shown_picture_is_related_to_the_html`,
  `package::tests::{a_report_delivery_reads_well, every_schedule_problem_says_what_to_do}`.

## Push to native Apple apps (spec p8/02 R52, R53, security path)

[Spec p8/02](../specs/p8/02-renderer-apple.md) §2.I; kn-protocol `openapi/notify/push.yaml`,
`schemas/notify/push-device.v1`, `push-message.v1`. `src/push/` is the channel; all of
kn-notify is a security path.

- **Devices** (`push::api`, `push::store`; migration `0009_push.sql`, `notify.push_device`):
  `GET`/`POST /{slug}/api/notify/push-devices`, `DELETE …/{id}`, a signed-in `ACTIVE` user's own
  devices only. A registration is `platform` `apple`, `token` (lower-case hex, 64–200),
  `environment` `production`|`sandbox`, `appId` (`<TEAMID>.<bundle id>`) and `locale`. An app id
  outside the platform setting `native.apple.app-ids` (kn-edge's definition, read through the
  `native.` prefix) and the workspace's own `notify.push.app-ids` (tenant scope, kn-dev spec p10/15
  R30 b: `Values::registration_app_ids`; the platform lists are also the platform client's redirect
  schemes, so a workspace's ids are a key of their own and extend no scheme; the sender and the vault
  still read only the platform lists) is `422 PUSH_APP_UNKNOWN`. A token is unique per tenant and app id:
  registering it again answers `200` and moves the row to the caller (`ON CONFLICT … DO UPDATE`).
  At most `push::MAX_DEVICES_PER_USER` (20) others per user, else `409 PUSH_DEVICE_LIMIT`,
  counted under an advisory lock on the user. The token is a `Secret` and never answered.
  Another user's device is `404`.
- **Sends** (`POST /{slug}/api/notify/push-messages`, `SEND_PUSH`, not setup-grade; `GET …/{id}`):
  `notify.push.enabled` (tenant, default true) off is `409 PUSH_DISABLED` before anything is read;
  the recipient is an `ACTIVE` user (`400` at `/data/relationships/recipient`); core's stored
  template renders with an empty recipient, in the request's `locale`, else the recipient's newest
  device's, else the tenant's. The title is the rendered subject, the body the text part (else the
  subject). The message (`notify.push_message`) and its ID-only work (`kn.notify.push.queued`,
  subject `kn.notify.push.queued.<tenant>`) commit in one transaction through the outbox.
- **Delivery** (`push::worker`, background task `notify push delivery`): the durable
  `kn-notify-push` on `KN_NOTIFY` (`queue::push_consumer`) claims under mail's lease, fence and
  backoff (`notify.delivery.*`). Per device: the environment's base URL (platform guard settings
  `notify.push.apns.production-url`, `.sandbox-url`, https only), the app's key from core's
  `notify.apns` capability (`core_client::Client::apns_key`, body `{appId}`, cached for the
  attempt only), one HTTP/2 `POST /3/device/{token}` (`push::apns`: reqwest with ALPN `h2` only,
  roots webpki plus `KN_TLS_EXTRA_CA_FILE`, deadline `notify.push.apns.timeout-ms`). The provider
  token (ES256, `{alg, kid}`, `{iss, iat}`) is cached per app id for 30 minutes and re-signed once
  after a `403 InvalidProviderToken`/`ExpiredProviderToken`. `410`, `400 BadDeviceToken` and
  `DeviceTokenNotForTopic` delete the device; `429`, `5xx`, a timeout or a transport failure is
  retried; anything else fails that device. A message is `SENT` when one device took it or the
  recipient has none (`delivered` counts), retried when the vault or a device failed for now, else
  `FAILED` with `lastError` `CREDENTIAL_UNAVAILABLE`, `APNS_REJECTED`, `APNS_TEMPORARY`,
  `WORKSPACE_NOT_CONFIGURED` or `ATTEMPTS_EXHAUSTED`. The title and body are cleared at a terminal
  status.
- **The payload** (`push::payload`) is `aps.alert {title, body}`, `thread-id` the template key,
  `mutable-content: 1`, `sound` and `kn: {workspace (tenant.appUrl), notificationId, route,
  params}`: never a variable or record data.
- **The credential** is kn-notify's platform type `apns` (`credential_types::APNS`: properties
  `appId` (the binding), `teamId`, `keyId`; secret `authKey`, the `.p8` PEM), one per app id.
  `push::apns::Key` has no `Debug`.
- **Tests**: `push::tests`, `push::payload::tests::carries_no_record_data_and_the_route`,
  `push::apns::tests::{sends_with_token_auth_and_timeout, prunes_on_410_unregistered,
  the_key_is_a_secret_never_logged}` (an in-process HTTP/2 TLS stand-in), `push::api::tests`,
  `push::worker::tests`, DB tests `push::store::tests` and
  `api::tests::tenant_setting_off_sends_nothing`; black-box `acceptance/api/tests/push-devices.spec.ts`.

## Initial settings lifecycle

The Notify config task subscribes before loading `Settings`, then runs its authoritative initial
reload. `Settings::apply(reloaded)` does not initialize an unloaded registry. Startup admission
and `settingsLoaded` require both the actual initialized registry and completed synchronization;
a failed initial HTTP load remains unready and the supervised task retries. The real Process,
HTTP-layers and JetStream regression in `wiring/tests.rs` covers initial failure, recovery with
configured relay values, and a later configuration event without a manual test-side load.

## Agent tiers, delegated reads and operation plans (kn-dev spec p8/06, security path)

[Spec p8/06](../specs/p8/06-mcp-admin-read-plan.md) R1, R5(e), R8, R12, R15.

- **Tiers.** `api::AGENT_TIERS` lists each tiered public route with its `operationId`, tier and
  contract path: `listEmailMessages`, `getEmailMessage`, `getPushMessage` `read`;
  `sendEmailMessage`, `sendPushMessage` `plan`. The push-device routes are `never` and absent.
  `api::tests::agent_tier_matches_the_contract` checks it against kn-protocol
  `generated/agent-operations.json` and the route-table snapshot.
- **Delegated requests** (`amr` `delegated`) reach only a `read`-tier route: `api::caller_with`
  refuses every other route `403`, and decides a read on core's via-keyed meet
  (`core_client::Client::principal_via`, `GET /internal/principals/{t}/{u}?via=<act.sub>`; an
  unknown install is `403`); a `GET`/`HEAD` passes on `readOnlySystemPermissions` too. Before
  p8/06 a delegated token reached `caller_with` and was decided on the raw profile, so a delegated
  `POST email-messages` sent mail once core's meet held `SEND_EMAIL` (finding N7).
- **The plan gate** (`operation_plans::gate`, a route layer on `api::public`): a delegated request
  to a `plan`-tier route is `403 OPERATION_NEEDS_APPROVAL` with `meta.operation`, before the
  handler. A request with `Kn-Operation-Plan` on one (an `ACTIVE` tenant of the path's slug)
  reserves its request digest (`kn_service::operation_plan`, the contract path as `pathTemplate`)
  with core (`Client::reserve_plan`: `204`, or `409 PLAN_MISMATCH` passed through with its
  `meta.reason`), runs the handler, then reports the status and at most 20 error codes
  (`Client::plan_outcome`). The header on any other route is `409 PLAN_MISMATCH` `operation`. A
  request without the header is unchanged (R15).
- Tests: `api::tests::{agent_tier_matches_the_contract,
  a_delegated_post_email_messages_is_operation_needs_approval, a_plan_header_reserves_the_send}`
  (the last two DB tests, on the stand-in core's via and plan routes), `scans::delegated_reads_use_via`.

## Channels (kn-dev spec p10/13)

`channels.rs` reads the tenant's channel catalog, providers and categories from core's tables in a root-bound
`TenantTx` and holds the delivery vocabulary (R44). `channels/provider.rs` is provider choice (R4, R5, R7: first
enabled provider by priority then name whose per-process, per-tenant breaker is closed; a recipient-class failure
is terminal and never fails over), `channels/pace.rs` the per-provider token bucket (R8), `channels/render.rs` the
per-channel part rendering (R9-R12; push falls back to the email subject and text, no other channel does).
`destinations.rs` is the phone-number verification: a six-digit code stored as a salted SHA-256 hash, five wrong
attempts, the pending state in `notify.destination_verification` (R16). A connector provider is called through
core's `POST /internal/notify/connector-calls` (internal token, caller fixed as `kn-notify`; spec p10/16 R30 (c)
amendment), and FCM's credential is read with the capability `notify.fcm`. Still to build: fan-out and preferences,
the deliveries API, receipts, retention, the FCM client.

## Notification channels (spec p10/13, security path)

- **One send, many channels.** `notifications::send` (`POST /api/notify/notifications`, the action
  `kn-notify.notify`, the port op `notify` v4) runs in one root-bound `TenantTx` labelled
  `kn-notify:notifications`: idempotency replay (`notify.notification_send`), the source's hourly cap (R51),
  render of every channel's part, then one decision per channel in a fixed order (channel disabled,
  no template part, email suppression, preference, no provider, no destination, frequency cap, usage cap) and the
  writes: email and push through their own queues, in-app straight to `public.notification` (collapse key = one
  conditional write), sms and chat as `notify.channel_message` rows with a payload and a `kn.notify.channel.queued`
  outbox event. Every decision is a row (`SKIPPED` with a reason), none is a silent drop.
- **Pure rules** are in `notifications/plan.rs` (preference order R20, quiet hours with DST, sms units, masks) and are
  unit tested; storage is `notifications/store.rs` (usage windows under the row lock, `two_pods_share_one_window`).
- **The channel worker** (`channels/worker.rs`, consumer `kn-notify-channels`) claims a row (`channels/store.rs`: lease,
  fence, attempts), picks a provider (breaker, pace), renders the provider's `mapping` and calls
  `POST /internal/notify/connector-calls` through `core_client::connector_call` (idempotency key = delivery id).
  A recipient's refusal is terminal; a provider failure retries on the next provider. A terminal row clears its payload.
- **Receipts** (`notifications/receipts.rs`) move `SENT` to `DELIVERED` or `BOUNCED` once, from the port
  `kn-notify.deliveries` `report`. **Retention**: `inbox.retention` and `deliveries.retention` jobs
  (`notifications/retention.rs`), dry-run until armed.
- **FCM** (`push/fcm.rs`): service-account JWT grant, in-memory token cache, HTTP v1 send; the credential test is
  `POST /modules/kn-notify/credential-tests/fcm-service-account` (`credential_test::fcm`).
- **The inbox page and record events** (kn-dev spec p8/27 R13, R16, R29): the inbox page and route are core's
  (`core.inbox`, `core.app.inbox`; `INBOX_ROUTE` in `channels.rs`), the module package has none (module 3.2.0). Each
  inbox write (`inbox_write`, a collapse, `inbox-reads`) calls `notifications/events.rs` `emit`, which enqueues the
  `notifications` record event through core's `Emitter` in the writing `TenantTx`; the row is read back as core serves
  it. The send input takes `params` (string map, `api::params_from`), merged with the record's `{collection, id}` by
  `route_params`, stored on the row and carried in the push payload. `inbox-reads` answers `201`.
- **Tests**: `notifications::{tests, plan::tests, deliveries::tests, api::tests, receipts::tests}`,
  `channels::worker::tests`, `push::fcm::tests`, `credential_test::fcm::tests` (DB ones need `scripts/test-db.sh up`).
