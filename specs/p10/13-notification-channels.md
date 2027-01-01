# P10.13 — Notification channels: SMS, in-app inbox, push (Apple and Android) and chat beside email

> **Status:** 🟡 Built in kn-notify, not yet verified end to end (2026-12-16): contracts, the 3.0.0 package, `notify.fcm`, the internal connector route, provider choice, pace, rendering, destinations, the send pipeline (fan-out, preferences, quiet hours, caps, cost, idempotency), the deliveries and channel-usage API, the inbox write with collapse and `inbox-reads`, receipts and the `report` op, the channel worker, the FCM client and its credential test, and the retention jobs are built and DB-tested. **Remains:** the FCM and connector compose stand-ins and the acceptance runs (the five specs are written, typechecked by eye only, not run); the `connector-request.updated` receipts consumer (route (a) of R46: the event carries no correlation, so only the `report` op and `receipts::apply` are wired). The push worker honours FCM `Retry-After` (R41). **Security slice.** It changes kn-notify, which `.github/security-paths.yaml`
> lists whole (spec p5/13), adds a vault credential type and a vault read capability (kn-core
> `core-vault`, a listed path), and writes a recipient's own data (a per-user inbox, phone numbers).
> Craig reviews the spec; the reviewer bot reads it.
> **Repos:** kn-notify, kn-core (`core-vault` capability, the `notifications`, `notification-*`
> collections and `message-templates` attributes in core's package), kn-protocol (OpenAPI, schemas, the
> kn-notify package), kn-sdk-web (generated types), kn-apple (device registration of `android` is not
> its job; no change), kn-dev (acceptance, inventory, the stand-ins) · **Extractor session:** the
> session that adds this file · **Implementer session:** a different session (CLAUDE.md → Spec workflow).
> **Reference:** none for the feature as a whole. Today's Kelta has email, an Apple push channel and a
> stub bell (inventory `notify.in-app-notifications`, `later`, 0 notifications exist). This spec reads
> Kelta Next's own kn-notify as audited at `origin/main` `2112f4cbd`: `kn-notify/CLAUDE.md`,
> `kn-notify/crates/kn-notify/src/{push.rs,settings.rs}`, migrations `0001`–`0012`
> (`0009_push.sql`), `kn-protocol/modules/kn-notify/` (`kn-module.json` 2.15.0, `package/`),
> `kn-protocol/openapi/notify/push.yaml`, `kn-protocol/schemas/notify/*`, and specs p2/07, p3/05,
> p3/08, p3/10, p4/07, p5/12, p5/13, p6/02, p8/02, p9/08.

"Spec pN/NN" names another slice; its terms are used as defined there. Two other p10 slices are used
by number and not redefined: **p10/16** (vendor connectors: the outbound operation, its credentials,
retries and request records, which an SMS or chat provider is) and **p10/10** (reach over records,
which decides who may be notified about a record; this slice only delivers).

## 1. Scope

Inventory rows: new `notify.channels`, `notify.preferences`, `notify.deliveries`; turns
`notify.in-app-notifications` from `later` to `port`; extends `notify.push` (Android).

**The job.** A tenant tells a person something and the person hears it where they chose: a mail, a text
message, a push on the phone, a line in the in-app inbox, a message in a team chat room. The words are
the tenant's own templates, in the person's language, in the tenant's brand. The person can turn a
kind of message off on a channel, or hold it until morning. The tenant can see what was sent, what
arrived and what bounced, can cap what a channel costs, and can swap the company that carries a
channel without changing a template or a flow.

**What exists.** kn-notify sends templated mail over SMTP (specs p2/07, p5/12, p5/13) and pushes to
Apple devices (spec p8/02 R52, R53; `push/` module, migration `0009`). A message is a row with a lease
and its rendered parts, cleared at a terminal status (`0009_push.sql` CHECK; the same rule as mail).
Caps are settings (`notify.api.max-sends-per-hour`, `notify.flows.max-sends-per-hour`,
`notify.modules.max-sends-per-hour`, `kn-notify/crates/kn-notify/src/settings.rs`). Templates are
`message-templates` rows per `key` and `locale` (spec p2/07). The port `kn-notify.send` is at version 3
(`kn-protocol/modules/kn-notify/kn-module.json`: `send`, `statuses`). The flow action is
`kn-notify.email`. kn-alerting's deliveries to date are 0 SMS (spec p6/02: its production read).

**What this slice makes work.**

1. A **channel catalog** (`email`, `sms`, `push`, `in-app`, `chat`) and **channel providers** as
   tenant config: which provider carries a channel for this tenant, in what order, at what unit cost.
   A provider is built in (SMTP, APNs, FCM, the inbox) or **a connector operation** (spec p10/16), so an
   SMS or chat company is configuration or a module, never kn-notify code.
2. **Per-channel template parts** on `message-templates`, one template per message and locale.
3. **Destinations and preferences**: a user's verified phone number, per-category and per-event
   opt-in and opt-out per channel, quiet hours, and tenant defaults.
4. **One send** (`POST /api/notify/notifications`) that fans a message out to the channels the person
   allows, and a **delivery log** across every channel with status and bounces.
5. The **in-app inbox**: a per-user collection with read state and a realtime invalidation.
6. **Android push** (FCM) beside Apple's, on the existing device registry.
7. **Per-tenant, per-channel rate and cost limits.**

**Not in this slice.** A rules engine (triggers, filters, waits, cancel-on, escalation chains) is not
built here: flows already wait, branch and cancel (specs p3/02, p3/08), and this slice gives them one
action to call (R27). Inbound email and threads (spec p6/05) and Web Push are not touched (§4).

**Gate suites moved:** none. Black-box cases in `acceptance/api/tests/notify-channels.spec.ts`,
`notify-inbox.spec.ts`, `notify-preferences.spec.ts` and `push-devices.spec.ts` (extended);
`acceptance/platform-modules/tests/notify-providers.spec.ts` (needs the stand-ins of C14).

### Terms

| Term | Meaning |
|---|---|
| channel | A way to reach a person: `email`, `sms`, `push`, `in-app`, `chat`. A catalog row (R1). |
| provider | What carries one channel for a tenant: built in, or a connector operation (R3). |
| notification | One logical message to one recipient: a template, its variables, a category. It has one delivery per channel it is sent on. |
| delivery | One notification on one channel, with a status (R43). The log row. |
| recipient | A user (user-addressed channels) or a named chat target (R15). |
| category | What kind of message it is (`security`, `account`, `activity`, …): the unit a person opts in or out of (R18). |
| destination | A user's address on a channel that is not their account mail: a phone number (R14). |
| inbox | The user's `notifications` records (R31). |

## 2. Behavior

### Channels and providers

| # | Rule |
|---|---|
| R1 | **`notification-channels` is a catalog** of kn-notify's package (`records/notification-channels.json`), one row per channel: `key` (`^[a-z][a-z0-9-]{0,30}$`), `displayName`, `addressing` (`user` or `target`), `parts` (the template part names the channel renders, R9), `quietHours` (bool: whether R22 may defer it), `defaultEnabled`. Seeded rows: `email` (user; `subject`, `html`, `text`), `sms` (user; `text`; quiet hours), `push` (user; `title`, `body`; quiet hours), `in-app` (user; `title`, `body`, `route`; no quiet hours), `chat` (target; `text`). A tenant may add no row (the catalog is the platform's: a new transport kind is code). |
| R2 | **`channel-providers` is a tenant config type** (`kind: config`, natural key `name`, `^[a-z0-9][a-z0-9-]{0,62}$`; core's package, so plan, apply, bundles and history work as for every config type, specs p2/08, p2/31). Attributes: `channel` (`x-kn-ref` to the catalog, immutable), `kind` (`native` or `connector`, immutable), `native` (for `native`: one of `smtp`, `apns`, `fcm`, `inbox`), `connector` and `operation` (for `connector`: `x-kn-ref` to a spec p10/16 `connectors` item by `name`, and one of its operation keys), `mapping` (R6), `priority` (integer 0–1000, lower first), `enabled` (default true), `unitCost` (decimal 0–1,000,000, up to 6 decimals, default 0: the cost of one message in the tenant's own cost unit, R50), `maxPerMinute` (integer 1–100000, optional: the provider's own pace, R8), `targets` (chat only: an object from a target name to its address, R15). A provider carries no secret: credentials are the connector's (spec p10/16) or the platform's (R54). |
| R3 | **Built-in providers are seeded rows**, not code switches: the package seeds `smtp` (email, `native: smtp`), `apns` and `fcm` (push), `inbox` (in-app), with provenance `module:kn-notify`. A tenant edits or disables them like any packaged row (spec p1/03 C20: an upgrade keeps the edit). SMS and chat have no seeded provider: until the tenant adds one, a send on those channels is `SKIPPED` with reason `NO_PROVIDER` (R44). |
| R4 | **Provider choice per attempt.** For a delivery, kn-notify takes the enabled providers of the channel by `priority` then `name`, and uses the first whose breaker is closed (R7). Exactly one provider carries one attempt; there is no duplicate send. The provider used is on the delivery (`provider`). Native `smtp` still honours the tenant's own relay (spec p5/12). |
| R5 | **Failover is by outcome class.** A provider-class failure (connect, timeout, `5xx`, rejected credential, a connector `Connector.Unavailable`) counts against the provider's breaker and the **next attempt** uses the next provider. A recipient-class failure (the number or token is invalid, the provider says "no such recipient") is terminal `FAILED` with `lastError` `RECIPIENT_REJECTED`, with no failover. Attempts and backoff are the existing `notify.delivery.*` settings (spec p2/07), shared across providers: the last attempt's failure is `FAILED` `ATTEMPTS_EXHAUSTED`. |
| R6 | **A connector provider is called with a mapping.** `mapping` is an object from the connector operation's input member names to template strings of the channel's `parts` plus the context names `to` (the destination or target address), `deliveryId`, `locale` and `tenant.*` (the spec p2/07 render context). It is rendered by `kn-template` with the same limits as a part (R10) and validated on save against the operation's input schema (`400 mappingInvalid` at the member's pointer). kn-notify calls the operation through core (spec p10/16 R30) with the delivery id as the idempotency key and the delivery as the correlation (`{kind: "notify.delivery", id}`), so a redelivered work item cannot send a second message upstream. |
| R7 | **Per-provider breaker.** Per process and per tenant, a provider opens after `notify.provider.breaker-failures` (default 5) consecutive provider-class failures and half-opens after `notify.provider.breaker-seconds` (default 60), as spec p8/01 R27 does for a tenant database. An open breaker moves the next attempt to the next provider; with none left the attempt is a transient `PROVIDER_UNAVAILABLE`. |
| R8 | **A provider's own pace.** `maxPerMinute` is a token bucket per provider and tenant; a claimed delivery over it is released back to the work queue with a delay (no attempt is spent, as spec p6/10 C13 re-queues over the call budget). |

### Templates

| # | Rule |
|---|---|
| R9 | **`message-templates` gains `channels`**: a JSON object whose members are channel keys other than `email`, each an object of that channel's template parts: `sms` `{text}`, `push` `{title, body, webPath?}`, `in-app` `{title, body, route?}`, `chat` `{text}`. The email parts stay the top-level `subject`, `html`, `text` (no migration of existing rows). A part is a `kn-template` source of at most `notify.channel.part.max-bytes` (default 4096; the `sms` part's own cap is `notify.sms.max-chars`, default 1600). A channel member the catalog does not know, or a part it does not list, is `400 unknownChannelPart` at its pointer. |
| R10 | **Same validator, same render rules** as spec p2/07: every part parses (`templateSyntax`), refers only to declared variables (`undeclaredVariable`), cannot use `tenant` or `recipient` as a variable (`reserved`), and renders under the existing fuel and byte limits. **No channel part may use a secret variable** (`secretVariable`, at the part's pointer): an SMS, a push, an inbox row and a chat line are all stored or shown outside the mail path. `html` autoescape applies to `html` only; every other part renders as text, and a rendered `sms`, `push`, `in-app title` or `chat` part with a CR or LF is an error except `body`/`text` parts, which may hold line breaks. |
| R11 | **Push compatibility.** A template with no `channels.push` still sends push as spec p8/02 R53 defines (title the `subject`, body the `text` part). When `channels.push` is present it wins. No other channel falls back to an email part: a send on a channel the template has no parts for is `SKIPPED` `NO_TEMPLATE_PART` (R44). |
| R12 | **Locale and brand.** The variant is chosen as spec p2/07 (the send's locale, else the recipient's, else the tenant default, primary subtag, `notify.templates.default-locale`); the recipient's own locale is the `locale` of their registered device for push and their user setting for the rest (to confirm which user setting holds it: spec p2/23's user settings). One locale is chosen **per notification**, so every channel says the same thing in the same language. The render context has `tenant.name`, `tenant.slug`, `tenant.appUrl` and `tenant.brand.{name,logoUrl,primaryColor}` for the **recipient's org node** (spec p9/08 R18, C17 of p5/02); a channel with no logo (sms, push, chat) uses `tenant.brand.name` only. |
| R13 | **Each template belongs to a category.** `message-templates` gains `category` (`x-kn-ref` to `notification-categories` by `key`, default `activity`). Mandatory categories (R18) cannot be opted out of. The existing `transactional` boolean stays and keeps its spec p5/13 meaning for email suppression; `transactional: true` implies a category whose `mandatory` is true is chosen on save (`400 categoryNotMandatory` otherwise), so one flag cannot disagree with the other. |

### Destinations and recipients

| # | Rule |
|---|---|
| R14 | **`notification-destinations`** is a system collection (`kind: data`, owner scope on `user`, spec p2/25; `nativeWrite` for kn-notify, spec p5/13 C24): `user` (lookup to users, immutable), `channel` (`sms` only in this slice; the catalog row must have `addressing: user` and a destination kind), `address` (string; for `sms` an E.164 number `^\+[1-9][0-9]{6,14}$`, `400 pattern` otherwise), `verifiedAt` (system-maintained), `primary` (bool; at most one primary per user and channel). Unique on `(user, channel, address)`. A user reads and writes only their own rows; `VIEW_ALL_DATA` reads (and never writes) others. `address` is `classification: pii`. |
| R15 | **A chat recipient is a target, not a person.** A send on a `target` channel names `target` (a key of the provider's `targets`); an unknown name is `422 TARGET_UNKNOWN`. The address (room, channel id) is data on the provider row, so an API caller can never name an arbitrary address. A user-addressed send never takes a raw address either: **there is no `to` member** (R54). |
| R16 | **Verification.** `POST /api/notify/destination-verifications` (JSON:API, the caller's own destination) sends a six-digit code over the channel (a `sms` template of the platform package, `notify.destination_code`) and answers `201` with the pending resource; `PATCH` with the code sets `verifiedAt`. A code lives `notify.destinations.code-ttl-seconds` (default 600), allows 5 wrong attempts then the resource is `FAILED` (`409 CODE_ATTEMPTS_EXHAUSTED`), and a user may start at most `notify.destinations.verify-max-per-hour` (default 5) verifications. The code is stored only as a hash and is a secret variable (never in a log, subject or delivery row). An unverified destination is never sent to. |
| R17 | **Recipient resolution.** `sms` goes to the user's verified `primary` destination (else the newest verified one); `push` to every device of the user (existing `push_device` rows, at most 20, spec p8/02 R52); `in-app` to the user's inbox; `email` to the user's account address as today. A user with no address on a channel gets that delivery `SKIPPED` `NO_DESTINATION`; the other channels still go. An inactive or suspended user (spec p9/12 suspension) gets no delivery on any channel: the send answers `409 RECIPIENT_INACTIVE` and writes nothing. |

### Preferences, categories and quiet hours

| # | Rule |
|---|---|
| R18 | **`notification-categories` is a tenant config type** (natural key `key`, `^[a-z][a-z0-9-]{0,40}$`): `displayName`, `description`, `mandatory` (bool: cannot be switched off by a user on any channel), `defaults` (an object from channel key to bool: the tenant's default per channel), `urgent` (bool: ignores quiet hours). The package seeds `security` (mandatory, urgent), `account` (mandatory), `activity` and `marketing` (all channels default off except `in-app` and `email`). Deleting a category a template uses is `409 IN_USE` (`x-kn-ref` `onDelete: restrict`). |
| R19 | **`notification-preferences`** is a system collection (`kind: data`, owner scope on `user`; `nativeWrite` for kn-notify): `user`, `event` (a category key or a template key; one string, resolved in that order), `channel`, `enabled` (bool). Unique on `(user, event, channel)`. A user reads and writes only their own rows; rows are created and updated through the ordinary record API, and `PUT`-style replace is not needed. |
| R20 | **Resolution order for one (notification, channel):** (1) a **mandatory** category: on, regardless of any row; (2) the user's row for the template key and channel; (3) the user's row for the category and channel; (4) the category's `defaults[channel]`; (5) the channel's `defaultEnabled`. First hit wins. A channel the resolution turns off yields a delivery `SKIPPED` with reason `PREFERENCE` (R44): it is recorded so "why did I not get it" has an answer, and costs nothing (R50). |
| R21 | **A tenant also turns a channel off for everyone** with the tenant setting `notify.channels.<channel>.enabled` (default true; `notify.push.enabled` of spec p8/02 R53 is the same switch for `push`, and stays as its alias: the effective value is the two ANDed). An off channel is `SKIPPED` `CHANNEL_DISABLED`; for a send that names only that channel the answer is `409 CHANNEL_DISABLED` (as `409 PUSH_DISABLED` today). |
| R22 | **Quiet hours.** `notification-preferences` rows with `event: "quiet-hours"` and `channel: "*"` hold `{start, end, timezone}` as their `window` member (`HH:MM`, 24-hour, IANA zone checked against the platform's zone data, `400 timezoneUnknown`). A delivery on a channel whose catalog `quietHours` is true, in a category that is not `urgent`, whose send time falls inside the window in the user's zone, is **deferred**: it stays `QUEUED` with `next_attempt_at` the window's end (computed with `jiff`, correct across a DST change), and keeps its place under the lease rules. Nothing is dropped. A deferral past `notify.quiet-hours.max-defer-hours` (default 24) is sent at the cap. |
| R23 | **Frequency cap per recipient.** `notify.channels.<channel>.max-per-user-per-day` (default: sms 20, push 100, others 0 = off) counts a user's deliveries on a channel in the rolling day; one past it is `SKIPPED` `FREQUENCY_CAP`. A mandatory category is exempt. |
| R24 | **Email opt-out and suppression stay separate.** A preference never writes `email-suppressions` (spec p5/13: that list is for bounces, complaints and the one-click unsubscribe). A one-click unsubscribe still suppresses bulk mail as before; the unsubscribe page does not edit preferences. Both checks run, in the order suppression, then preference. |

### Sending

| # | Rule |
|---|---|
| R25 | **`POST /api/notify/notifications`** (JSON:API, `kn-protocol/openapi/notify/notifications.yaml`, permission `SEND_NOTIFICATIONS`, new, admin-grade): attributes `templateKey`, `locale?`, `variables?`, `channels?` (a subset of channel keys; absent = every channel the template has parts for), `idempotencyKey?`, `record?` (the same unverified linkage as `email-messages`); relationship `recipient` (a user) **or** attribute `target` (R15), exactly one. Answer `201` with the `notifications-send` resource: `id`, `locale`, and `deliveries` (each `{channel, status, skipReason?, provider?}`). The template is rendered once per channel before anything is stored; a bad variable or part fails the whole send `400` at its pointer, with nothing stored (as mail today). |
| R26 | **Transactional write.** The notification's delivery rows, their queue entries, and (for `in-app`) the inbox record go in **one `TenantTx`** with the outbox rows (rule 8); the relay publishes `kn.notify.channel.queued.<tenantId>` for each non-inbox, non-skipped delivery. The in-app delivery is written `SENT` in that transaction (its provider is the inbox), so a user's inbox is exact even if no other channel works. |
| R27 | **One door for every caller.** The port `kn-notify.send` goes to version 4 with a new operation `notify` (same input and output as R25, `recipient` as a user id; spec p4/07 C22's caps and its idempotency semantics), `send` and `statuses` unchanged; the flow action `kn-notify.notify` is added beside `kn-notify.email` (its output `{id, deliveries}` and error names `Notify.UnknownTemplate`, `Notify.Invalid`, `Notify.LimitExceeded`, `Notify.RecipientInactive`); a flow can branch on a delivery's `SKIPPED`/`SENT`. A flow waits for a human's reply, a cancel or an escalation with signals (spec p3/08 C7–C9): that is the whole of "wait, cancel-on, escalate", and no `notification-rules` type exists. | **Later** (kn-dev spec p11/05 R20, R21): version 5 adds `attachments` to `notify`, which core alone may send; version 4 is served unchanged.
| R28 | **Idempotency.** With `idempotencyKey` (or, for the port and the action, the call id as spec p4/07 C11 and p3/10 C3 define), a repeat within `notify.idempotency.ttl-hours` returns the first answer with `replayed: true` and creates no delivery. |
| R29 | **Who may send what.** A caller needs `SEND_NOTIFICATIONS` for the notification route and the action; the channel-specific routes keep their own (`SEND_EMAIL`, `SEND_PUSH`). A module's call is subject to its module cap (R51). A member (no permission) can send nothing, and can read only their own inbox. |
| R30 | **Existing routes stay.** `POST /api/notify/email-messages` and `POST /api/notify/push-messages` are unchanged in meaning and now also write a `deliveries` row through the shared view (R43), so the log is complete whichever door was used. |

### The in-app inbox

| # | Rule |
|---|---|
| R31 | **`notifications` is a system collection** (`kind: data`, `systemCollection: true`, route `/api/notifications`, `nativeWrite: {module: "kn-notify", fields: [...]}`, owner scope `ALL` on the `recipient` lookup, spec p2/25): `recipient` (lookup to users, immutable, required), `title` (≤ 200), `body` (≤ 4096), `route` (a `ui-routes` key, optional, the grammar of `push_message.route`), `params` (object of at most 20 strings, as the push payload), `category`, `templateKey`, `readAt`, `archivedAt`, `createdAt`. A user lists, gets, filters and sorts only their own rows (`404` for another's, spec p2/25 R5). Nobody reads another's inbox, `VIEW_ALL_DATA` included (p8/27 C7, R27); nobody but kn-notify creates a row (`403` for a caller's POST), and a user's `PATCH` may set only `readAt` and `archivedAt` (field security, spec p2/24: the other fields are read-only to every non-platform writer). |
| R32 | **Read state.** `PATCH /api/notifications/{id}` with `readAt` (a time not in the future, or `null`) marks one read or unread. `POST /api/notify/inbox-reads` (JSON:API, the caller's own inbox; attribute `before?`: a time, default now) creates an `inbox-reads` resource and marks every unread row of the caller with `createdAt` at or before `before` read, answering the count (`meta.updated`). Unread count: `GET /api/notifications?filter[readAt][isnull]=true&page[size]=1` with `meta.total` (spec p2/03). |
| R33 | **Realtime.** The collection's record changes reach the owner's socket as `record.changed` (spec p2/02): the per-event read check (C3 there) uses owner scope, so a socket receives its user's inbox changes only. The shell and native apps refetch on the invalidation (spec p2/02 R12); no notification text travels on the socket. |
| R34 | **Retention.** The job `kn-notify.inbox.retention` (a `job-types` row, spec p3/04) deletes rows older than `notify.inbox.retention-days` (tenant setting, default 90, 7–3650) and, per user, beyond the newest `notify.inbox.max-per-user` (default 500); dry-run until armed as the other retention types (spec p3/04). |
| R35 | **Push tap marks read.** A push carries `notificationId` of the inbox row (spec p8/02 R53); the app opens the route and `PATCH`es `readAt`. A user with push off still has the inbox (R20 treats channels independently). |
| R36 | **Collapse.** A send with `collapseKey` (`^[A-Za-z0-9_.:-]{1,100}$`, new optional attribute of R25) replaces the unread inbox row of the same recipient and key instead of adding one (a counter message "3 new comments"); a read row is never replaced. The replace is one conditional write. |
| R37 | **The bell and list are views.** The package seeds `ui-views` rows (specs p2/41, p4/16 C10: catalog parts over the collection): an inbox list and an unread-badge stat for the shell and the app, generated from metadata with no UI code. |
| R38 | **Tenant isolation and node reach.** The inbox is a `treeScope: tenant` collection (spec p9/03 R10): every binding reads it, owner scope narrows to the recipient, only a root-bound writer (kn-notify, a labelled `NodeBinding::root`) writes it. To confirm with the p9/03 owner of the scan test (R38 there) that kn-notify's inbox write is listed with its reason. |

### Push on Android

| # | Rule |
|---|---|
| R39 | **`platform` gains `android`** on `push_device` (a migration changing the `CHECK (platform IN ('apple'))`, and the registry's `platform` enum in `schemas/notify/push-device.v1`): `token` is the FCM registration token (`^[A-Za-z0-9_:\-]{20,4096}$`, to confirm the bound against the FCM documentation), `environment` is `production` only (FCM has no sandbox; `sandbox` is `400`), `appId` is an Android application id (`^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)+$`, ≤ 255), one of the platform setting `native.android.app-ids` (`422 PUSH_APP_UNKNOWN`, as Apple's). Everything else of spec p8/02 R52 holds: unique per `(app, token)`, a token moves to the new caller, 20 devices per user across both platforms (`409 PUSH_DEVICE_LIMIT`). The `app_id` check constraint becomes per-platform. |
| R40 | **Credential.** A new vault credential type `fcm-service-account` (core's package, platform scope, `testable: true`): properties `projectId` and `clientEmail` (binding, spec p3/05 C7), secret `privateKey` (a PKCS#8 PEM). One per app id, bound as `apns` is. A new read capability `notify.fcm` (core `core-vault`, a security path; spec p3/05 C13 shape: the app id comes from the delivery's device row, never a caller) returns the properties and a `Secret<T>`; refusals are `CREDENTIAL_UNAVAILABLE` and `CREDENTIAL_BINDING_MISMATCH`. The test (C23 of p4/07: owner-run, native) exchanges a token and sends a validate-only message (`validate_only: true`). |
| R41 | **Delivery.** The worker (the existing durable consumer for push) signs an RS256 JWT-bearer grant with the service account's key, exchanges it for an access token at `notify.push.fcm.token-url`, caches the token in memory only until 60 s before its expiry (never persisted or logged), and sends one FCM HTTP v1 request per device to `{notify.push.fcm.url}/v1/projects/{projectId}/messages:send` under `notify.push.fcm.timeout-ms` (rule 8, both calls). Both URLs are platform settings with `https` defaults (as `notify.push.apns.*-url`) so the stand-in can answer. A `404 UNREGISTERED` or `400 INVALID_ARGUMENT` naming the token deletes the device; `429` and `5xx` retry with backoff honouring `Retry-After`; `401/403` is a provider-class failure that drops the cached token once and retries. |
| R42 | **The payload** is R53's of spec p8/02 for Apple, in FCM's form: `notification: {title, body}` and `data: {workspace, notificationId, route, params-as-JSON-string}`, an `android.notification.tag` of the template key, `android.collapse_key` of R36's key. **No record data and no variable** is in it (a secret variable cannot be in any push part, R10). The title and body are in the **device's** locale when the user has several devices of different locales (the notification's locale R12 is the default; a device's own `locale` wins for that device's text when a variant exists). |

### Deliveries, receipts and bounces

| # | Rule |
|---|---|
| R43 | **One log across channels.** `GET /api/notify/deliveries` (JSON:API, `openapi/notify/deliveries.yaml`, `VIEW_SETUP`-grade `notify.deliveries.read`, new permission `VIEW_NOTIFICATION_LOG`): resource `deliveries` with `channel`, `status`, `skipReason`, `provider`, `category`, `templateKey`, `locale`, `attempts`, `lastError`, `createdAt`, `sentAt`, `deliveredAt`, and relationships `recipient`, `notification`. It is a **view** (`notify.delivery_v`) over `email_message`, `push_message` and the new `channel_message` table, so no row is written twice. Filters on `channel`, `status`, `recipient`, `templateKey`, `createdAt`; sort `-createdAt`; cursor paging. Rendered parts, variables, destination addresses and device tokens are never served. A member sees only deliveries to themself; a log reader sees the tenant's. |
| R44 | **Status vocabulary** (closed): `QUEUED`, `SENDING`, `SENT` (a provider accepted it), `DELIVERED` (a receipt says it arrived), `FAILED` (terminal, `lastError` one of the existing codes or `RECIPIENT_REJECTED`, `PROVIDER_UNAVAILABLE`, `ATTEMPTS_EXHAUSTED`, `NO_PROVIDER_ROW`), `BOUNCED` (a receipt after acceptance says it could not arrive), `SUPPRESSED` (spec p5/13: the email list), `SKIPPED` (not attempted) with `skipReason` ∈ `PREFERENCE`, `CHANNEL_DISABLED`, `NO_DESTINATION`, `NO_TEMPLATE_PART`, `NO_PROVIDER`, `FREQUENCY_CAP`. `email-messages.status` keeps its five values (spec p5/13 C4); the view maps them one to one and never invents `DELIVERED` for mail (R47). |
| R45 | **Terminal rows keep no content.** As mail and push do (spec p2/07, `0009_push.sql` CHECK), `channel_message` clears its rendered parts at a terminal status (`SENT`, `DELIVERED`, `FAILED`, `BOUNCED`, `SKIPPED`), and stores the destination only as a mask (`+1•••••1234`; the last four digits, never the number) for the log's debugging value. A provider's error text is never stored; only an allowlisted code (the existing rule, `kn-notify/CLAUDE.md`). |
| R46 | **Receipts.** A provider reports a later outcome of a connector-sent message in one of two ways, both ending at one kn-notify handler: (a) the connector's signed inbound webhook, bound to the original request by its external reference (spec p10/16 R20–R24), publishes `kn.connector.request.updated.<tenantId>` with the correlation `{kind: "notify.delivery", id}`; kn-notify consumes it (a durable consumer, idempotent) and moves the delivery `SENT → DELIVERED` or `SENT → BOUNCED`; (b) a module that holds a provider's webhook reports through the port `kn-notify.deliveries` (version 1, operation `report`: `{delivery, status: DELIVERED | BOUNCED, code?}`; a tenant module `requires` it, spec p4/07 C3). A receipt for a delivery already terminal in a different final state is ignored and counted; receipts are monotonic (`SENT → DELIVERED` or `BOUNCED`, never back). |
| R47 | **Email bounces.** Hard bounces stay what spec p5/13 made them: a suppression entry, with no change to the `email-messages` status (p5/13 §4 deliberately left `BOUNCED` out). The deliveries view shows the suppression through the address's `SUPPRESSED` on later sends. This slice does not widen that decision (open question 5). |
| R48 | **Retention** of `channel_message` follows `notify.email-log.retention` generalised: a setting `notify.deliveries.retention-days` (default 90, tenant tier) and the job `kn-notify.deliveries.retention` (spec p3/04), dry-run until armed. `email-log.retention` keeps its own key and covers mail. |

### Limits and cost

| # | Rule |
|---|---|
| R49 | **Tenant caps per channel**, tenant-tier settings (`allowedScopes: [platform, tier, tenant]`, `protected`, as spec p4/01 C19): `notify.channels.<channel>.max-per-hour` and `.max-per-day` (0 = closed, unset = unlimited; seeded defaults: sms 100 / 1000, chat 600 / 6000, others unset). A send past a cap is refused whole with `429 CHANNEL_LIMIT_EXCEEDED` (`meta.channel`, `meta.window`, `Retry-After`) when it names only that channel, and otherwise that channel's delivery is `FAILED` `LIMIT_EXCEEDED`, the others go. The count is kept in one row per (tenant, channel, window) in `notify.channel_usage`, a fixed window under the row's lock in its own short `TenantTx` (the pattern of spec p6/10 C13), so every pod shares it. |
| R50 | **Cost.** Each accepted attempt adds the provider's `unitCost` (R2) times its units (an SMS counts one unit per `notify.sms.segment-chars` characters of the rendered text, default 160, 70 for non-GSM text) to `channel_usage.cost`. `notify.channels.<channel>.max-cost-per-day` (decimal, unset = unlimited) refuses a delivery whose cost would pass it exactly as a count cap (R49). A `SKIPPED` delivery costs nothing; a failed attempt costs nothing. The unit is the tenant's own (the platform does not know a currency); typing it as money waits for p10/03. |
| R51 | **Module and flow shares.** Existing hourly caps (`notify.api.*`, `notify.flows.*`, `notify.modules.*`, spec p2/07, p3/10, p4/07 C22) count notifications too, one per `notify` call regardless of channels, and are checked before R49. |
| R52 | **Usage is readable.** `GET /api/notify/channel-usage` (`VIEW_NOTIFICATION_LOG`): per channel the current hour and day `count` and `cost` and the effective limits, so an admin sees how close a channel is. It is a computed read of `channel_usage`, never writable. |

### Secrets, abuse and observability

| # | Rule |
|---|---|
| R53 | **Provider credentials live in the vault.** Connector providers use the connector's credentials (spec p10/16 R5–R9); `fcm-service-account` and `apns` are platform credentials (R40). Nothing a provider needs is a setting or in `channel-providers` (CLAUDE.md rule 5): a write that puts a member named like a secret in `mapping` is refused by the connector's own mapping check (R6). |
| R54 | **No free-form recipient, ever.** A send names a user or a configured target (R15, R25); a caller cannot supply a phone number, a token or a URL. This is the control against SMS pumping and relay abuse: the only addresses reachable are ones a user verified (R16) or an admin configured. `destination-verifications` is rate-limited per user (R16) and per tenant by R49's SMS cap, because a verification code is itself an SMS. |
| R55 | **Delivery is at least once, send is once.** A worker claims a delivery under a lease and fences terminal updates to the claimed attempt (the existing `notify` rule, `kn-notify/CLAUDE.md`). A connector call carries the delivery id as its idempotency key (R6), so a crash after acceptance and before commit repeats a call the vendor recognises. Native FCM and APNs have no idempotency key: a push can be shown twice after such a crash (documented, as SMTP's is). |
| R56 | **Audit.** A change to `channel-providers`, `notification-categories` or a channel setting is a config change in the config audit (spec p2/11). Reading or changing another user's `notification-destinations` as a platform writer is audited; a tenant admin cannot change a user's verified number (only `VIEW_ALL_DATA` reads it). Sending to a user's destination is not an audit event (it is the log, R43). |
| R57 | **Metrics, no tenant labels** (spec p5/13 C22): `notify_deliveries_total{channel,status}`, `notify_provider_calls_total{channel,provider_kind,outcome}`, `notify_provider_breaker_open{channel}` (gauge), `notify_inbox_unread_reads_total`, `notify_receipts_total{status,outcome}`. No label carries a tenant, a user, a provider name chosen by a tenant, an address or a template key. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | Channels are a catalog and providers are tenant config; SMTP and APNs become seeded `channel-providers` rows (R3). | yes (new config types) | Rule 1: which company carries SMS is a tenant's choice, not code; a new vendor needs no release. |
| C2 | A provider is a built-in or a spec p10/16 connector operation; kn-notify has no SMS or chat code. | no | One outbound path with one set of credential, timeout, redaction and record rules (p10/16). |
| C3 | `message-templates` gains `channels` and `category`; email parts are unchanged. | yes | One template per message per locale: the person gets the same message everywhere (R12). |
| C4 | A new cross-channel `deliveries` view; `email-messages` and `push-messages` stay. | yes | One log with bounces and skips (R43), without rewriting a working mail path. |
| C5 | `notifications`, `notification-destinations`, `notification-preferences` as system collections with owner scope. | yes | The inbox, the realtime invalidation, list views, filters and per-user isolation come from the generic engine; no bespoke inbox API (rule: metadata over code). |
| C6 | Android push: `platform: android`, FCM HTTP v1 (R39–R42). | yes | Spec p8/02 C4 left it for "the Android renderer"; the registry's `platform` grows by value as that spec said. |
| C7 | `SUPPRESSED`'s sibling status `SKIPPED` with a closed reason list. | yes | A preference or a missing destination is not a suppression-list hit; "why did I not get it" needs an answer. |
| C8 | `kn-notify.send` v4 (`notify`) and `kn-notify.deliveries` v1 (`report`) ports; the `kn-notify.notify` action. | yes | Rule 9; flows and modules use one door. |
| C9 | New permissions `SEND_NOTIFICATIONS`, `VIEW_NOTIFICATION_LOG`. | yes | One send permission across channels; the log is not for members. |
| C10 | New credential type `fcm-service-account` and capability `notify.fcm`. | no | R40. |
| C11 | New settings: `notify.channels.<channel>.{enabled,max-per-hour,max-per-day,max-cost-per-day,max-per-user-per-day}`, `notify.provider.breaker-*`, `notify.push.fcm.{url,token-url,timeout-ms}`, `native.android.app-ids`, `notify.inbox.*`, `notify.deliveries.retention-days`, `notify.destinations.*`, `notify.quiet-hours.max-defer-hours`, `notify.sms.{max-chars,segment-chars}`, `notify.channel.part.max-bytes`, `notify.idempotency.ttl-hours`. | no | Rule 1; seeded defaults in kn-notify's package. |
| C12 | New migration: `channel_message`, `channel_usage`, the view `delivery_v`, `push_device.platform` and per-platform `app_id` check; tenant isolation policy as `0010` (init-plan form). | no | Storage for R43–R50. |
| C13 | kn-notify's package version bumps (manifest 3.0.0: port v4, `provides` gains `kn-notify.deliveries`, `requires` gains the connector call of p10/16). | no | Spec p4/07 C27's rule: kn-protocol is the source. |
| C14 | Test stand-ins: an FCM stand-in (HTTP/2 not needed: HTTP v1 is HTTPS/1.1) with its OAuth token endpoint and a connector stand-in answering `send-sms` and `post-message` with receipts. | no | Black-box cases without a vendor. |

### Deviations found while building (2026-12-16)

| # | Rule | What the build does, and why |
|---|---|---|
| D1 | R13 | The default `category` is **derived**: a template that names none is `activity`; one marked `transactional: true` and naming none takes the first mandatory category (`account`), so the flag and the category cannot disagree. No stored default is needed. |
| D2 | R40 | The `fcm-service-account` type is in **kn-notify's package** (as `apns` is), not core's. Only `appId` is a binding property, as for `apns`; `projectId` and `clientEmail` are shown properties. A key is useless against another project, so binding them adds nothing. The capability `notify.fcm` compares the normalized `appId`. |
| D3 | R6 | kn-notify cannot sign a `Kn-System-Call`; its connector calls go through `POST /internal/notify/connector-calls` (internal token, `tenantId` in the body, caller fixed as `kn-notify`), an amendment of p10/16 R30 (c) recorded there. R29's two lists still gate it. The manifest's `requires` names ports only, so C13's "requires the connector call" is the setting `connectors.system-callers` (seeded `["kn-notify"]`) and the connector's `allowedCallers.system`, not a manifest entry. |
| D4 | R14, R17, R31, R38 | kn-notify reads and writes the new core tables (`notification_channel`, `channel_provider`, `notification_category`, `notification_destination`, `notification_preference`, `notification`) in a **root-bound `TenantTx`** (a labelled `NodeBinding::root`, listed in kn-notify's scan test). `notification-destinations` and the inbox have `treeScope: root-write`: every binding reads them, only the root-bound writer writes. |
| D5 | R16 | A pending verification lives in `notify.destination_verification` (kn-notify's own table: hash of the code, expiry, attempts, the destination), not in a core collection. The code variable of `notify.destination_code` is **not** declared secret (R10 forbids secret variables in channel parts, and the code must be in the text); kn-notify never logs it, stores only its hash, and the delivery row clears the rendered text at its terminal status (R45). |
| D6 | R1 | `notification-channels` and `channel-providers` seeds sit in kn-notify's package (`records/notification-channels.json`, `channel-providers.json`, `notification-categories.json`); the three collections are core's. |
| D7 | R39 | `native.android.app-ids` is kn-edge's setting (the package that already defines `native.apple.app-ids`); kn-notify only reads it. |
| D8 | R49 | Usage and caps are counted in the **same transaction** as the send (the row lock of `channel_usage` serialises pods), not in a separate short transaction, and at enqueue time rather than per accepted attempt: a send that fails after the count still counts. |
| D9 | R35, R42 | A push whose template has no valid route part opens `core.app.inbox` (p8/27 R16). |
| D10 | R16 | The verification code goes out through the normal send with an internal `to` override (never parsed from a request), because an unverified destination is never otherwise sent to. |
| D11 | R46 | The consumer of `connector-request.updated` is not built: the event has no correlation, so the receipt would need a lookup of the connector request. Receipts arrive through the port `kn-notify.deliveries` `report` (a module holding the vendor's webhook) and `receipts::apply`; both are monotonic and idempotent. |
| D12 | R33 | Closed by p8/27 R13: kn-notify emits `record.changed` for `notifications` in the writing transaction. |
| D13 | R41 | The push worker persists the greater of its normal backoff and the longest FCM `Retry-After` from a retryable device response. The header accepts seconds or an HTTP date, up to one hour. |

## 4. Not ported

Nothing is ported; there is no reference behavior for the new channels. What this slice does **not** take on:

| What | Why |
|---|---|
| A notification rules engine (trigger, filter, wait, cancel-on, escalation, quiet-hours-per-rule as a config type) | Flows cover wait, cancel and escalation (p3/02, p3/08); open question 1. |
| Inbound email, threads, reply handling | Spec p6/05 and p6/07 own them. |
| Web Push (VAPID) | Spec [p6/14](../p6/14-browser-push-alerting.md) adds it as a third push platform: browser devices, and the `webPath` member of the `push` part (R14 there). |
| Email-client tracking | No consumer. |
| Per-node cost shares | Spec p9/11's node quotas count records and seats; a notification cost meter is a later meter kind, not built here. |
| Raw `to` addresses and arbitrary webhooks as recipients | R54: a security rule, not an omission. |
| Rich chat (threads, buttons, mentions) | A chat provider receives text parts only; richer payloads are the connector's mapping to its operation. |

## 5. Open questions

For Craig. Each with my recommendation.

1. **A `notification-rules` config type?** The gap asks for trigger, filter, wait, cancel-on, escalation and quiet hours as rules. R27 and p3/08 do the first five with flows (each rule is a flow; one flow per rule is noisy at scale). *Recommend: not now.* Revisit after p10/01 (lifecycles) shows whether transitions can fire notifications declaratively; quiet hours, the one rule that is per person, is here (R22).
2. **Does the unified `deliveries` view replace `email-messages` later?** *Recommend: keep both for now.* The mail path carries a lot of email-only state (Message-ID, relay, unsubscribe). Folding it in is a clean-up for when a second consumer needs it.
3. **Preference keys: category and template key, or category only?** R19 allows both so "stop telling me about this one" works. *Recommend both*; the extra row is only read when it exists.
4. **Cost unit.** R50 uses a tenant-defined unit. *Recommend that*, and typing it as money once p10/03 lands; a currency in this slice would force a decision about exchange rates that nothing needs yet.
5. **Mark an email `BOUNCED`?** p5/13 said no (the bounce event does not carry our message id unless the identity includes original headers). *Recommend leave*; the deliveries view will show it once a receipt carries the id.
6. **A user's phone number: new collection or a field on users?** R14 uses a collection so a user can hold several and verify each, and so `pii` stays in the kn-notify package. *Recommend the collection*; a field on `users` would sit in kn-identity's table.
7. **Provider failover on the next attempt only (R5)?** *Recommend yes*: an immediate second send on a different provider after an unclear failure risks a duplicate message.
8. **Chat webhooks whose address is a secret URL.** A hosted chat's incoming-webhook URL carries its secret in the path; p6/10's `api-key` places a key in a header or query only (p6/10 C6). *Recommend p10/16 R7 decide it* (a connector credential type that places a secret in a path segment, bound to the base URL), and this slice reads it as an ordinary connector.
9. **Where does the user's locale come from (R12)?** To confirm against spec p2/23's user settings before building; if there is no per-user locale, a notification uses the tenant default and a device's own locale (R42) for push only.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R3 | `notify-channels.spec.ts › the catalog lists the five channels and the package seeds smtp, apns, fcm and inbox` | `acceptance/api` (black-box) |
| R2, R6 | `notify-channels.spec.ts › a connector provider's mapping is checked against the operation's input` | black-box |
| R2 | `notify-channels.spec.ts › a provider that names no secret member and a missing connector is 400 reference` | black-box |
| R4, R5, R7 | `notify-providers.spec.ts › a failing first provider moves the next attempt to the second`; `kn_notify::channels::provider::tests::{first_closed_breaker_wins, recipient_failure_is_terminal, breaker_half_opens}` | platform-modules; unit |
| R8 | `kn_notify::channels::pace::tests::over_the_bucket_releases_without_spending_an_attempt` | unit (DB) |
| R9, R10 | `notify-channels.spec.ts › a channel part with a secret variable is refused at its pointer`; `kn_template` tests for part limits; `core_metadata::message_templates::tests::unknown_channel_part` | black-box; unit |
| R11 | `push-devices.spec.ts › a template with no push part sends the subject and text as before` | black-box |
| R12 | `notify-channels.spec.ts › one locale is chosen for every channel of a notification`; `kn_notify::template::tests::sms_has_brand_name_and_no_logo` | black-box; unit |
| R13 | `notify-channels.spec.ts › a transactional template needs a mandatory category` | black-box |
| R14, R16 | `notify-preferences.spec.ts › a user reads only their own destinations`; `› a destination is verified by a code and never sent to before`; `› five wrong codes end the verification`; `kn_notify::destinations::tests::code_is_hashed_and_never_logged` | black-box; unit |
| R15, R54 | `notify-channels.spec.ts › an unknown chat target is 422`; `› the send has no free-form address` | black-box |
| R17 | `notify-channels.spec.ts › a user without a number gets sms SKIPPED NO_DESTINATION and the rest go`; `› an inactive recipient is 409` | black-box |
| R18, R20 | `notify-preferences.spec.ts › a mandatory category ignores a user's off row`; `› template row beats category row beats default` | black-box |
| R19 | `notify-preferences.spec.ts › a user cannot read another user's preferences` | black-box |
| R21 | `notify-channels.spec.ts › a channel switched off by the tenant is 409 CHANNEL_DISABLED when alone`; `push-devices.spec.ts › notify.push.enabled false still answers 409 PUSH_DISABLED` | black-box |
| R22 | `notify-preferences.spec.ts › quiet hours hold an sms until the window ends`; `kn_notify::quiet::tests::{across_dst, urgent_ignores, max_defer_cap}` | black-box; unit |
| R23 | `notify-preferences.spec.ts › the per-user daily cap skips and a mandatory category is exempt` | black-box |
| R24 | `notify-preferences.spec.ts › an email preference never writes email-suppressions` | black-box |
| R25, R26 | `notify-channels.spec.ts › one send writes a delivery per allowed channel in one transaction`; `› a bad variable stores nothing`; `kn_notify::notifications::it::fanout_is_atomic_with_the_outbox` | black-box; DB |
| R27 | `notify-channels.spec.ts › the kn-notify.notify action and the port notify return the same shape`; `kn_notify::ports::it::send_v4_notify` | black-box; DB |
| R28 | `notify-channels.spec.ts › a repeated idempotency key returns the first answer` | black-box |
| R29 | `notify-channels.spec.ts › a member cannot send and can read only their own deliveries` | black-box |
| R30 | `kn_notify::delivery_view::it::email_and_push_rows_appear_in_the_view` | DB |
| R31, R32 | `notify-inbox.spec.ts › a user lists only their inbox`; `› another user's row is 404`; `› only readAt and archivedAt are writable`; `› inbox-reads marks everything before a time` | black-box |
| R33 | `notify-inbox.spec.ts › the owner's socket gets record.changed for a new row and no one else's` (`acceptance/platform` realtime harness) | black-box |
| R34 | `kn_notify::inbox::retention::tests::prunes_by_age_and_per_user_cap` | unit (DB) |
| R35 | `push-devices.spec.ts › a push carries the inbox id` | black-box |
| R36 | `notify-inbox.spec.ts › a collapse key replaces an unread row and not a read one`; `kn_notify::inbox::it::collapse_is_one_conditional_write` | black-box; DB |
| R37 | `notify-inbox.spec.ts › the seeded inbox view renders from metadata` | black-box (`acceptance/ui`) |
| R38 | `kn_notify::scans::tests::root_binding_sites_include_inbox_write` | unit |
| R39 | `push-devices.spec.ts › an android device registers with its application id`; `› android with a sandbox environment is 400`; `› twenty devices across platforms`; `kn_notify::push::tests::android_app_id_and_token_grammar` | black-box; unit |
| R40 | `kn_core::vault::fcm::tests::{reads_only_the_bound_app, refuses_binding_mismatch, the_key_is_never_serialized}`; `credentials.spec.ts › fcm-service-account is platform-only` | kn-core; black-box |
| R41 | `kn_notify::push::fcm::tests::{token_exchange_is_cached_in_memory_only, prunes_on_unregistered, retries_on_429_with_retry_after, drops_token_on_401}` (an in-process HTTPS stand-in) | kn-notify unit |
| R42 | `kn_notify::push::fcm::tests::payload_carries_no_record_data_and_the_route`; `› the device's locale wins` | unit |
| R43, R44 | `notify-channels.spec.ts › deliveries lists every channel with status and filters`; `› terminal rows serve no content` | black-box |
| R45 | `kn_notify::channels::store::tests::terminal_clears_parts_and_masks_destination` | unit (DB) |
| R46 | `notify-providers.spec.ts › a signed receipt moves SENT to DELIVERED and BOUNCED, and never back`; `kn_notify::receipts::it::{monotonic, redelivery_is_idempotent}`; `kn-notify.deliveries report from a module` | platform-modules; DB |
| R47 | `suppression.spec.ts` (unchanged cases still pass) | black-box |
| R48 | `kn_notify::deliveries_retention::tests::dry_run_until_armed` | unit |
| R49, R50, R52 | `notify-channels.spec.ts › a cap refuses a lone-channel send with 429 and a multi-channel send fails only that channel`; `› cost is counted per segment and refuses at the daily cost cap`; `› channel-usage reports counts and limits`; `kn_notify::channels::usage::it::two_pods_share_one_window` | black-box; DB |
| R51 | `notify-channels.spec.ts › the flow and module hourly caps count notifications` | black-box |
| R53 | `kn_notify::channels::tests::provider_row_holds_no_secret_member` | unit |
| R55 | `kn_notify::channels::it::crash_after_provider_acceptance_repeats_with_the_same_idempotency_key` | DB |
| R56 | `notify-preferences.spec.ts › a platform writer's change to a user's destination is audited` | black-box |
| R57 | `kn_notify::metrics::tests::notify_metrics_have_no_tenant_user_or_address_label` | unit |
| C1–C14 | the migration check `check_catalog` (new tables, tenant isolation, view); route-table snapshot; `kn_protocol` schema and OpenAPI validation; `package::tests::manifest_matches_crate_version`; stand-ins start in the Phase 5/10 test overlay | unit; protocol |

Every rule and change above has a test before the slice is built.

## 7. Contracts touched

kn-protocol: `openapi/notify/notifications.yaml`, `deliveries.yaml`, `inbox.yaml` (inbox reads, destination
verifications, channel usage) (new); `openapi/notify/push.yaml` and `schemas/notify/push-device.v1`
(`android`); `schemas/notify/delivery.v1`, `notification.v1` (new); `schemas/config/types/channel-providers.v1`,
`notification-categories.v1` (new), `message-templates` (`channels`, `category`); `schemas/ports/kn-notify.send.v4`,
`kn-notify.deliveries.v1` (new); `modules/kn-notify/` (manifest 3.0.0, package: catalog records,
credential type, flow tool, job types, setting definitions, views, permissions, routes); `errors.yaml`
(`CHANNEL_LIMIT_EXCEEDED`, `CHANNEL_DISABLED`, `TARGET_UNKNOWN`, `RECIPIENT_INACTIVE`,
`CODE_ATTEMPTS_EXHAUSTED`, `mappingInvalid`, `unknownChannelPart`, `categoryNotMandatory`,
`timezoneUnknown`); generated types (`pnpm generate`, `kn-sdk-web/packages/sdk/src/generated/core.ts`).
kn-core: system collections `notifications`, `notification-destinations`, `notification-preferences`;
config types `channel-providers`, `notification-categories`; `message-templates` attributes and its
validator; `core-vault` capability `notify.fcm` and credential type (security path); `nativeWrite`
field lists. kn-notify: `channels/`, `inbox/`, `push/fcm`, migration `0013`, worker consumer
`kn-notify-channels`. kn-dev: the stand-ins, acceptance suites, `inventory/features.yaml`.

## 8. Docs to update

`kn-notify/CLAUDE.md` (a channel section: providers, the view, the inbox write, FCM) and
`kn-notify/docs/runbooks/` (a provider and receipts runbook; FCM service-account setup);
`kn-core/docs/system-collections.md`, `config-types.md`; `kn-protocol/README.md`;
`.claude/docs/stacks.md` (the stand-ins); `inventory/features.yaml` (`notify.channels`,
`notify.preferences`, `notify.deliveries`; `notify.in-app-notifications`, `notify.push`);
`specs/p10/README.md` index; this status line. A **security PR** (kn-notify whole, `core-vault`), so it
waits for Craig's review.
