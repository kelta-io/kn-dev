# P6.14 — Browser Web Push and consented alert delivery (security)

> **Status:** 🟡 Browser enrollment (A1–A8) and delivery (R10–R16) built; see the test map below. Alerting as the first sender (R17–R19) and the gate evidence remain. Design approved by Craig on 2026-12-25; the [delivery increment](#delivery-increment-2026-12-28) follows Q4 of [P7.04](../p7/04-push-and-media-at-the-move.md).
> **Repos:** kn-notify, kn-core (vault), kn-protocol, kn-alerting, kn-dev (acceptance).
> **Reference:** `kelta-io/kelta` at `00540fe92cdcefaa7fc14b8271222197dbc1e1c8`, `PushRepository.java`, `DevicesController` and Web Push sender; KN p8/02 R52–54 and p10/13 R39–42. The currently pinned source already has the p10/13 channel architecture with APNs and FCM; this is the remaining Web Push provider and alerting consumer, not a second notification system.

## 1. Scope

See [P6.14 signed browser enrollment authority](14-browser-enrollment-authority.md) for the exact route, proof, current-credential admission, replay and audit contract approved by Craig on 2026-12-26. Independent security-spec review checks are captured in the amendment.

`notify.push`, `alerting.availability-matcher`. Browser subscriptions are real tenant data and
must either continue with their original VAPID key or explicitly re-enroll; the converter may not
pretend that dropping those devices is a complete migration. A browser app asks for user consent,
registers its subscription, and hears an opted-in push exactly once per logical alert delivery as
far as Web Push provider ambiguity permits. Reuse `push-devices`, p10/13 providers/preferences,
delivery log, send/port, rate/cost settings, queue and account ownership.

## 2. Rules and implementation

| # | Rule | Reference and implementation |
|---|---|---|
| R1 | An administrator binds a VAPID ES256 P-256 key pair to one tenant and registered HTTPS web application, with key identifier/version, current public key and contact URI. Private key is vault-only, never returned by a registration, settings/list/snapshot, log, API response or agent tool. Read public key only for active configured app of signed tenant. | New `web-push-vapid` tenant vault credential type and specific `notify.web-push` capability patterned after `notify.apns`/`notify.fcm`; no generic private-key endpoint. Validate curve, pair match, HTTPS origin binding, contact URI, no secret field expansion. Add consent/review for credential placement and provider change. |
| R2 | A member who has granted browser permission can register `platform=web` under `POST /{slug}/api/notify/push-devices`, with app id (a tenant public web connected app or exact approved application binding), key version, `subscription` `{endpoint,p256dh,auth}` and locale. Strict closed schema; validate endpoint absolute HTTPS, default port, no userinfo/fragment, size bounds, normalized host, P-256 uncompressed EC point and 16-byte auth secret. Key/version mismatch is actionable refusal, not silent rekey. | Extend `push-device.v1`, openapi notify/push.yaml, push/api.rs; existing APNs/FCM shapes unchanged, native token required only on those discriminants. Public key read `GET /api/notify/web-push-keys/{appId}` authenticated member; disabled/unknown returns indistinguishable 404. No browser key endpoint requiring secrets or enrollment token. |
| R3 | Only signed active user may list, create or delete own devices. Registering same endpoint and app updates one binding under tenant uniqueness; movement to another signed user follows existing push registry ownership rule only with fresh valid registration. Device registration and provider delivery cannot use another tenant's app, key, endpoint, user or device identity. `GET` does not return endpoint, p256dh, auth or token, just device id/platform/app/keyVersion/locale/date. Cap devices using existing tenant/user budget. | p8/02 R52/p10/13 R39; DB migration add discriminated encrypted subscription material/version/endpoint digest, per-tenant/app endpoint unique digest, RLS. Avoid plaintext secrets in diagnostic serialization; tenant scoped storage/lookup. |
| R4 | Provider delivers RFC 8030/8291/8292 encrypted body via HTTPS using vetted Web Push crypto/library, VAPID JWT audience exactly endpoint origin, bounded JWT lifetime and contact, TTL and payload byte limit, platform-controlled timeouts. Do not send raw metadata, tokens or record values. Notification title/body and a validated tenant-app relative route from template are the only browser payload (same policy as native); service worker dedupes message id and accepts only safe same-app navigation. | Add built-in `web-push` provider for catalog `push` in p10/13; extend push worker/device dispatcher rather than parallel queue. Existing `notify.push.enabled` and provider enabled flags required. |
| R5 | Endpoint from browser is attacker-controlled; send only to reviewed Web Push provider origins (platform allowlist e.g. exact service origins; no broad wildcard or arbitrary tenant URL). DNS/IP validation/pinning at each connection, forbid local/link-local/multicast/private, metadata service, encoded IP or rebind; default HTTPS port only; no redirect following, no endpoint URL reflected/logged. Resolve before registration acceptance and validate again on send. | Reuse `kn-egress` address/host policy with exact Web Push provider set and existing TLS validation; test-only provider stand-in exposed only in isolated gate, never production bypass. No arbitrary outbound API. |
| R6 | Durable queue lease and provider idempotency/state reused. 404/410 unregistered removes only matching old device version under transaction and records terminal outcome. 429 honors bounded `Retry-After`; temporary 5xx/timeouts use existing capped backoff. Permanent invalid credentials/endpoint fail terminal with safe error code. A change in registration while old send underway cannot delete newly registered subscription. RFC 8030 Topic/message id bounds duplicate provider acceptance; retries retain the logical message id and client dedupes. Provider may accept before network failure (cannot assert globally exactly-once network delivery); record deterministic delivery and bounded retry. | `push/worker.rs`, `store`, p10/13 delivery log and preferences. A user's push preference off or opt-out blocks new enqueue/delivery under existing preference checks; disabled app/key/provider fails closed. |
| R7 | Web Push key rotation explicitly distinguishes accepting new subscriptions on current key and sending existing devices with old active key. Exporter imports legacy subscription/key binding via audited secret transfer; if key material unavailable, mark affected devices `re-enrollment-required` and prompt browser to re-register with verified user consent. No silently reassociating subscription to a different private key. Retire old key only after no eligible devices remain or reviewed decision to re-enroll. | Inventory `notify.push` migration finding key rotation invalidates subscriptions. Do not serialize key, endpoint, subscription in gate artifact. |
| R8 | Alerting adds `push` to `kn_alerting_watches.channels` and delivery channel allowed values, remains default `email`. Dispatch only for channels selected and allowed by p6/02 C11 entitlement rules, and kn-notify channel/prefs. A missing billing answer never grants paid push; tenant explicitly defines fallback channels. Use current compatible `kn-notify.send` v4 (`notification`/provider path per p10/13), fixed member identity and alerting template, `idempotencyKey=delivery.id`. No raw push endpoint in alerting. One `kn_alerting_deliveries` record per `(alert,channel)`. | p6/02 R9–R14 and C11/C12, p10/13 single-send; preserve email-only behavior when no Web Push configured. Existing notify port status result mapped to pending/sent/skipped/failed using documented accepted vs delivered semantics, no claim of arrival without provider evidence. |
| R9 | An opted-in member with browser devices gets push for a new matched episode, not repeated observation or stale imported slot. Revoked/absent devices, provider refusal, denied entitlements and disabled channel have explicit outcomes; email delivery independent. Browsers requesting a missing key show an unavailable state, no forced permission prompts. | p6/02 R7 R9 R14; client test matrix. |

## 3. Deliberate changes

- The legacy shared VAPID key becomes a tenant/app-bound versioned credential. Preserve old key in the destination only through reviewed migration custody when legally and operationally compatible; do not move unrelated tenants' keys. Existing APNs and FCM remain unchanged. Reuse p10/13 preference, delivery and provider registry rather than a new external SMS/inbox feature. The provider endpoint may be a known browser vendor; it is not a tenant-configured general web hook.
- Browser devices are not native token strings; register distinct subscription fields and never answer them. Persist protected material only as required to encrypt/deliver, retain deletion and backup lifecycle of existing device registry. Determine encryption-at-rest mechanism under p10/18 and existing vault policy before implementation; if it cannot serve Web Push device secrets, require the narrow new protected storage/rotation path in the security review.
- Publish the existing `push-devices` schema extension, key read schema, provider enum, credential type definition and generated contracts. Mark device and key-private operations as never MCP-exposed; only public key may be exposed in customer app OpenAPI. Update p10/13 provider docs and p6/02 channel list, don't mark SMS/FCM as newly completed by this slice.

## 4. Review decisions

Craig approved the recommended designs on 2026-12-25. Both decisions are approved as recommended; the exact provider origin list and key custody remain implementation/rehearsal evidence.

- Q1: confirm tenant/app-scoped versioned VAPID key, read public key only to signed active member of registered web app, and old-key continuation/re-enrollment rule. Recommend yes. Confirm approved Web Push provider origins and allow isolated provider stand-in only; no arbitrary destinations.
- Q2: use p10/13 push provider and v4 send, with separate delivery id status and existing preference/entitlement enforcement, default email. Recommend yes. Module upgrade must request only the widened capability.
- Q3: confirm source key transfer via operator-approved vault workflow vs browser re-enrollment when key provenance or custody is unverified. No irreversible source key change before cutover.

## 5. Test map

| Rules | Proposed tests |
|---|---|
| R1/R2/R7 | `kn_core::vault::web_push::tests` exact tenant/app/key binding, public/private split, malformed key, active/retiring state, no secret serialized; `acceptance/api/tests/push-devices.spec.ts` schema/discriminator, key public read denied other tenant/app, invalid subscription point/secret/url/version, missing/retired key. |
| R3/R5 | `acceptance/api/tests/web-push.spec.ts`: owner device list/delete/move, cap, distinct tenant/app same endpoint isolated, guest/service denial, no device secret response. `kn_notify::push::web_push::tests`: blocked private, metadata, userinfo, unsafe host/DNS rebind/redirect, permitted fixture host with real TLS and guarded address pin. |
| R4/R6 | HTTPS Web Push stand-in creates test P256 subscription, decrypts `aes128gcm` record and verifies ES256 VAPID JWT audience, expiry, subject, fixed payload/no secrets. Simulate 429/Retry-After, 5xx, timeout, 404/410, terminal invalid credential, concurrent registration replacement, durable restart, duplicate id and queue lease; existing APNs/FCM regressions. |
| R8/R9 | `acceptance/tenant-modules/kn-alerting/push.spec.ts`: email+push, preference/entitlement deny, fallback, missing device/key, provider failure independent, duplicate/replayed observation and imported episode no duplicate logical delivery, second tenant refused; `kn-alerting` dispatcher package/schema/conformance tests. |
| R1–R9 | Browser staging PWA with synthetic member and service-worker fixture, explicit permission, key enrollment, registration and encrypted delivery, click same-origin route, dedupe, re-enrollment flow, browser origin restrictions. Migration old-device counts/disposition and historical delivery state compared without subscription material in artifacts. |

Gate: update the Phase 6 alerting group's exact test map and add Web Push notification cases to the pinned platform gate and a separate browser/provider stand-in group as required. Formal two fresh runs on both topologies with actual current platform/module pins, no live push service calls. Review security paths in core vault, provider egress/crypto, auth, schema and module grants, then implement in a separate session.


## Foundation implementation

The registered web application is the tenant's active public authorization-code connected app.
Its immutable connected-app client id (`kca_…`) is the credential `appId`; the credential's
canonical HTTPS `origin` must match one of that app's registered redirect URI origins. The edge's
signed connected-app claim must equal `appId` for public discovery. Browser enrollment must later
bind to the same identity. The `web-push-vapid` tenant credential properties are `appId`, `origin`,
`keyVersion`, `publicKey` (65-byte uncompressed SEC1 base64url), `contact` and `state` (`current`
or `retiring`); `secret.privateKey` is a 32-byte unpadded base64url P-256 scalar. Changing the
app, origin, version or public key requires a new credential; the validator verifies the pair and
registered origin. An ambiguous current key or version is refused. Deactivate keys only after the
approved retirement/re-enrollment decision. The private key is handled only through the audited
internal `notify.web-push` capability; current lookup uses an empty secret object and the external
`web-push-keys` response contains only the app id, version and public key.

The subscription validator requires a canonical HTTPS endpoint, an exact approved provider origin,
valid P-256 DH point and 16-byte auth secret. The tested enrollment envelope binds tenant, member,
app, key version and public key, device id, registration revision and endpoint digest to the existing
vault AEAD. A retiring key still opens its existing revision; a replacement key requires new
consent. The subsequent registry increment stores revision-bound envelopes and includes their DEK
counts and rewrap in protection. The subsequent transport boundary stages DNS/address pinning,
RFC 8291 encryption and VAPID signing. Guarded worker delivery retries and revocation, client
worker, alerting channel/port upgrade and actual gate runs remain required. Public key discovery
is the only activated browser API.


## Protected registry increment

Migration `kn-notify/0014_web_push_devices.sql` extends the existing RLS `notify.push_device`
registry. Native rows still require native tokens and cannot hold browser material. Browser rows
have no token and store a tenant/app-qualified endpoint digest, a fresh enrollment revision, the
bound VAPID origin/version/public point and a protected `KV` envelope under the tenant vault DEK.
A partial unique index on `(tenant_id, app_id, web_endpoint_digest)` prevents duplicate app
endpoints. Core validates the live current key and registered app origin in the enrollment
transaction, checks the active non-service member, and locks the shared member cap and endpoint
before allocating or reusing the stable device id. A new registration, including owner movement,
seals fresh ciphertext for the exact member and revision. The native registry and protected
registry share the 20-device member cap. Exact member/app list and revocation return only safe
metadata; provider removal is fenced by the original revision. Native delivery and API listing
exclude browser rows until the public device contract and browser provider are enabled together.

The vault protection status aggregates browser rows into the tenant's vault DEK counts, including
unreadable rows. Rewrap restores the exact stored slot and reseals under the active key while
holding the row lock, preserving the enrollment revision and timestamps. The key-destruction
in-use check uses these same counts. Deleting an enrolled device removes its protected row;
unreadable rows require explicit revocation or recovery. Protection tolerates a pre-0014 or absent
notification schema, when browser rows cannot exist. No browser endpoint, DH point, auth secret,
envelope or DER key is included in protection output or public device metadata.

The internal registry has no public registration route yet. The public `platform=web` contract,
verified signed-call integration, approval of concrete provider origins, credential-use auditing
for enrollment, wiring of the guarded transport below into the worker and enrollment API, and
client and alerting integration must land before exposing registration. This increment exercises storage,
owner movement, revision fencing, native cap, tenant/app isolation and DEK rotation through the
real PostgreSQL integration fixture. The provider and production gates remain required.


## Guarded provider transport increment

The independent `kn_notify::push::web_push` boundary uses `kn-egress` for DNS/address preflight
and a fresh pinned, verified HTTPS delivery connection. Enrollment preflight performs no HTTP call.
The actual send performs its own lookup, refuses a mixed public/private result, and uses a new
client with no proxy, redirects or pooled connections. The provider policy permits HTTPS port
443, adds platform denied ranges to its mandatory reserved/private ranges, and never passes
`net.egress.allowed-hosts` exemptions to the guard. Endpoint paths are capability URLs and are
redacted from outbound request Debug. The production origin set is deliberately empty. Proposed
exact candidate origins for separate approval and provider evidence are `https://fcm.googleapis.com`,
`https://updates.push.services.mozilla.com` and `https://web.push.apple.com`; their subdomains,
other ports and arbitrary tenant origins have no implicit approval. The [Google Web Push server
codelab](https://web.dev/articles/push-notifications-server-codelab) demonstrates the returned
Google and Mozilla hosts, and the [FCM network requirements](https://firebase.google.com/docs/cloud-messaging/network-configuration)
confirm the FCM sending host. Mozilla's [VAPID guidance](https://blog.mozilla.org/services/2016/04/04/using-vapid-with-webpush/)
uses an exact audience; [Mozilla's endpoint discussion](https://bugzilla.mozilla.org/show_bug.cgi?id=1219850)
records that returned origins may change. Apple's [Web Push documentation](https://developer.apple.com/documentation/usernotifications/sending-web-push-notifications-in-web-apps-and-browsers)
describes `*.push.apple.com`; that vendor guidance alone does not establish the proposed exact
Safari origin. Obtain observed synthetic endpoints and independent approval before configuring
any candidate; wildcard entries remain prohibited. Synthetic provider origins are constructed
only by tests within the private module boundary.

The closed encrypted browser document has four fields: `messageId` (the stable logical UUID),
`title`, `body`, and `route` (a root-relative tenant-app path such as `/dashboard` or
`/facility/42`). The path grammar excludes schemes/authorities, dot segments, query, fragment,
backslash and encoded separators; browser clients must independently validate same-origin
navigation. The transport uses RFC 8291 single final record `aes128gcm` with fresh P-256 ECDH
and random salt per attempt, HKDF-SHA256 and AES-128-GCM from the existing AWS-LC provider.
The RFC 8292 VAPID ES256 JWT has the exact provider origin audience, registered contact subject,
and expiry one hour after signing. The body has a 4096-byte total cap with no raw notification
metadata or credentials. The TTL is capped at one day and the RFC 8030 Topic is derived from the
stable logical UUID (22 base64url characters). 200–202 represent provider acceptance, 404/410
require revision-fenced removal, 429/5xx return a retry delay bounded to one hour, and network
unreachability/timeouts can be retried. Redirect and other permanent refusals are terminal.
The headers-only guarded send returns status and Retry-After without polling an opaque response
body, including an oversized announced body on a 201 or 429. No response body, authorization
token, endpoint, DH point or auth secret is surfaced as a result.

Test coverage includes the [RFC 8291 Appendix A](https://www.rfc-editor.org/rfc/rfc8291) public
interoperability vector, independent HMAC receiver derivation and ciphertext decryption checks,
ES256 signature/audience/expiry verification, exact origin and address-denial tests including
mixed-rebinding DNS answers, immutable topic and redacted request, and local TLS egress tests
for preflight/fresh lookup/no redirect. No live provider calls are required. The actual Web Push
worker, core audited device opening/enrollment call, public `platform=web` contracts, signed
member/app and preferences/entitlement integration, and real HTTPS Web Push stand-in end-to-end
acceptance remain pending. No provider is enabled and public enrollment remains refused.


## Signed device API admission increment

The `push-device.v1` request and response contract now has a closed `web` discriminant. A web
registration requires the connected app id, key version, locale, and subscription endpoint, P-256
point and auth secret; native token and environment are refused on this discriminant. The parser
checks the subscription shape without granting any destination authority. The HTTP admission path
uses the existing request-bound edge assertion, fresh Core principal and tenant lookup, the signed
app claim and an active human member check in the tenant transaction. It uses the platform provider
policy and denied ranges; with the production provider origin set empty all structurally valid
registrations by the matching app return `409 PUSH_DISABLED`. Even approving an origin does not
enable enrollment writes in this increment. The staged route can validate guarded DNS and current
key version when review later enables origins, but cannot call the protected enrollment registry.

The list and consent-withdrawal routes now include only the exact signed member and connected app's
browser metadata. The response has device id, platform, app id, key version, locale and timestamps.
Neither an OIDC caller without a signed app claim nor a different app or tenant can see or revoke
the protected browser row. Revocation remains possible while provider delivery is disabled. Native
listing, enrollment and dispatch retain their existing behavior. The protected enrollment call,
independent Core validation of the signed request across service boundaries, and key-use audit must
land after the narrow trust design is reviewed; this increment does not authorize a new internal
write endpoint. Runtime activation and the provider/browser gate are pending.

Local regression coverage exercises the strict request and metadata schemas, malformed subscription
fields, provider-default denial, native registration and delivery, and the existing synthetic
provider crypto, address and retry cases. The signed HTTP test uses a real isolated PostgreSQL
fixture with an intentionally unreadable browser envelope: the exact member/app receives only safe
metadata and can revoke that row without opening it. Wrong app, tenant, guest, request method,
inactive member, service and same-tenant peer cases are refused, and a staged POST leaves the
registry unchanged. This is local evidence; the required production gate has not run.


## Delivery increment (2026-12-28)

What the increment adds to the enrollment writes (the [enrollment amendment](14-browser-enrollment-authority.md),
A1–A8): sending, the payload's route, the stand-in, and alerting as the first sender. The choice of push
services is Q4 of [P7.04](../p7/04-push-and-media-at-the-move.md). R10–R19 refine R4–R9; where they
differ, these win.

| # | Rule | Implementation |
|---|---|---|
| R10 | **A browser counts as a device.** The send pipeline's "has the user a push device" (p10/13 R17) counts browser rows when Web Push is usable: `notify.push.enabled` is on and the provider list is not empty. A user whose only devices are browsers gets a push; one with none gets `SKIPPED` `NO_DESTINATION`. | Today `push::store::devices` leaves browser rows out. The listing API keeps its per-app scope. |
| R11 | **One worker, one queue.** `kn-notify-push` sends to browser devices beside Apple and Android ones, under the same lease, fence, backoff and tally. A browser device that fails for good does not fail the message for the others. `Accepted` counts as delivered to the provider, never as seen by a person. | `push/worker.rs` gains a `web` arm. `Outcome::Gone` prunes only the enrollment revision that was sent to (R6). `Outcome::Retry` feeds the tally's `retry_after`. |
| R12 | **The provider list is three exact origins** (P7.04 Q4), a reviewed constant in one place that enrollment, core's own check and the worker share. No setting, tenant value or request adds to it. A subscription at any other origin is refused with `422` `PUSH_PROVIDER_UNSUPPORTED`, which names no address. The app then says push is not available in this browser. | `core_vault::web_push::provider::PROVIDERS`. New error code in `errors.yaml`. A structurally bad subscription stays `400`. |
| R13 | **Only core opens a subscription.** For one send the worker asks core for a device it names by tenant, member, device id and revision. Core answers the opened subscription, the key's public properties and the private key as secrets, `no-store`. It answers `404` when the device, revision, member, app or key is no longer valid, or the key was deactivated. A retiring key still sends (R7). Nothing else of the row is returned, and each read counts as a use of the credential under the existing read windows (p3/05 C19). | New capability `notify.web-push-delivery` beside `notify.web-push`, behind the internal token and the internal route rules. The worker keeps both secrets for one attempt only, in `Secret<T>`. |
| R14 | **Where a tap goes.** The `push` part of a message template gains the optional `webPath`: a template source that renders to a path in the tenant's own app, such as `/items/{{ id }}`. The result must pass the transport's path rule (root-relative; no scheme, host, query, fragment, dot segment or encoded separator). An empty, missing or refused result is `/`; the message still goes. Native devices ignore it and keep `route` and `params`. | p10/13 R9: the `push` row of `notification-channels` lists `webPath`; it is stored with the push message. The browser payload's fields are unchanged: `messageId`, `title`, `body`, `route`. |
| R15 | **A push is short-lived.** The time a push service may hold a message is the setting `notify.push.web.ttl-seconds` (platform, tier, tenant; 0–86400, default 3600). A message whose title and body do not fit the transport's limit is `FAILED` once, and is not retried. | An alert that arrives hours late is noise (p6/02 C10). |
| R16 | **The stand-in replaces the real services, and cannot run in production.** The bootstrap value `KN_WEB_PUSH_STANDIN` holds one HTTPS origin and a CA file. When it is set, that origin is the **whole** provider list, so a test stack can never call a real push service. The process refuses to start (exit `78`) when it is set and the host of `KELTA_AUTH_ISSUER_URI` is not `localhost`, a loopback address, or a name under `.localhost` or `.test`. Only that origin may resolve to a private address. | This narrows R5's "never a production bypass" to a checked condition. The stand-in's CA is trusted for that origin only and joins no shared bundle. The stand-in is a small service of `compose/` on the pinned Node image: it makes subscriptions, decrypts what it receives, checks the signature, and answers `201`, `404`, `410`, `429` or `503` on request. |
| R17 | **Alerting offers push.** `push` joins the values of `kn_alerting_watches.channels` and `kn_alerting_deliveries.channel`. The default stays `["email"]`. The channel settings accept it, and their defaults stay `["email"]`: a tenant whose plan key lists push sends it, and a missing answer never does (p6/02 C11). | kn-alerting, a minor version. The upgrade adds values and drops nothing. |
| R18 | **How alerting sends it.** Email keeps the `send` operation. Push calls `notify` of `kn-notify.send` v4 with the member's id, `channels: ["push"]`, the same template key and variables, the alert as `record`, and the delivery's id as the idempotency key. The manifest requires v4. The packaged template gains a `push` part (`title`, `body`, no `webPath`) and the category of R19. The outcome comes from the one `push` delivery in the answer: `QUEUED`, `SENDING`, `SENT` or `DELIVERED` is `sent`; `NO_DESTINATION` is `skipped`, `no-device`; `PREFERENCE` is `skipped`, `preference`; `NO_PROVIDER` or `NO_TEMPLATE_PART` is `skipped`, `channel-unavailable`, and so is `CHANNEL_DISABLED`, which a send that names only `push` never gets as a delivery: it is refused whole (p10/13 R21), and the port answers `Notify.Invalid` with the cause `channelDisabled at /channels`; `FREQUENCY_CAP` is `skipped`, `frequency-cap`; `FAILED` is `failed`, `unavailable`. Every other error maps as for email, and `Notify.RecipientInactive` is `skipped`, `member-inactive`. | p6/02 C10 step 3 changes: a member without an email address still gets a push. The email and the push of one alert are separate deliveries, so one failing never stops the other. |
| R19 | **An alert is on by default for push.** The packaged template belongs to a category that the package ships, `availability-alerts`, not mandatory, not urgent, with defaults `email: true`, `push: true` and every other channel `false`. | Without it every push is `SKIPPED` `PREFERENCE`: the `push` channel's own default is off, and so are `activity` and `marketing`. A member can still turn the category off, and quiet hours hold a push until they end. |

### Deliberate limits

- A browser that has not signed up again gets nothing. That is why P7.03 adds email to such a watch.
- `sent` means the notification service took the message, as it does for email. It is no proof of arrival.
- A message is sent once one of the member's devices took it, as for native devices (p8/02). A browser
  whose push service was busy at that moment is not asked again; it is when no device took the message.
- Microsoft Edge on Windows is not served (P7.04 Q4).
- A tenant that edited the alert template keeps its own on the upgrade, without a push part or a
  category. A template with no category counts as `activity` (p10/13), whose push is off, so its push
  deliveries are `skipped`, `preference`, until an administrator puts the template in
  `availability-alerts`. It then sends the subject and the text (p10/13 R11) until it has a push part.

### Test map of the increment

| Rules | Test | Where |
|---|---|---|
| R10, R11 | `web-push.spec.ts › a member whose only device is a browser gets one push`; `› a gone browser is removed and the others still get it`; `› a busy push service is asked again when no device took the message`; `› a re-enrolled browser survives the old revision's 410` | `acceptance/api` |
| R12 | `web-push.spec.ts › a subscription at an unlisted service is 422 and stores nothing`; `provider::tests::the_list_is_three_exact_origins` | black-box; unit |
| R13 | `kn_core::authz_it::web_push::{web_push_delivery_opens_only_the_named_revision, web_push_delivery_refuses_a_deactivated_key, web_push_delivery_needs_the_internal_token}` | kn-core |
| R14 | `web-push.spec.ts › the payload carries the template's path`; `render::tests::a_bad_web_path_becomes_root` | black-box; unit |
| R15 | `web-push.spec.ts › the time to live is the setting's`; `worker::tests::an_oversized_browser_message_fails_once` | black-box; unit |
| R16 | `config::tests::{the_standin_replaces_the_list, the_standin_is_refused_on_a_public_issuer}` | unit |
| R17–R19 | `kn-alerting/push.spec.ts › an opening sends email and push once each`; `› a member with no browser is skipped as no-device and still gets email`; `› a member who turned the category off gets no push`; `› push needs the plan's channel`; `› a repeated run sends nothing twice`; module unit tests for each outcome | `acceptance/tenant-modules`; kn-alerting |

The gate runs the push cases against the stand-in on both topologies. A case that cannot reach the
stand-in fails; it is never skipped.
