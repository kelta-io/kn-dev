# P5.13 — Suppression, one-click unsubscribe and SES bounce feedback

> **Status:** ⚪ Draft (2026-11-14), for Craig's review. Phase 5 specs are not auto-approved
> (`specs/p5/README.md` → Status, Q5).
> **Security slice in part** (`specs/p5/README.md` → Security slices: the reviewer bot reviews this
> spec). Two pieces are security-relevant, and the code PRs add them to CLAUDE.md rule 10 and to
> kn-notify's CODEOWNERS (C29):
>
> - **The unsubscribe token** (C7–C9): the only authenticator of a public route that writes a
>   tenant's data, sealed with a key derived from the field-key ring. kn-notify
>   `crates/kn-notify/src/unsubscribe/`.
> - **The SNS signature verifier** (C15–C19): the only authenticator of a public route that writes a
>   tenant's data, with a certificate fetch through `kn-egress`. kn-notify
>   `crates/kn-notify/src/feedback/`.
>
> Changes to existing security paths: kn-core's internal record routes for native modules (C24),
> beside `crates/kn-core/src/edge/internal.rs`. Each code PR body names the security paths it
> touches; none auto-merges (README Q5).
>
> **Repos:** kn-notify (the check, the headers, both public routes, the token, the verifier), kn-core
> (`message-templates.transactional`, the native-module record routes), kn-protocol (kn-notify's
> package: the collection, routes, settings, templates; the schemas), kn-dev (`acceptance/platform-modules/`,
> the Phase 5 test overlays, `fixtures.sh`) · **Extractor session:** the p5/13 extractor session,
> 2026-11-14 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows the
> jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/` unless they start
with another top-level folder:

- `EUC` = `controller/EmailUnsubscribeController.java`, `SNC` = `controller/SesNotificationController.java`
- `SSV` = `security/SnsSignatureVerifier.java`, `TTS` = `service/campaign/TrackingTokenService.java`
- `DES` = `service/email/DefaultEmailService.java`, `ESR` = `repository/EmailSuppressionRepository.java`
- `CSC` = `kelta-platform/runtime/runtime-core/src/main/java/io/kelta/runtime/model/system/CommunicationSystemCollections.java`
- `MIG` = `kelta-worker/src/main/resources/db/migration/V1__baseline.sql`

## 1. Scope

Inventory rows: `notify.suppression-unsubscribe`, `notify.ses-feedback`.

kn-notify keeps a per-tenant list of addresses it must not mail, the collection `email-suppressions`
in its package. A message whose template is not transactional is checked against the list and
carries RFC 8058 one-click unsubscribe headers. A suppressed message is logged `SUPPRESSED` and
never reaches the relay. A recipient's mail client (or the recipient, through a confirmation page)
posts the link and the address joins the list. A tenant whose relay is Amazon SES (slice 12)
subscribes its bounce and complaint SNS topics to a public route; kn-notify verifies the SNS
signature and the topic, then suppresses each hard-bounced or complaining address. The slice moves
no earlier gate suite. Its 35 black-box cases are the first of the new suite
`acceptance/platform-modules/` (README → Definition of done), which the Phase 5 gate list (slice 23)
will run.

It builds on spec p2/07 (kn-notify, the email log, delivery), p3/10 (the email step, which deferred
`transactional`, the check and `SUPPRESSED` to this slice), p3/05 (the vault, `kn-egress`), p4/07
(kn-notify on module v2, native, with edge routes of its own) and p2/21 (the field-key ring).

### Terms

| Term | Meaning |
|---|---|
| suppression | One `email-suppressions` record: an address and the reason it gets no mail. |
| transactional template | A `message-templates` row with `transactional: true` (the default): mail a recipient needs because of something they did (an invite, a reset, a receipt). |
| bulk mail | Mail of a template with `transactional: false`: news, digests, reminders a recipient can decline. |
| scope of a reason | Which mail a suppression stops: `all` for `BOUNCE`, `bulk` for `UNSUBSCRIBE`, `COMPLAINT` and `MANUAL` (C3). |
| one-click link | The URL in a bulk mail's `List-Unsubscribe` header: `{platform.public-base-url}/{slug}/notify/unsubscribe?t=<token>`. |
| unsubscribe token | The sealed value `t` (C7): it names the tenant, the message and the address. |
| feedback route | `POST /{slug}/notify/ses-feedback`, where SNS posts SES's bounce and complaint events. |
| listed topic | A topic ARN in the tenant's setting `notify.feedback.ses.topic-arns`. |

### Reference findings

1. **Only flow mail with `transactional: false` is checked and gets the headers** (`DES:130-136`,
   `:150-160`; inventory note). Plain `queueEmail` (system mail, the send API) never checks the
   list (`DES:271-273`). In production no active flow step sets `transactional` (spec p3/10 finding
   8), so no mail today carries the header or is suppressed by an unsubscribe.
2. **The list** (`MIG:759-772`): `(tenant_id, email)` unique, `reason` one of `UNSUBSCRIBE`,
   `BOUNCE`, `COMPLAINT`, `MANUAL`, optional campaign. The check is case-insensitive
   (`ESR:25-30`). The system collection `email-suppressions` is read-only to the API (`CSC:149-161`);
   campaigns' admin endpoints add and remove rows (inventory `campaigns.suppressions`, `later`).
   Production: 3 rows in 1 tenant, 0 requests in 30 days.
3. **The token** (`TTS:77-102`) is `base64url(tenantId + "\n" + lower(address)) + "." +
   base64url(HMAC-SHA256(secret, "email-unsub:v1:" + payload))`: the address is readable by anyone
   who sees the URL (proxies, link scanners, logs). It never expires; the secret is one property.
4. **The pages** (`EUC:54-105`): `GET` shows a confirmation whose form posts back to the same URL
   (no `action`, so the token is not echoed); `POST` writes and says so; a bad token is `400` with
   one page; a failed write is `503`. All `no-store`, `noindex`. The wording is fixed English.
5. **The SES route** (`SNC:179-209`) verifies the SNS signature (`SSV`), then acts on
   `SubscriptionConfirmation` (fetches `SubscribeURL` if its host is an SNS host), ignores
   `UnsubscribeConfirmation` on purpose (an operator's unsubscribe must stay), and handles
   `Notification`. It answers `200` to everything, forged or not (`SNC:135-138`).
6. **No topic pin.** The controller calls `verify(envelope)` without an expected topic
   (`SNC:189`), although the verifier warns that without one "the signature checks out" means only
   "this came from AWS" (`SSV:50-58`): anyone can create a topic in their own AWS account and post
   a validly signed bounce. The tenant is then taken from the event's `mail.source` matched
   against tenants' From addresses (`SNC:236-243`), so a forged bounce naming a tenant's From
   address suppresses any address in that tenant.
7. **Events handled** (`SNC:245-272`): `Bounce` only when `bounceType` is `Permanent`; `Complaint`
   unless `complaintFeedbackType` is `not-spam` (a retraction); anything else is ignored. Only the
   identity-notification shape (`notificationType`) is read; SES's configuration-set event shape
   (`eventType`) is not.
8. **The verifier** (`SSV:59-147`): `SigningCertURL` must be `https` on
   `sns.<region>.amazonaws.com`; the certificate is fetched once per URL and cached forever in
   memory; `SignatureVersion` `2` is SHA256withRSA, anything else SHA1withRSA; no timestamp check.
9. **Usage**: `POST /api/webhooks/ses` 0 requests in 30 days; the flow-mail unsubscribe routes 0.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | Mail a recipient can decline is not sent to an address on the tenant's suppression list; the attempt is logged as suppressed, and the caller learns it was suppressed. | `DES:130-136`; spec p3/10 finding 5 |
| R2 | Mail a recipient needs (transactional) is not stopped by an unsubscribe. | `DES:130`, `:271-273` |
| R3 | Bulk mail carries `List-Unsubscribe` with one `https` URL and `List-Unsubscribe-Post: List-Unsubscribe=One-Click` (RFC 8058); no `mailto:` (no inbound address processes one). Transactional mail carries neither. | `DES:45-49`, `:150-160` |
| R4 | A `POST` of the one-click URL adds the address to the tenant's list as `UNSUBSCRIBE`. A repeat answers the same and writes nothing new. | `EUC:30-31`, `:67-84`; `ESR:33-40` |
| R5 | A `GET` of the URL never writes: it shows a confirmation page whose form posts back to the same URL without echoing the token. | `EUC:32-33`, `:54-65` |
| R6 | A bad token answers `400` with one page, whatever part failed. | `EUC:36`, `:86-89` |
| R7 | The URL's token is the only authenticator, and it binds the tenant and the address. | `TTS:20-30`, `:77-102` |
| R8 | The unsubscribe pages are never cached or indexed; a failed write answers `503` and asks to try later. | `EUC:77-81`, `:91-104` |
| R9 | A tenant's list holds one entry per address, compared without case, with a reason: `UNSUBSCRIBE`, `BOUNCE`, `COMPLAINT` or `MANUAL`. | `MIG:759-772`; `ESR:25-30` |
| R10 | A tenant reads its list; an admin adds and removes entries (removing one lets mail through again). | `CSC:149-161`; `ESR:42-52` |
| R11 | Each SNS message's signature is verified over AWS's canonical fields for its type, with the certificate fetched over `https` from an SNS host only. | `SSV:59-147` |
| R12 | A message that fails verification writes nothing. | `SNC:189-192` |
| R13 | A subscription confirmation is confirmed by fetching its `SubscribeURL`, only when that URL is an SNS host; an unsubscribe confirmation is never acted on. | `SNC:195-224` |
| R14 | A permanent bounce suppresses each bounced recipient as `BOUNCE`; a transient bounce suppresses nothing. | `SNC:248-258` |
| R15 | A complaint suppresses each complaining recipient as `COMPLAINT`, except a `not-spam` retraction. | `SNC:259-269` |
| R16 | Other SES events (delivery, …) suppress nothing. | `SNC:270-271` |

## 3. Deliberate changes

### The list and the check

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`email-suppressions` is a system collection of kn-notify's package** (kn-protocol `modules/kn-notify/package/collections/email-suppressions.json`; Annex A), `kind: data`, record history on (spec p2/30). Fields: `address` (text, format email, ≤ 254, required, unique), `reason` (picklist `UNSUBSCRIBE` \| `BOUNCE` \| `COMPLAINT` \| `MANUAL`, required, default `MANUAL`), `message` (text, the `email-messages` id an unsubscribe came from, read-only), `feedbackId` (text ≤ 200, SES's `feedbackId`, read-only), `detail` (text ≤ 100: the bounce subtype or complaint type, never an address; read-only). Read through the generic record API and the generated list view and record page (spec p2/28, p2/19), which kn-notify's package seeds and links from the setup menu beside the email log. kn-notify's package grants read, create and delete on it to the System Administrator profile, as for every packaged collection (spec p2/04); `edit` is not granted (an entry is added or removed, never changed). | yes | R9, R10. A collection gives the tenant the list view, filters, export, record history, reports and flows on it ("when an address is suppressed…") with no hand-built page (memory: admin UI is metadata). `address` unique keeps one entry per address |
| C2 | **`message-templates` gains `transactional`** (kn-core's config type and kn-protocol schema; boolean, default `true`). Every packaged template stays `true`. The send paths (the public send, `kn-notify.send`, `kn-notify.email`) have no override: a message is bulk exactly when the variant it renders is `transactional: false`. | yes | Rule 1: whether mail may be declined is a property of what it says, decided once where its wording is, not by each sender. Today's per-step `transactional` (finding 1) let one template be both. The default keeps every existing template transactional, so no mail changes until a tenant marks a template |
| C3 | **The check runs at send, in kn-notify's send transaction**, for every message (API, port, action): kn-notify asks core for the suppression of the recipient (C24, ASCII case folded) within `notify.core-call.timeout-ms`. A suppression applies by its reason's scope: `BOUNCE` stops all mail, transactional included; `UNSUBSCRIBE`, `COMPLAINT` and `MANUAL` stop bulk mail only. A stopped message is stored with status **`SUPPRESSED`**, `attempts` 0, no rendered parts and no outbox event, and the new attribute `suppressionReason` (the reason); the send answers `201` with that status (the port's and the action's output `status` too). Variables are still validated and the template still rendered first, so a bad send fails the same way whoever receives it. A core read that fails or times out fails the send as a template read does (`503`; `Module.Unavailable` for the action and port). A suppressed send counts toward the API, flow and module caps (spec p2/07, p3/10 C13, p4/07 C22) like any created message. | yes | R1, R2. `BOUNCE` stops all mail: the address does not exist, every further send bounces again and harms the relay's reputation (Q1). One check in the one send path covers every caller. Counting suppressed sends keeps the caps from becoming a probe of the list |
| C4 | **`SUPPRESSED` joins the log**: `email-messages.status` gains it (kn-protocol `openapi/notify/email-messages.yaml`, `filter[status]`), terminal, never retried; `suppressionReason` is `null` on every other status. kn-notify's `notify.email_message.status` check constraint gains the value (a migration). The activity timeline shows it as any message (spec p2/30). | yes | R1; spec p3/10 finding 5 |
| C5 | **The entry is written once.** kn-notify adds an entry through C24's upsert, matching `address` with ASCII case folded: none → a new record with the address lower-cased; one with the same reason or a narrower-scoped new reason → nothing changes; a `BOUNCE` over another reason → its `reason` becomes `BOUNCE` (and `feedbackId`, `detail` are set), since the scope widens. An admin's own create of an address already listed is the generic `409` of a unique field. | yes | R4, R9; idempotent under SNS redelivery and repeated clicks |

### One-click unsubscribe

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **The headers.** At delivery (spec p2/07 → Delivery, step 3), a bulk message gets `List-Unsubscribe: <{platform.public-base-url}/{slug}/notify/unsubscribe?t={token}>` and `List-Unsubscribe-Post: List-Unsubscribe=One-Click`, the token minted then (C7) and never stored. With `platform.public-base-url` blank the attempt fails permanently `UNSUBSCRIBE_NOT_CONFIGURED`, a new step-2 check beside `RELAY_NOT_CONFIGURED`. Transactional mail gets neither header. RFC 8058 §4 also needs a DKIM signature covering both headers: the relay signs (SES does; a tenant relay's operator configures it), and the runbook says so. | yes | R3 |
| C7 | **The token** (kn-notify `src/unsubscribe/token.rs`, a security path). Plaintext: version `1`, the tenant id (16 bytes), the message id (16 bytes), the lower-cased address (UTF-8, ≤ 254 bytes). Sealed with XChaCha20-Poly1305 (`chacha20poly1305`), a random 24-byte nonce and the associated data `kn-notify/unsubscribe/v1`. Key: HKDF-SHA256 over the field-key ring's current key (spec p2/21, `KELTA_ENCRYPTION_KEY`, which kn-notify already holds, spec p4/07 D6), info `kn-notify/unsubscribe/v1`, 32 bytes. Token: `base64url(version ‖ key id (8 bytes, the ring's id of the key used) ‖ nonce ‖ ciphertext)`, no padding, at most 460 characters. Verification picks the key by id among the ring's current and previous keys; anything else (unknown version or key id, bad length, bad base64url, failed open) is one outcome, `invalid`. A token never expires; it stops working when its key leaves the ring (the field-key runbook's rotation, which the runbook for this slice links). | no (its form); yes (no address in the URL) | R7. Sealed, not only signed: the URL travels through mail scanners, proxies and access logs, and finding 3's token showed the address to all of them. A key derived from the ring adds no secret to provision or rotate and inherits the ring's rotation (D2) |
| C8 | **`GET` and `HEAD /{slug}/notify/unsubscribe?t=…`** (kn-notify, a route of its package's `routes.json`, `auth: public`, C13). Valid token whose tenant is the edge assertion's `tid` → `200`, the confirmation page (C10): a form `<form method="post">` with no `action`, so it posts back to this URL with its query and the token is never written into the page. Anything else → `400`, the invalid page. It never writes. `HEAD` answers the same status and headers without a body. | yes | R5, R6. Mail security scanners prefetch every link |
| C9 | **`POST /{slug}/notify/unsubscribe?t=…`**. The body is read up to 4096 bytes (more is `413` with no body, nothing written) and not interpreted: RFC 8058's `List-Unsubscribe=One-Click`, the confirmation form's empty body, or anything else all unsubscribe, since the token is the authenticator and the body adds nothing. Valid token of this tenant → C5's upsert as `UNSUBSCRIBE` with `message` the token's message id → `200`, the done page (also when the address was already listed). A token of another tenant, or invalid → `400`, the invalid page, nothing written. Core's write failing or timing out (`notify.core-call.timeout-ms`) → `503` with `Retry-After: 60`, the unavailable page. Logs and metrics carry the outcome, never the address or the token. | yes | R4, R6, R8. A provider's one-click POST and a person's form post are one request; tenant binding by the slug keeps a token from writing in another tenant |
| C10 | **The pages are templates.** kn-notify's package seeds four `message-templates` keys, `kn-notify.unsubscribe.confirm`, `.done`, `.invalid` and `.unavailable` (English; variables `{}`; the reserved `tenant` is available). kn-notify reads the variant for the request's `Accept-Language` (spec p2/07's locale choice, then the tenant default) and renders a fixed document: `<title>` and `<h1>` from the `subject` (text-escaped), then the `html` part; the confirmation adds the form, whose one button is labelled with the `subject`. A tenant overrides wording and adds locales as for mail (spec p2/07 R11). If the template read fails, the page is a fixed English one with the same status. | yes | Rule 1: two tenants want this wording different, and in their recipients' language; finding 4's fixed English is the gap. Templates already have locales, tenant overrides, history and the editor, so no second copy mechanism (D3) |
| C11 | **The page headers**: `Content-Type: text/html; charset=utf-8`, `Cache-Control: no-store`, `X-Robots-Tag: noindex`, `Referrer-Policy: no-referrer` (the URL holds the token), `Content-Security-Policy: sandbox allow-forms; default-src 'none'; style-src 'unsafe-inline'; img-src data:; form-action {the page's URL without its query}; frame-ancestors 'none'; base-uri 'none'`, `X-Content-Type-Options: nosniff`. They are the response-header profile `notify-page` (spec p1/10's `edge.response-headers`), shipped as a platform record in kn-notify's package; kn-notify builds the `form-action` source itself, so its route profile is `notify-page` minus that directive. | yes | R8. A tenant's template HTML is rendered on the platform's origin: the sandbox and `default-src 'none'` keep it from running a script, and `form-action` keeps a form in it from posting anywhere but this URL |
| C12 | **No `mailto:`, no list-id, no preference centre.** One link unsubscribes from all of the tenant's bulk mail, as today. | yes | R3; finding 1. Topics and preferences have no user (0 requests) |

### The routes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **Two edge routes in kn-notify's package `routes.json`** (spec p1/10's route file, owner `kn-notify`, which already holds `/api/notify/**`; Annex A): `notify.unsubscribe` — `base: root`, `tenant: true`, path `/notify/unsubscribe`, methods `GET`, `HEAD`, `POST`, `auth: public`, profile `notify-page`, target `{service: kn-notify}`; `notify.ses-feedback` — the same with path `/notify/ses-feedback`, method `POST`, profile `api`. The edge forwards a `tid`-only assertion (spec p1/10 → `public`), so kn-notify takes the tenant from the edge, never from the body or the token alone; kn-notify verifies the assertion as on its other routes. The edge's preauth admission (`generic-ip`, spec p2/18) applies as on every request. kn-shell's page routes may not use the first page segment `notify` (kn-shell's route check, with this reason). | yes | README row 13 named these "public module routes (spec p4/06)"; that does not fit (D1). The paths are outside `/api` because neither body is JSON:API (rule 2): RFC 8058 fixes a form post, and SNS fixes a `text/plain` JSON body |

### SES feedback

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C14 | **`POST /{slug}/notify/ses-feedback`** (kn-notify `src/feedback/`, a security path). The body is read up to 524288 bytes (more is `413`). In order, each failure answering with no body: (1) the body is a JSON object with string members `Type` (`Notification`, `SubscriptionConfirmation` or `UnsubscribeConfirmation`), `MessageId`, `TopicArn`, `Message`, `Timestamp`, `SignatureVersion`, `Signature`, `SigningCertURL`, and for the two confirmations `Token` and `SubscribeURL`, else `400`; (2) `TopicArn` is a listed topic (C15), else `403`; (3) `SignatureVersion` is `1` or `2` and at least `notify.feedback.ses.min-signature-version`, else `403`; (4) `Timestamp` (RFC 3339) is at most `notify.feedback.ses.max-age-seconds` old and at most 300 s ahead, else `403`; (5) `SigningCertURL` passes C16, else `403`; (6) the signature verifies (C17), else `403`; then (7) by `Type`, C18 or C19. A step that needs the certificate comes after every check that does not. | yes | R11, R12. Steps 2–5 cost nothing, so a forged post never makes kn-notify fetch. Today's `200` to every forgery (finding 5) hid a misconfigured topic from its operator; a `403` shows in SNS's delivery logs |
| C15 | **The topic pin**: tenant setting `notify.feedback.ses.topic-arns` (kn-notify's package; scopes `tenant`; a list of at most 20 ARNs, each `^arn:aws(-[a-z]+)*:sns:[a-z0-9-]+:[0-9]{12}:[A-Za-z0-9_-]{1,256}$`, unique; default `[]`; exposure admin). An empty list refuses every message (`403`). The setting's description shows the route's URL, `{platform.public-base-url}/{slug}/notify/ses-feedback`, for the topic's HTTPS subscription; slice 12's relay page shows the setting. | yes (new) | Finding 6: a valid signature proves only that some AWS account signed. The tenant from the path plus the tenant's own topics binds a message to the tenant's own SES. No tenant is found from `mail.source` any more |
| C16 | **The certificate URL**: `https`, no user info, no query or fragment, a path matching `^/SimpleNotificationService-[A-Za-z0-9-]+\.pem$`, and a host (with its port, if any) matching an entry of the platform setting `notify.feedback.ses.cert-hosts` (platform scope; a list of at most 10 host patterns, where `*` stands for exactly one DNS label; default `["sns.*.amazonaws.com", "sns.*.amazonaws.com.cn"]`). | yes (operators) | R11; finding 8. A platform setting, not code, because the test stacks need their own fixture host (Annex B) and an operator in another AWS partition needs its host (rule 1). Only a platform admin can widen it |
| C17 | **The signature.** The certificate is fetched through `kn-egress` (its address guard: a private address needs `net.egress.allowed-hosts`, spec p3/05 C22) with the deadline `notify.feedback.ses.cert-timeout-ms` (platform, 500–30000, default 5000), no redirect, at most 16384 bytes; it must be one PEM X.509 certificate, valid now, with an RSA key of at least 2048 bits, else `403`. Each replica caches it by URL for `notify.feedback.ses.cert-cache-seconds` (platform, 60–86400, default 3600), at most 32 entries (least recently used out); a fetch failure is not cached. The string to sign is AWS's: for a `Notification`, `Message`, `MessageId`, `Subject` (only when present), `Timestamp`, `TopicArn`, `Type`; for a confirmation, `Message`, `MessageId`, `SubscribeURL`, `Timestamp`, `Token`, `TopicArn`, `Type`; each as the name, `\n`, the value, `\n`. `SignatureVersion` `1` verifies RSASSA-PKCS1-v1_5 with SHA-1, `2` with SHA-256 (`rsa`, `sha1`/`sha2` crates); `notify.feedback.ses.min-signature-version` (platform, `1` or `2`, default `2`) refuses `1`. | yes | R11; finding 8. A bounded cache instead of a forever map: a rotated AWS certificate is picked up, and a stream of distinct URLs on a listed host cannot grow memory. SHA-1 is refused by default (D4) |
| C18 | **Confirmations.** A `SubscriptionConfirmation` that passed C14 (so from a listed topic): its `SubscribeURL` must pass C16's host rule (any path, `https`); kn-notify `GET`s it through `kn-egress` with the cert deadline and no redirect. A `2xx` → `200`; a refused URL → `403`; a failed fetch → `503` (SNS redelivers the confirmation). An `UnsubscribeConfirmation` is logged and answers `200`; its `SubscribeURL` is never fetched. | yes | R13; finding 5 (an operator's unsubscribe stays). Only a listed topic can make kn-notify fetch, which today's route allowed for any topic |
| C19 | **Notifications.** `Message` is parsed as JSON (else `400`). The event type is its `notificationType` or, failing that, `eventType` (SES configuration-set event publishing). `Bounce` with `bounce.bounceType` `Permanent` → each `bounce.bouncedRecipients[].emailAddress` as `BOUNCE`, `detail` the `bounceSubType`; `Complaint` whose `complaint.complaintFeedbackType` is not `not-spam` → each `complaint.complainedRecipients[].emailAddress` as `COMPLAINT`, `detail` the feedback type; every other event, a `Transient` or `Undetermined` bounce and a `not-spam` complaint → nothing. At most 100 recipients are taken; each must be one addr-spec (spec p2/07's address grammar) or is skipped. `feedbackId` is the event's `bounce.feedbackId` or `complaint.feedbackId`. Each is upserted (C5) in the route's tenant. All written → `200`; a core write failing → `503` (SNS redelivers, and C5 makes the redelivery idempotent). Logs and metrics carry counts and outcomes, never an address. | yes | R14–R16; finding 7: tenants that publish through a configuration set get the `eventType` shape |
| C20 | **No replay ledger.** A replayed message (redelivery or a captured copy within `max-age`) upserts the same entries: C5 makes it a no-op. | no | A ledger would protect nothing a replay could change |

### Settings, metrics, contracts

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C21 | **Settings** (kn-notify's package `platform/setting-definitions.json`): `notify.feedback.ses.topic-arns` (C15), `notify.feedback.ses.cert-hosts` (C16), `notify.feedback.ses.min-signature-version`, `notify.feedback.ses.cert-timeout-ms`, `notify.feedback.ses.cert-cache-seconds` (C17) and `notify.feedback.ses.max-age-seconds` (platform, 300–604800, default 86400). Each is read when used (rule 3: kn-notify's settings layers change only through `ConfigChanged`). | yes | Rule 1 |
| C22 | **Metrics**: `notify_unsubscribe_requests_total{method, outcome}` (`confirm`, `unsubscribed`, `invalid`, `unavailable`, `too_large`), `notify_feedback_messages_total{type, outcome}` (`suppressed`, `ignored`, `confirmed`, `refused_topic`, `refused_signature`, `refused_cert`, `stale`, `invalid`, `unavailable`), `notify_messages_total`'s `status` gains `SUPPRESSED`. No label carries a tenant, an address or a topic. | no | Operability; README design call 9 keeps tenant ids out of labels |
| C23 | **kn-notify's route table snapshot** gains `GET`, `HEAD` and `POST /{slug}/notify/unsubscribe` and `POST /{slug}/notify/ses-feedback` (rule 7). | no | Rule 7 |
| C24 | **Core's internal record routes for native distribution modules** (kn-core, beside `crates/kn-core/src/edge/internal.rs`; kn-protocol `openapi/internal/module-records.yaml`; a security path): `POST /internal/tenants/{tenantId}/module-records/{collection}/lookups` (`{field, value}` → `200 {records: [...]}`, at most 10, the value compared with ASCII case folded on a text field) and `POST /internal/tenants/{tenantId}/module-records/{collection}/upserts` (`{match: {field, value}, create: {…}, widen: {when: {field, in: [...]}, set: {…}} \| null}` → `200 {id, outcome: created \| unchanged \| widened}`), behind `KN_INTERNAL_TOKEN`. Core refuses (`403`) a collection that is not a system collection of a `platform`-tier distribution module whose seeded manifest declares a native capability, and refuses (`422`) a field outside that collection's packaged fields. The write runs core's record pipeline in one `TenantTx` (validation, unique fields, history, audit, record events through core's outbox) as the new writer `PlatformWriter::NATIVE_MODULE` with provenance `module:<owner>` (history shows "kn-notify"). The tenant must be `ACTIVE` (`404`). No kn-core source names kn-notify or `email-suppressions`. | no | A native platform module has no install principal and no `Kn-Access-Token` (spec p4/07 Annex B), so it cannot use the record API, yet its writes must run the pipeline (history, events for flows). D5 weighs the token |
| C25 | **Contracts** (kn-protocol): the collection, the routes, the settings, the four page templates and the `notify-page` profile in `modules/kn-notify/package/` with kn-notify's version bumped (spec p4/07 C27: kn-notify seeds it); `message-templates` `transactional` in core's package schema; `email-messages.yaml` (`SUPPRESSED`, `suppressionReason`); `schemas/ports/kn-notify.send.v1` and the `kn-notify.email` action's `outputSchema` (`status` may be `SUPPRESSED`); `openapi/internal/module-records.yaml`; `openapi/notify/public-pages.yaml` describing the two non-JSON:API routes (rule 2: "a shape another standard mandates follows that standard": RFC 8058 and SNS's HTTP delivery). | yes | Rule 9 |

### Security paths and docs

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C26 | **kn-identity's mail is unchanged**: all its templates stay transactional, so only a `BOUNCE` stops one, and then the port answers `output` with `status: SUPPRESSED`, which kn-identity's delivery takes as confirmed (spec p4/07 C25's rule: only `output` confirms), so it is not retried. | yes | R2; a reset to a dead address cannot be delivered anyway |
| C27 | **Flow mail**: the `kn-notify.email` action's output `status` is `QUEUED` or `SUPPRESSED`, as today's step result was (spec p3/10 finding 5); the run succeeds either way, and a flow can branch on it. | yes | Spec p3/10 finding 5 |
| C28 | **Runbook** kn-notify `docs/runbooks/feedback.md`: subscribing an SES identity's (or configuration set's) bounce and complaint SNS topics over HTTPS to the route, setting the topic's `SignatureVersion` to `2`, listing the ARNs, DKIM for the unsubscribe headers, the token's key rotation. | no | Operators |
| C29 | **Rule 10 and CODEOWNERS** gain kn-notify `src/unsubscribe/` and `src/feedback/`, and kn-core's internal module-record routes. | no | README → Security slices |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Today's token and URL (`/api/track/email-unsubscribe?t=`), `POST /api/webhooks/ses` | Guiding rule 1: no external path to keep. A mail already sent with an old link dies at the move; Phase 7's mover may import today's list | 0 requests in 30 days |
| Campaign unsubscribe, open and click tracking, campaign suppression admin | Campaigns are `later` (`campaigns.*` rows); a later kn-campaigns reuses this list and token | inventory |
| Tenant lookup by `mail.source` | Reference weakness (finding 6), fixed by C13 and C15: a §3 change | `SNC:236-243` |
| Bounce feedback for the platform's own relay | Each tenant's relay is its own (slice 12); a platform relay's feedback has no tenant in its URL. A platform route that maps `mail.source` safely waits for a user | slice 12, 0 requests |
| Marking the bounced `email-messages` entry `BOUNCED` | SES's `mail.messageId` is SES's, and our `Message-ID` reaches the event only when the identity includes original headers; the suppression record is the job | finding 7 |
| `mailto:` unsubscribe | No inbound mail processing | `DES:48-49` |
| A per-step `transactional` override | C2: a template decides | finding 1 |

## 5. Open questions

For Craig. Each with the extractor's recommendation.

- **Q1. Does a hard bounce stop transactional mail too?** Today no suppression stops transactional
  mail (R2), so an address that does not exist keeps getting invites and resets that bounce again.
  *Recommendation:* yes, `BOUNCE` stops all mail (C3); an unsubscribe, a complaint and an admin's
  manual entry stop bulk mail only. A bounced reset cannot be delivered anyway, every repeat bounce
  harms the relay's sending reputation (SES pauses accounts over a bounce rate), and the admin can
  remove the entry once the address is fixed.
- **Q2. Is `transactional` per template right?** Today a flow step chooses it (finding 1), and no
  step does. *Recommendation:* per template (C2), default `true`, no per-send override: whether a
  recipient may decline mail depends on what it says, and one place decides it.

## 6. Test map

Black-box cases are in `acceptance/platform-modules/tests/suppression.spec.ts` (S) and
`tests/ses-feedback.spec.ts` (F), each under `forSlice('p5/13')`. The SNS fixture is Annex B.

| Rule | Test | Where |
|---|---|---|
| R1, C3, C4 | S `› a non-transactional send to an unsubscribed address is SUPPRESSED and never mailed` | black-box |
| R2, C3 | S `› a transactional send to an unsubscribed address is delivered`; F `› a complaint suppresses the address as COMPLAINT, for non-transactional mail only` | black-box |
| R3, C6, C12 | S `› non-transactional mail carries one-click List-Unsubscribe and List-Unsubscribe-Post`, `› transactional mail carries no List-Unsubscribe` | black-box |
| C6 (blank base URL) | `kn_notify::delivery::tests::bulk_without_public_base_url_fails_unsubscribe_not_configured` | kn-notify |
| R4, C5, C9 | S `› the one-click POST suppresses the address as UNSUBSCRIBE`, `› a repeated one-click POST answers 200 and adds no record`, `› a POST without the one-click body unsubscribes too (the confirmation form)` | black-box |
| R5, C8, C11 | S `› GET and HEAD show a confirmation page and write nothing` | black-box |
| R6, R7, C7, C8, C9 | S `› a tampered, empty or missing token is 400 on GET and POST and writes nothing`, `› tenant A's link posted on tenant B's path is 400 and writes nothing in either tenant` | black-box |
| C7 | `kn_notify::unsubscribe::token::tests::round_trip`, `::previous_key_verifies`, `::retired_key_is_invalid`, `::unknown_version_is_invalid`, `::any_bit_flip_is_invalid`, `::address_not_in_the_clear`, `::length_bound` | kn-notify |
| R8, C9 | S `› an over-large POST body is 413 and writes nothing`; `kn_notify::unsubscribe::tests::core_failure_is_503_with_retry_after`, `::no_address_or_token_in_logs` | black-box; kn-notify |
| C10 | `kn_notify::unsubscribe::tests::pages_render_the_accept_language_variant`, `::template_read_failure_uses_the_fixed_page`, `::subject_is_text_escaped` | kn-notify |
| R9, C1, C5 | S `› the check ignores the case of the address`, `› one record per address: a second create of the same address is 409`; F `› a replayed notification adds no record`, `› a bounce of an address suppressed for another reason widens it to BOUNCE` | black-box |
| R10, C1 | S `› an admin's MANUAL suppression stops non-transactional mail, and deleting it lets mail through`, `› a member without rights on email-suppressions cannot write it` | black-box |
| C2 | `kn_core::…::message_templates::tests::transactional_defaults_true`; every case above creates its templates with `transactional` | kn-core; black-box |
| R11, R12, C14, C17 | F `› a bad signature is 403 and writes nothing`, `› SignatureVersion 1 is 403 under the default minimum version 2`, `› the certificate is fetched once and then cached`, `› a body that is not an SNS message is 400`; `kn_notify::feedback::signature::tests::aws_vectors_v1_v2` (AWS's published examples), `::subject_only_when_present`, `::short_rsa_key_refused`, `::cache_is_bounded`, `::fetch_failure_not_cached` | black-box; kn-notify |
| C14 (timestamp) | F `› a message older than the maximum age, or from the future, is 403` | black-box |
| C15 | F `› a topic the tenant does not list is 403, and its certificate is never fetched`, `› tenant A's topic on tenant B's route is 403; B's own topic suppresses in B only` | black-box |
| C16 | F `› a certificate URL on an unlisted host, or over http, is 403 and never fetched`; `kn_notify::feedback::cert_url::tests::one_label_wildcard`, `::port_must_match`, `::path_shape` | black-box; kn-notify |
| R13, C18 | F `› a subscription confirmation from a listed topic is confirmed once`, `› a subscription confirmation from an unlisted topic is 403 and not confirmed`, `› a SubscribeURL on a host the platform does not list is 403 and not fetched`, `› an unsubscribe confirmation answers 200 and is not acted on` | black-box |
| R14, R15, R16, C19 | F `› a permanent bounce from a listed topic suppresses every bounced recipient as BOUNCE`, `› a bounced address gets no mail at all, transactional mail included`, `› a not-spam complaint, a transient bounce and a delivery answer 200 and suppress nothing`, `› the configuration-set event shape (eventType) is read like a notification`; `kn_notify::feedback::tests::recipients_capped_at_100`, `::invalid_address_skipped`, `::core_failure_is_503` | black-box; kn-notify |
| C13 | F `› the feedback route takes no credential: a bearer token is ignored, not checked`; kn-protocol `npm run check` (the routes file) | black-box; kn-protocol |
| C20 | F `› a replayed notification adds no record` | black-box |
| C21 | `kn_notify::settings::tests::feedback_settings_definitions` | kn-notify |
| C22 | `kn_notify::metrics::tests::no_tenant_or_address_label` | kn-notify |
| C23 | `kn_notify::api::tests::route_table` (snapshot) | kn-notify |
| C24 | `kn_core::internal::tests::module_records_refuse_a_collection_of_another_owner_or_tier`, `::module_records_refuse_unpackaged_fields`, `::module_records_upsert_created_unchanged_widened`, `::module_records_need_the_token`, `::module_records_write_history_and_events` | kn-core |
| C26 | `kn_identity::delivery::tests::suppressed_output_confirms_the_intent` | kn-identity |
| C27 | `kn_notify::tools::it::suppressed_send_outputs_suppressed` | kn-notify |
| C3 (caps) | `kn_notify::ports::it::suppressed_sends_count_toward_the_module_cap` | kn-notify |

## 7. Contracts touched

kn-protocol: `modules/kn-notify/package/` (`collections/email-suppressions.json`, `routes.json`,
`platform/setting-definitions.json`, `records/message-templates.json` (the four page templates),
the `notify-page` row of `edge.response-headers`, the list view and menu item; the manifest and
`kn-package.json` regenerated at the next version); core's package schema for `message-templates`
(`transactional`); `openapi/notify/email-messages.yaml`; `openapi/notify/public-pages.yaml` (new);
`openapi/internal/module-records.yaml` (new); `schemas/ports/kn-notify.send.v1.schema.json` and
`schemas/flows/tools/…` for `kn-notify.email` (`SUPPRESSED`); `errors.yaml` (`UNSUBSCRIBE_NOT_CONFIGURED`
as a delivery code).

## 8. Docs to update

kn-notify `CLAUDE.md` (the check, the two public routes and their security paths),
`docs/runbooks/feedback.md` (new, C28); kn-core `CLAUDE.md` (the internal module-record routes);
kn-dev `CLAUDE.md` rule 10 (C29); `acceptance/platform-modules/README.md`; inventory rows
`notify.suppression-unsubscribe` and `notify.ses-feedback` turned green; `specs/p5/README.md` row
13; this status line.

## Design calls

- **D1. kn-notify's own edge routes, not p4/06 module routes.** README row 13 said "a public module
  route (spec p4/06)". Spec p4/06 C2 says a distribution version holds no `module-routes.json`, a
  module route is a call to the install's `baseUrl` through `kn-egress`, and it needs a tenant
  install. kn-notify is a native platform module with no `baseUrl` and no installs (spec p4/07
  C19), and its public JSON:API routes already go edge → kn-notify from its package's
  `routes.json` (spec p4/07 C24). Two more routes there need no new mechanism. A native module
  route would need one, with no user beyond these two.
- **D2. The token's key comes from the field-key ring.** The alternatives are a new vault
  credential or a new bootstrap secret, each something to provision and rotate. HKDF with a
  purpose label is standard key separation; the ring already rotates with a previous key, so links
  survive one rotation. The cost: a link dies when its key leaves the ring, which the runbook
  states.
- **D3. Page wording in `message-templates`.** `ui-messages` (spec p2/41) is the shell's copy
  catalog, which kn-notify has no reader for; templates are already read by kn-notify per locale,
  overridable per tenant and edited in setup. A page template is one more key, not a mechanism.
- **D4. SHA-1 refused by default.** SNS topics sign with version 1 unless set to 2; requiring 2 is
  one topic attribute (the runbook says so), and the setting allows 1 for an operator who must.
- **D5. Native-module record routes behind the internal token (C24).** The token names no caller
  (spec p4/07 C26), so the restriction is on what can be written: system collections of
  `platform`-tier native distribution modules, their packaged fields, through the full pipeline. The
  other holders of the token are kn-identity and the edge; the edge already holds the assertion key
  core trusts for any user (spec p1/10), so this route gives it nothing it lacks. An in-process
  write from kn-notify would need core's whole metadata registry in kn-notify; a signed call would
  need a signing key per native module. Revisit when a native module runs with its own database role
  (spec p4/07 D6).
- **D6. `SUPPRESSED` answers `201`.** The message resource exists and says what happened, as
  today's `{status: SUPPRESSED}` did; refusing the send with an error would make callers treat an
  opt-out as a failure and retry.

## Annex A — kn-notify package additions

`collections/email-suppressions.json` (shape as the other packaged system collections; field
attributes as spec p2/05):

```json
{
  "name": "email-suppressions",
  "displayName": "Email suppressions",
  "kind": "data",
  "history": true,
  "displayField": "address",
  "fields": [
    { "name": "address", "fieldType": "email", "maxLength": 254, "required": true, "unique": true },
    { "name": "reason", "fieldType": "picklist", "required": true, "default": "MANUAL",
      "values": ["UNSUBSCRIBE", "BOUNCE", "COMPLAINT", "MANUAL"] },
    { "name": "message", "fieldType": "text", "maxLength": 36, "readOnly": true },
    { "name": "feedbackId", "fieldType": "text", "maxLength": 200, "readOnly": true },
    { "name": "detail", "fieldType": "text", "maxLength": 100, "readOnly": true }
  ]
}
```

`routes.json` gains:

```json
{ "id": "notify.unsubscribe", "base": "root", "tenant": true, "path": "/notify/unsubscribe",
  "methods": ["GET", "HEAD", "POST"], "target": { "service": "kn-notify" }, "auth": "public",
  "responseHeaders": "notify-page" },
{ "id": "notify.ses-feedback", "base": "root", "tenant": true, "path": "/notify/ses-feedback",
  "methods": ["POST"], "target": { "service": "kn-notify" }, "auth": "public" }
```

A bulk mail's headers:

```
List-Unsubscribe: <https://app.example.com/acme/notify/unsubscribe?t=AQ3k…>
List-Unsubscribe-Post: List-Unsubscribe=One-Click
```

## Annex B — The SNS fixture and the Phase 5 test stack

The feedback cases need an SNS that signs with a key the stack trusts, and no internet.
`acceptance/platform-modules/support/sns-fixture.ts` (written with this spec) signs SNS envelopes
with a test-only RSA key (versions 1 and 2) and runs an HTTPS server in the Playwright worker on
`sns-fixture:8444` that serves the signing certificate at any `/SimpleNotificationService-<name>.pem`
and answers `SubscribeURL`s at `/confirm/<id>`, counting requests. The implementer adds:

- `acceptance/platform-modules/support/gen-certs.sh` and its four test-only files in `support/certs/`:
  a CA whose `nameConstraints` permit only `DNS:sns-fixture`, the server certificate and key for
  `sns-fixture`, and the self-signed signing certificate and key (RSA 2048). Keys of the CA are never
  written under the repo, as for the module fixture.
- The Phase 5 test overlays (`x-kn-phase: 5`): `compose/test-ca-bundle.test-only.pem` gains the
  fixture's CA, and kn-notify's service (`kn`, split `kn-notify`) gets `KN_TLS_EXTRA_CA_FILE` and
  `extra_hosts: ["sns-fixture:host-gateway"]`, as Phase 4 did for `module-fixture`
  (`kn/tests/compose.rs` checks the bundle and the name). In the gate the runner container joins
  the stack's network as `sns-fixture` too (slice 23).
- `KN_PHASE=5` in `scripts/stack-origin.sh` and `acceptance/gate/fixtures.sh`: add `sns-fixture:8444`
  to `net.egress.allowed-hosts` and to `notify.feedback.ses.cert-hosts` (platform values, keeping
  their entries), and configure Mailpit as Phase 2 does.
- `acceptance/gate/env.sh`: a `kn-platform-modules` fixture mapping tenant A, B and the member, and
  `MAILPIT_URL` (slice 23 lists the suite).

## 9. Review

The reviewer bot's findings and their dispositions go here before Craig's review.
