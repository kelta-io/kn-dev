# P2.07 — kn-notify minimal: templated email over SMTP, the `notify.send` port, the email log

> **Status:** Spec approved by Craig, 2026-11-02; implementation and integrated acceptance remain pending.
> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** a message template has a designed `body` or `html`, never both; with a `body` its plain text is derived. What kn-notify reads and sends does not change.
> **Repos:** kn-notify (new: the service, its schema `notify`, its outbox and delivery worker);
> kn-sdk-rust (new crate `kn-template`); kn-core (the `message-templates` collection, its
> validator, the template read route, the vendored kn-notify package); kn-edge (the `kn-notify`
> upstream); kn-protocol (contracts and the kn-notify package: kelta-io/kn-protocol#32, merged); kn-dev (`kn`, the stacks, Mailpit,
> `distribution.yaml`, `acceptance/platform/`) · **Extractor session:** subagent of the kn-dev
> orchestrator session, 2026-11-02 · **Implementer session:** —
> **Reference:** `kelta-io/kelta` at `2b75fbd` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. Abbreviations:
`W/` = `kelta-worker/src/main/java/io/kelta/worker/`,
`MIG/` = `kelta-worker/src/main/resources/db/migration/`.
"Spec p1/NN" is a Phase 1 spec in `../p1/`; its terms (`TenantTx`, `PlatformTx`, `ConfigChanged`,
package, provenance, natural key, `kind`, assertion, principal, startup task, outbox, relay, work
consumer) are used as defined there. "Slice NN" is a Phase 2 slice of [`README.md`](README.md);
"spec p2/40" is the JSON:API conformance slice, whose rules 1–10 every route here follows.

## 1. Scope

Inventory rows: `notify.email-send`, `notify.internal-email`, `notify.email-templates`

Today the worker sends email for three jobs: a user sends a stored template about a record from
the UI (`POST /api/email/send`, 470 requests in 30 days, 21 tenants), services send system mail
(invites, resets; `/api/internal/email/*`), and admins change the wording of system mail per
tenant (`email_template` rows with a `template_key`, 6 tenants, 29 rows). Every send is logged
(`email_log`, 1,890 rows) and the log of one record feeds its activity timeline
(`GET /api/email/logs`). This slice does those jobs on Kelta Next:

- **kn-notify**, a new repo and service, wired like kn-identity until protocol v2 (design call 1
  of the Phase 2 plan): a crate in `kn`, a split service, its package vendored in kn-core, an
  internal route for `notify.send`. It renders templates, queues messages in its own schema
  through its own outbox, delivers them over SMTP with retries, and serves the email log.
- **`message-templates`**, a core config type (a system collection of kn-notify's package): one
  row per template and locale, the package's rows in every tenant with provenance, a tenant's
  edit as its override, a tenant's own templates beside them. Read, edited, exported and applied
  like every config type: no template API of its own.
- **The public API** `POST /api/notify/email-messages` (send) and `GET /api/notify/email-messages`
  (the log), JSON:API through `kn-jsonapi`.
- **The `notify.send` port**: `POST /internal/notify/send`, the one way a service sends mail
  (slice 17's invites and resets first, Phase 3's flows next). Replaced by spec
  [p4/07](../p4/07-ports-notify.md) C22, C24, C25: the port is `kn-notify.send`, called through
  core's broker as a signed native call, and the internal route goes.
- **Mailpit** in every stack (`compose/infra.yaml`) and on staging; the gate reads it.

It moves no gate suite of its own: its cases join `acceptance/platform/` (`tests/email.spec.ts`,
`forSlice('p2/07')`), which the Phase 2 gate runs. Slice 17 depends on it.

### Terms

| Term | Meaning |
|---|---|
| template | A `message-templates` row: `key`, `locale`, `subject`, `html`, `text`, `variables`. |
| variant | One of the rows that share a `key`, one per `locale`. |
| variables | The values a send passes to a template, an object validated by the template's `variables` schema. |
| secret variable | A variable whose schema has `"x-kn-secret": true` (a claim link, a reset link). Never stored after delivery, never in a subject, a log line or an API answer. |
| message | An `email-messages` resource: one rendered mail to one recipient, from queued to sent or failed. Its row is in kn-notify's schema. |
| delivery | The worker's attempt to hand a message to the SMTP relay. |
| relay | The SMTP server of `notify.smtp.*` (Mailpit in every stack and on staging). |
| caller | A user through the public API (the assertion's `sub`), or a service through `notify.send`. |

### Where things live (D1)

| Thing | Where | Why |
|---|---|---|
| Templates | core, `message-templates` (kind `config`) | tenant configuration: the config tree, plan and apply, history, provenance and slice 19's generic editor need a core config type (Guiding rule 10, Q2 of the Phase 2 plan) |
| Messages (queue and log) | kn-notify, schema `notify` | delivery state with rendered bodies that hold secrets until delivered (rule 5). A core collection would serve them on every generic read path. The ROADMAP's data rule keeps private schemas for operational state; the log is the queue's own rows |
| Delivery | kn-notify's worker, fed by its own outbox | no message is lost between commit and delivery (rule 8), and no cross-tenant scan (rule 4) |
| SMTP and sender config | `notify.*` settings, platform scope (the From name also tenant) | rule 1; a tenant relay is Phase 5's `providers` entry (`notify.tenant-email-settings`) |
| SMTP credentials | the vault (Phase 3), named by `notify.smtp.credential` | rule 5: never a setting |

## Design

### The flow

```
caller ──POST /api/notify/email-messages──▶ edge ──▶ kn-notify  (or POST /internal/notify/send)
  1. negotiate (kn-jsonapi), assertion, permission SEND_EMAIL (principal from core)
  2. tenant (GET /internal/tenants/{id}): ACTIVE, else 404 TENANT_NOT_FOUND
  3. API sends only: the hour's cap (notify.api.max-sends-per-hour)
  4. template variants (core GET /internal/message-templates/{tenantId}/{key}) → pick the locale
  5. validate variables against the variant's schema; render subject, html, text (kn-template)
  6. one TenantTx in schema notify: INSERT message (QUEUED, rendered parts as Secret) + outbox row
  7. 201 with the message resource
relay (kn-outbox) ──kn.notify.email.queued.<tenantId>──▶ KN_NOTIFY (work queue)
worker (durable consumer kn-notify-delivery):
  8. TenantTx: claim QUEUED → SENDING (lease), attempts + 1
  9. SMTP with notify.smtp.timeout-ms
 10. TenantTx: SENT (parts cleared) │ transient: QUEUED + backoff (nak with delay) │ permanent or
     last attempt: FAILED (parts cleared); then ack
```

### Templates (core: `message-templates`)

A system collection of kn-notify's package (`collections/message-templates.json`), kind `config`,
API path `/api/message-templates`, natural key `key` and `locale` (separator `:`, so
`user.invite:en`), `readPermission` `VIEW_SETUP`, `writePermission` `CUSTOMIZE_APPLICATION`.

| Field | Type, rule |
|---|---|
| `key` | STRING, required, `^[a-z][a-z0-9_]*(\.[a-z][a-z0-9_]*)*$`, ≤ 100. Package keys are `user.*`; a tenant's own keys any other name (D4) |
| `locale` | STRING, required, BCP 47 language tag `^[a-z]{2,3}(-[A-Za-z0-9]{2,8})*$`, ≤ 35, stored lower-case language with the rest as sent; variants of one key are unique ignoring locale case |
| `name` | STRING, required, ≤ 200: the label in the editor |
| `description` | TEXT, optional, ≤ 2000 |
| `subject` | STRING, required, ≤ 500: a template, no secret variable (below) |
| `html` | TEXT (long text, a sidecar file in the config tree, slice 20), required, ≤ 512 KiB: a template, HTML-escaped values |
| `text` | TEXT (sidecar), optional, ≤ 512 KiB: a template, raw values. Absent: the mail has an HTML part only |
| `variables` | JSON, required: a JSON Schema in spec p1/04's definition-schema subset with `type` `object`, its `properties` the variables, `required` the ones a send must pass; `"x-kn-secret": true` on a property marks a secret variable |

**Validator** (kn-core, a collection validator for `message-templates` until protocol v2 gives
modules validators; it runs in the write pipeline, so the API, apply and package installs all pass
it), each failure a `400` field error at its pointer: `code` is the specific constraint
(`templateSyntax`, `undeclaredVariable`, `secretVariable`, or the shared schema keyword code),
`title` is `Validation Error`. As approved spec p1/04's field-error contract and
`kn-protocol/errors.yaml` define, `VALIDATION_FAILED` is only the fallback for a validator
that supplies no code; there is no aggregate wrapper error or `meta.constraint`.
This clarifies the formerly contradictory aggregate-code shorthand, not a new product choice.

1. `subject`, `html` and `text` parse with `kn-template` (code `templateSyntax`, detail with the
   line and the safe parser's message: `Template syntax error at line <n>: <message>`;
   retain numeric `meta.line` too).
2. `variables` is a valid schema of the subset (spec p1/04's checker; codes as there), with
   `type` `object`. Compact serialized schema bytes are limited to 256 KiB before schema or
   regex compilation; storage additionally caps JSONB text at 512 KiB. The top-level names
   `tenant` and `recipient` are reserved (code `reserved`).
3. Every top-level name a part refers to is a declared variable or a reserved one (code
   `undeclaredVariable`, detail `Variable '<name>' is not declared`, at the part). `kn-template` lists the names (minijinja's undeclared
   variables).
4. `subject` refers to no secret variable (code `secretVariable`, at `/data/attributes/subject`):
   detail `The subject cannot use the secret variable '<name>'`. Only validated identifier
   names enter these details, never variable values or template source. A subject is kept in the log. Packaged secret classifications form an immutable lower
   bound, unioned across all compiled locale variants of that key. Tenant schemas may add
   secrecy, but cannot remove or downgrade that bound; subject validation always uses the
   union. Core revalidates existing overrides on its fresh internal read and returns a static
   `503` for unsafe configuration without returning template source. Regressions cover a
   schema downgrade followed by a subject edit in both packaged and tenant-added locales.

**The package's templates.** kn-notify's package seeds, in English (`en`), the system mail
Phase 2 sends (slice 17 sends them; it may adjust the text, never the keys without this spec):

| Key | Variables (secret ones marked *) | Sent by |
|---|---|---|
| `user.invite` | `firstName`, `actionUrl`*, `expiresAt` (required: `actionUrl`, `expiresAt`) | slice 17: an admin's invite, the first admin at tenant creation |
| `user.password_reset` | `firstName`, `actionUrl`*, `expiresAt` (required: `actionUrl`, `expiresAt`) | slice 17: an admin's reset |
| `user.password_changed` | `firstName`, `changedAt` (required: `changedAt`) | slice 17 |
| `user.account_locked` | `firstName`, `unlockAt` (required: `unlockAt`) | slice 17 |

The wording follows today's system rows (`MIG/V1__baseline.sql:3042-3048`), converted to the
template syntax, with `tenant.name` for `${tenantName}`. Today's `user.welcome`,
`user.email_verification` and the MFA templates have no sender before Phase 5 and ship with their
senders (design call 3's rule: no entry that cannot work). The same rows are installed in every
tenant with provenance `module:kn-notify` (spec p1/03 → Provenance contract).

**Overrides are edits** (D3). A tenant changes a system mail by editing its row: an `UPDATE`
through `/api/message-templates/{id}`, the generic editor (slice 19) or apply (slice 31). The row
is then modified, so a package upgrade never overwrites it (spec p1/03 C20). Going back to the
package's text is a revert to the version the package wrote (`POST
/api/message-templates/{id}/_revert`; slice 19's editor shows provenance and the history). A
tenant adds a locale by creating a row with an existing `key` and a new `locale`, and a template
of its own with a key of its own. Deleting a package row is allowed and sticky (spec p1/03: a
tenant-deleted package row is never re-created); a send of that key then falls back to another
locale or answers `UNKNOWN_TEMPLATE`.

**Locale choice** (rendering step 4), first match wins, comparing case-insensitively with `_` read
as `-`:

1. the send's `locale`, else the tenant's `users.locale.default` (spec p1/04; `en_US` reads
   `en-us`);
2. that tag's primary language subtag (`de-ch` → `de`);
3. `notify.templates.default-locale` (default `en`);
4. none: `400 UNKNOWN_TEMPLATE`. The variant used is the message's `locale`.

**Core's template read** (internal): `GET /internal/message-templates/{tenantId}/{key}` with
`KN_INTERNAL_TOKEN` and required `?locales=<candidate1>,<candidate2>,<candidate3>` (one to
three distinct lookup candidates). Core filters these candidates case insensitively in SQL,
retains authored locale spelling, and returns at most three variants. Read in the tenant's
own `TenantTx`; answers `{key, variants: [{locale,
subject, html, text, variables, version}]}` or `404`. kn-notify reads it on every send, with
`notify.core-call.timeout-ms` (rule 8), and keeps no copy: no cache, so rule 3 has nothing to
broadcast (D5). Each source part is at most 512 KiB UTF-8, and each variables schema is at
most 256 KiB compact JSON. The client counts streamed response bytes and rejects over 24 MiB
before JSON decoding; these hard contract bounds prevent allocation before renderer checks.

### `kn-template` (kn-sdk-rust)

One small crate over minijinja, the syntax kn-identity's pages already use:

- **Syntax**: `{{ name }}`, `{{ tenant.name }}`, `{% if %}` / `elif` / `else`, and `{% for %}` over caller-bounded context arrays. Filters are `default`, `length`, `upper`, `lower`, `trim`; tests are `defined`, `undefined`, `none`. No callable globals (including `debug` and `range`), arithmetic/concatenation, recursive loops, captures, macros or escape overrides. No loader,
  so no `include`, `import` or `extends`. Strict undefined: a name not passed is an error, never
  an empty string or the raw `${name}` today leaves in the mail (`W/service/email/DefaultEmailService.java:177-191`).
- **Escaping**: `html` renders with HTML auto-escaping; `subject` and `text` without. A rendered
  subject with a CR or LF is an error (no header injection).
- **Limits**: fuel bounds VM instructions per render (`notify.render.fuel`), and a streaming
  writer bounds UTF-8 output while it is produced (`notify.message.max-bytes`). Fuel alone does
  not bound native filter/global allocations: the engine's lexer enforces the subset above,
  refusing `range|list`, padding/repetition and captured intermediate output before evaluation.
  Source is at most 512 KiB; serialized context is at most the 256 KiB variables ceiling plus
  2 KiB of reserved tenant/recipient context. Retained native filters are bounded by those
  inputs. MiniJinja is patch-pinned because the lexer API is unstable. Errors/Debug output do
  not retain render context or rendered secrets.
- `parse(source)` (the validator), `undeclared(source)` (validator rule 3), `render(source,
  values, Escape)`.

### Reserved variables

kn-notify adds `tenant` = `{name, slug}` (the tenant read of step 2) and `recipient` = `{email}`
to every render. A send's `variables` may not hold them (`400` field error code `reserved`
at `/data/attributes/variables/tenant`).

### Messages (kn-notify: schema `notify`)

`notify.email_message`, a tenant table (RLS on `app.current_tenant_id`, spec p1/02's role
contract), every access in a `TenantTx`:

| Column | What |
|---|---|
| `id` | UUIDv7 |
| `tenant_id` | the tenant |
| `recipient` | the address, one addr-spec, ≤ 254 |
| `template_key`, `locale`, `template_version` | the variant rendered and its history version |
| `subject` | the rendered subject (no secret variable can reach it) |
| `body_html`, `body_text` | the rendered parts, `bytea` read as `Secret<…>`; set to `NULL` in the transaction that marks the message `SENT` or `FAILED` |
| `status` | `QUEUED`, `SENDING`, `SENT`, `FAILED` |
| `attempts`, `next_attempt_at`, `lease_until` | delivery state |
| `last_error` | the last failure, ≤ 500 characters, no address and no secret: a code and sanitized diagnostic text. SMTP replies and transport errors are untrusted and may contain recipients or credentials; retain only an allowlisted category/status code and static explanation, never a raw reply or error string |
| `source` | `api`, or the calling service (`kn-identity`, …) |
| `idempotency_key` | `notify.send`'s, unique per (`tenant_id`, `source`, `idempotency_key`) |
| `record_type`, `record_id` | the record the mail is about, if any |
| `sent_by` | the user of an API send; `NULL` for a service |
| `relay_message_id` | the `Message-ID` sent |
| `created_at`, `sent_at` | times |

`notify.outbox` and `notify.outbox_dead` are kn-outbox's tables in schema `notify`, as kn-identity
has in `identity` (spec p1/09b C18): `kn outbox dead list|replay|discard` covers them (`kn`'s
`outbox_with` takes the third schema, and `list` prints it).

### Delivery

- **Stream** `KN_NOTIFY`, subjects `kn.notify.>`, work-queue retention, file storage, max bytes
  `notify.stream.max-bytes`; created by kn-notify's migrate step `provision-notify-stream` (spec
  p1/05 C15: a module provisions its own streams), never by `serve`. Serve is not ready without it.
- **Relay**: kn-notify's own outbox relay (the background task `notify outbox relay`), publishing
  `kn.notify.email.queued.<tenantId>` with `{messageId}` and the outbox sequence header, as core's
  and identity's relays do.
- **Worker**: the durable pull consumer `kn-notify-delivery` on `KN_NOTIFY`, explicit ack,
  `ack_wait` = `notify.delivery.lease-seconds` + 30 s, at most `notify.delivery.concurrency`
  messages in flight per process. Per message, in the event's tenant:
  1. Claim: `UPDATE … SET status = 'SENDING', lease_until = now() + lease, attempts = attempts + 1
     WHERE id = $1 AND ((status = 'QUEUED' AND next_attempt_at <= now())
     OR (status = 'SENDING' AND lease_until <= now()))`. No
     row: inspect the current state. A missing or terminal (`SENT`/`FAILED`) row may be acked.
     A live `SENDING` lease must defer/NAK redelivery until its expiry, not ack it: the
     current worker may crash before committing a terminal state. A queued row whose
     `next_attempt_at` is in the future is likewise deferred until due.
  2. Checks before the relay, each a permanent failure: a recipient under `.invalid`
     (`RESERVED_RECIPIENT`; RFC 6761: SERVICE users have such addresses,
     `W/service/email/DefaultEmailService.java:392-420`); `notify.smtp.host` or
     `notify.from.address` unset (`RELAY_NOT_CONFIGURED`); `notify.smtp.credential` set
     (`CREDENTIAL_UNAVAILABLE` until the vault, Phase 3: design call 1).
  3. Send with `lettre`: `From` `notify.from.name` (the tenant's value, else the platform's) and
     `notify.from.address`; `To`; `Subject`; `Date`; `Message-ID` on the From domain;
     `Auto-Submitted: auto-generated` (RFC 3834: every Phase 2 mail is automatic);
     `multipart/alternative` with the text part when the template has one. TLS per
     `notify.smtp.tls`; connect, command and data within `notify.smtp.timeout-ms`.
  4. Outcome, in one `TenantTx`: accepted → `SENT`, `sent_at`, `relay_message_id`, parts cleared,
     ack. A transient failure (connection, timeout, TLS handshake, a `4xx` reply) with attempts
     left → `QUEUED`, `next_attempt_at`, `last_error`, then `nak` with delay
     `notify.delivery.backoff-seconds` × 2^(attempts − 1), at most one hour. A permanent failure
     (a `5xx` reply, the checks of step 2, a message over the relay's size) or the last attempt
     (`notify.delivery.max-attempts`) → `FAILED`, `last_error`, parts cleared, ack.
- **At least once.** A crash between the relay's acceptance and step 4 leaves the row `SENDING`
  and the event unacked; JetStream redelivers after `ack_wait`, the lease has expired, and the
  message is sent again. A duplicate mail is the cost; a lost invite would be worse (D6).
- **Shutdown**: the consumer stops fetching; in-flight deliveries finish within the shutdown
  deadline, else their leases expire and another replica (or the restarted one) takes them.
- **No event leaves kn-notify** in Phase 2: the stream is its own work queue. Phase 3's flows
  and the activity timeline read the log (below), not events.

### Public API (JSON:API, kn-notify)

Base `/{slug}/api/notify/` (Q1: the `/api/` segment `notify`, owner kn-notify). Every route
follows spec p2/40's rules 1–10 through `kn-jsonapi`, and is in kn-protocol's
`openapi/notify/email-messages.yaml` with `x-kn-caller`.

**`POST /api/notify/email-messages`** — send. Edge route permission `SEND_EMAIL`, and kn-notify
checks it again from the caller's principal (`GET /internal/principals/{tenantId}/{userId}`).

```json
{"data": {"type": "email-messages",
  "attributes": {"to": "ada@example.com", "templateKey": "order.shipped", "locale": "de",
                 "variables": {"firstName": "Ada", "trackingUrl": "https://…"}},
  "relationships": {"record": {"data": {"type": "orders", "id": "019a…"}}}}}
```

| Order | Check | Answer |
|---|---|---|
| 1 | spec p2/40 rules 2 and 6 (media types, parameters, `data.type`, no `data.id`) | `406`, `415`, `400`, `409 TYPE_CONFLICT`, `403 CLIENT_ID_UNSUPPORTED` |
| 2 | attributes: `to` one addr-spec ≤ 254 (no display name, no CR/LF); `templateKey` the key grammar; `locale` optional, the tag grammar; `variables` an object ≤ `notify.variables.max-bytes` (default `{}`); no other attribute; `relationships` only `record`, a resource identifier whose `type` is a collection name and `id` a UUID | `400` field errors with the specific constraint code per field |
| 3 | `SEND_EMAIL` in the principal; user `ACTIVE` | `403 FORBIDDEN` |
| 4 | tenant `ACTIVE` | `404 TENANT_NOT_FOUND` |
| 5 | the tenant's API sends in the last hour < `notify.api.max-sends-per-hour` | `429 SEND_LIMIT_EXCEEDED`, `Retry-After` the seconds until the oldest counted send leaves the hour |
| 6 | a variant (locale choice) | `400 UNKNOWN_TEMPLATE` at `/data/attributes/templateKey` |
| 7 | `variables` against the variant's schema (spec p1/04's validator, one error per keyword) | `400` field error with the failing keyword/constraint code at `/data/attributes/variables/<name>` |
| 8 | render | `400 TEMPLATE_RENDER_FAILED` at `/data/attributes/templateKey`, `meta.part` (`subject`, `html`, `text`), the error without values |
| 9 | queue (Flow step 6) | `201`, `Location`, the message resource |

The record linkage is stored as given: kn-notify does not read core's records. A reader of the
log needs `VIEW_EMAIL_LOG`, and slice 30's timeline fetches a record's mail only after the record
read succeeded (D7). That is display: the server boundary stays `VIEW_EMAIL_LOG`.

**`GET /api/notify/email-messages`** — the log, newest first. Edge route permission
`VIEW_EMAIL_LOG`, checked again by kn-notify. Families: `filter[status]`,
`filter[templateKey]`, `filter[to]` (exact, case-insensitive), `filter[source]`, `filter[record]`
(the record id; with `filter[recordType]` to name its collection), each one value or a
comma-separated list; `sort` `createdAt` or `-createdAt` (default `-createdAt`, then `id`);
`page[number]`, `page[size]` (core's `query.page-size.default` and `.max-http`, read through the
settings client). No `include`, no `fields` beyond spec p2/40 rule 9. Anything else: `400
INVALID_QUERY`.

**`GET /api/notify/email-messages/{id}`** — one message; `404 NOT_FOUND` for an id the tenant
does not have (RLS: another tenant's id is not found).

**The `email-messages` resource:**

| Member | |
|---|---|
| `attributes` | `to`, `templateKey`, `locale`, `subject`, `status`, `attempts`, `lastError`, `source`, `createdAt`, `sentAt` |
| `relationships` | `record` (the linkage as sent, or `null`), `sentBy` (`users`, or `null` for a service) |
| `links.self` | `/{slug}/api/notify/email-messages/{id}` |

Never served: the rendered parts, the variables, `idempotency_key`, `relay_message_id`, the lease.

### The `notify.send` port (internal)

`POST /internal/notify/send` on kn-notify's internal listener (`KN_NOTIFY_INTERNAL_PORT` in a
split install; `kn serve`'s loopback listener), `KN_INTERNAL_TOKEN` compared in constant time.
Plain JSON, like every `/internal/**` route (spec p2/40 → Scope); errors in the error envelope.

```json
{"tenantId": "019a…", "to": "ada@example.com", "templateKey": "user.invite", "locale": "en-US",
 "variables": {"firstName": "Ada", "actionUrl": "https://…", "expiresAt": "…"},
 "source": "kn-identity", "idempotencyKey": "claim-link:019a…",
 "record": {"type": "users", "id": "019a…"}}
```

Steps 2, 4, 6–9 of the public table (no permission, no hourly cap: system mail is never held
back). `source` is required, `^[a-z][a-z0-9-]{0,63}$`, not `api`. `idempotencyKey` is optional,
≤ 200: a second call with the same (`tenantId`, `source`, `idempotencyKey`) answers `200` with the
first message and sends nothing, so a caller retrying after a timeout never mails twice. Answer
`201` (or `200`): `{"id", "status", "locale", "replayed"}`. Callers: kn-identity (slice 17);
core and Phase 3's flow step later. Per-caller credentials replace the shared token in Phase 4
(spec p1/06 X3).

### Permissions

kn-notify's package ships two `permissions` records (spec p2/04's catalog) and grants both to
System Administrator (`profile-system-permissions`, as a module package may: spec p2/04 C5):

| Name | Label | Grants |
|---|---|---|
| `SEND_EMAIL` | Send email | `POST /api/notify/email-messages` |
| `VIEW_EMAIL_LOG` | View the email log | the two `GET`s |

Today one permission, `MANAGE_EMAIL_TEMPLATES`, gates sending, the log and template admin
(`W/controller/EmailSendController.java:67`). Template admin is now the collection's
read and write permissions (above), so the three jobs are three grants (C6).

### Settings (kn-notify's package, owner `module:kn-notify`, namespace `notify`)

| Key | Type, bounds | Default | Scopes | Exposure |
|---|---|---|---|---|
| `notify.smtp.host` | hostname, ≤ 253, or `null` | `null` (no relay: every delivery fails `RELAY_NOT_CONFIGURED`) | P | platform |
| `notify.smtp.port` | integer 1–65535 | 587 | P | platform |
| `notify.smtp.tls` | `none`, `starttls`, `tls` | `starttls` | P | platform |
| `notify.smtp.credential` | the name of a vault credential, `^[a-z0-9][a-z0-9._-]{0,99}$`, or `null` | `null` (no authentication) | P | platform |
| `notify.smtp.timeout-ms` | integer 1000–120000 | 30000 | P | platform |
| `notify.from.address` | email, or `null` | `null` (every delivery fails `RELAY_NOT_CONFIGURED`) | P | platform |
| `notify.from.name` | string ≤ 100, or `null` | `null` (address only) | P N | admin |
| `notify.api.max-sends-per-hour` | integer 0–100000; at tenant scope at most the inherited value (`x-kn-check` `at-most-inherited`) | 200 (today's cap, `W/controller/EmailSendController.java:87-88`) | P T N | admin |
| `notify.templates.default-locale` | the locale grammar | `en` | P N | admin |
| `notify.variables.max-bytes` | integer 1024–262144 | 65536 | P | platform |
| `notify.message.max-bytes` | integer 65536–10485760 | 1048576 | P | platform |
| `notify.render.fuel` | integer 1000–10000000 | 100000 | P | platform |
| `notify.delivery.max-attempts` | integer 1–20 | 5 | P | platform |
| `notify.delivery.backoff-seconds` | integer 5–3600 | 60 | P | platform |
| `notify.delivery.lease-seconds` | integer 30–600 | 120 | P | platform |
| `notify.delivery.concurrency` | integer 1–64 | 8 | P | platform |
| `notify.stream.max-bytes` | integer 1048576–4294967296 | 268435456 | P | platform |
| `notify.core-call.timeout-ms` | integer 100–30000 | 2000 | P | platform |

A tenant's own relay and From address are Phase 5 (`notify.tenant-email-settings`: a `providers`
entry with a vault credential). The SMTP password is never a setting: `notify.smtp.credential`
names a vault credential (rule 5), and until the vault exists a named credential fails each
delivery with a clear error (design call 1). No tenant uses Kelta Next before Phase 7.

### Bootstrap config (kn-notify `serve` and `migrate`)

`DATABASE_*`, `NATS_*` (as core's); `SERVER_PORT`; `KN_INTERNAL_TOKEN` (secret);
`KN_ASSERTION_PUBLIC_KEYS`; `KN_CORE_URL` (required in a split install; `kn serve` wires it);
`KN_NOTIFY_INTERNAL_PORT` (required in a split install; must differ from `SERVER_PORT`). Nothing
about SMTP: those are settings. kn-notify declares its names (`kn_notify::config::VARS`); `kn`'s
`DECLARED_VARS` adds them.

### Wiring

Implementation clarification: released Phase 1 topology files retain their service/image set.
Phase 2 selects annotated overlays (`x-kn-phase: 2`) through the source-candidate/gate tooling:
`compose/overlays/p2.yaml` adds Mailpit to both topologies, `compose/overlays/split.p2.yaml` adds the Notify
service/migration and Edge URL, and `compose/overlays/p2.gate.yaml` removes Mailpit host ports from both
gate topologies. Phase 2 validation requires every new service and image; it never falls back to
a Phase 1 cohort. `KN_PHASE=2` enables the Mailpit platform settings in stack-origin/fixtures.
This preserves the specified Phase 2 product behavior while keeping the released Phase 1 gate
independently verifiable. No version tags or invented candidate digests bootstrap the graph.

- **kn-notify repo** (new, rule-10 path: none; its routes are not security paths beyond the
  edge's permission check): crates `kn-notify` (`service()`, the API, the worker, the store) and
  the binary `kn-notify` (`serve`, `migrate`); migrations `0001_notify_schema.sql` (schema, the
  table, RLS, kn-outbox's tables); `rust-ci.yml` with `postgres: true`, `nats: true`,
  `image: true`; `KN_DEPLOY_KEYS` for kn-sdk-rust.
- **kn** (kn-dev): `kn::services()` and `SPLIT_BINARIES` gain kn-notify; `kn::migrations()` and
  `kn::steps()` gain its migration and `provision-notify-stream` (after identity's step); `kn
  serve` serves kn-notify on the loopback listener (its internal route joins there, as identity's
  `GET /internal/jwks` does) and hands that address to the edge as the `kn-notify` upstream;
  `KN_NOTIFY_URL` and `KN_NOTIFY_INTERNAL_URL` are refused (`78`); readiness waits for kn-notify's
  startup tasks (schema at head, outbox partitions, `KN_NOTIFY` present, settings loaded); `kn
  outbox dead` covers `notify.outbox_dead`; `kn/Dockerfile` mounts kn-notify's deploy key.
- **kn-core**: vendors `packages/system-modules/kn-notify/` (`scripts/vendor-system-modules.sh`),
  and its loader applies a system module's tenant content (collections, records) like core's own
  with provenance `module:<id>` (if Phase 1's loader takes only `platform/` and `routes.json` from
  a system module, this is the change); the `message-templates` validator; `GET
  /internal/message-templates/{tenantId}/{key}`; `notify` reserved as a collection name through
  `api-prefixes.yaml` (Q1).
- **kn-edge**: the upstream `kn-notify` (`KN_NOTIFY_URL` in a split install; `kn serve` passes
  the loopback address); `target.service` `kn-notify` in the route schema and `kn-routes`.
- **Split stack** (`compose.split.yaml`): `kn-notify-migrate` (after `kn-identity-migrate`) and
  `kn-notify` (public 8080 for the edge, internal 8081), `KN_NOTIFY_IMAGE`; the edge gets
  `KN_NOTIFY_URL`. `distribution.yaml` gains the service and its image.
- **Mailpit** (`compose/infra.yaml`, so both topologies run it): the image pinned in
  `distribution.yaml`'s infrastructure; SMTP on 1025 (no auth, no TLS), its API on 8025 published
  to `127.0.0.1:${KN_DEV_MAILPIT_PORT:-8025}` in the dev stacks and not at all in the gate stacks
  (the runner reaches `http://mailpit:8025` on the stack's network).
- **Platform values** of the stacks: `notify.smtp.host` `mailpit`, `notify.smtp.port` 1025,
  `notify.smtp.tls` `none`, `notify.from.address` an `example.com` address. `scripts/stack-origin.sh`
  writes them on the dev and split stacks (it already writes the stack's platform values) and the
  gate's `fixtures.sh` on gate stacks.
- **Staging** (homelab-argo `kelta-next-staging/`): a kn-notify Deployment, a Mailpit in the
  namespace (no staging mail leaves the cluster), the same four platform values; check V9 in
  [`../ops/homelab-staging.md`](../ops/homelab-staging.md) §6.

### Observability

Metrics `notify_messages_total{source,status}`, `notify_delivery_seconds`,
`notify_delivery_failures_total{kind}` (`transient`, `permanent`, `exhausted`), and the
consumer's pending count from JetStream. Logs and spans carry the message id, the tenant id and the template key; never the recipient,
the variables or the parts (PII and secrets; today the worker logs the recipient,
`W/service/email/DefaultEmailService.java:367`).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A send names a stored template, never a subject or body: the caller cannot mail arbitrary content. | `W/controller/EmailSendController.java:28-35` |
| R2 | A send renders the template's subject and body with the caller's merge values and delivers to the one recipient given. | `W/service/email/DefaultEmailService.java:153-166` |
| R3 | A send of a template that does not exist is refused and nothing is sent. | `EmailSendController.java:120-124` |
| R4 | Sending through the public API needs a permission; reading the log needs one. | `EmailSendController.java:67`, `W/controller/EmailLogController.java:31` |
| R5 | API sends are capped per tenant per rolling hour, 200 by default; over the cap answers `429`. | `EmailSendController.java:87-88`, `:139-149` |
| R6 | A send answers at once with the log id and status `QUEUED`; delivery is asynchronous; a delivery failure never fails the caller and is recorded on the log entry. | `EmailSendController.java:128`, `DefaultEmailService.java:334-366` |
| R7 | Every send is logged: recipient, subject, status (`QUEUED`, `SENDING`, `SENT`, `FAILED`), error, source, the source record, created and sent times. | `MIG/V1__baseline.sql:734-750`; `W/repository/EmailRepository.java` |
| R8 | A recipient under `.invalid` is never handed to the relay; its log entry is `FAILED`. | `DefaultEmailService.java:337-345`, `:392-420` |
| R9 | A send may name the record it is about, and the log lists a record's mail, newest first. | `EmailSendController.java:115-118`, `EmailLogController.java:73-83` |
| R10 | Services send system mail through an internal route that is never routed by the edge, authenticated by the internal token. | `W/controller/InternalEmailController.java:25-32`, `:214-227` |
| R11 | System mail (invite, reset, password changed, account locked) uses system templates by key, and a tenant may override a template's wording; removing the override restores the system text. | `W/controller/EmailTemplatesController.java`; `MIG/V1__baseline.sql:3042-3048` |
| R12 | A template has a subject, an HTML body, an optional plain-text body and a variables schema. | `MIG/V1__baseline.sql:779-797` |
| R13 | Mail carries a From address and name from configuration; the Message-ID is on the From domain. | `W/service/email/SmtpEmailProvider.java` (class doc) |
| R14 | The log and the templates are per tenant: no tenant sees another's. | `MIG/V1__baseline.sql:752`, `:799` (RLS) |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | The send is a resource create: `POST /api/notify/email-messages` answers `201` with the `email-messages` resource and `Location`; the log is `GET` of the same collection with filters and paging. Today: `POST /api/email/send` answers plain `{emailLogId, status}`, and `GET /api/email/logs?collection=&recordId=&limit=`. | yes | Rule 2 (JSON:API 1.1, spec p2/40); one resource for the send and the log |
| C2 | Templates are the core config type `message-templates` (`key` + `locale` natural key) on the generic record API; override = edit, revert = `_revert`. The `/api/admin/email-templates` list, override and revert routes and the `/email-templates` page go: slice 19's generic editor edits the type. Today: `email_template` rows with tenant id `system`, copied on override. | yes | Same jobs with existing mechanisms (provenance, history, generic CRUD and editor); Guiding rule 10 (config as code); no shared rows (spec p1/03 C26) |
| C3 | Locale variants: a template is chosen by the recipient's locale, then its language, then `notify.templates.default-locale`. Today one variant per key. | yes (new) | The inventory row's decision (`notify.email-templates` why) |
| C4 | Template syntax is minijinja (`{{ name }}`), HTML-escaped in the HTML part, strict: an undeclared or missing variable fails the save or the send with `400`, never mails a raw `${name}`. Today `${name}` substitution, unescaped, unknown names left in place. Phase 7's converter rewrites tenant rows (`${x}` → `{{ x }}`). | yes | A value from a user (a name) could inject HTML into a mail today; a missing link must fail loudly |
| C5 | Every send goes through a template. The internal raw send (`/api/internal/email/send` with subject and body) and the invite route (`/api/internal/email/invite`) go; `notify.send` takes a template key. | no (internal) | Rule 1: wording is data a tenant can change; one port |
| C6 | `SEND_EMAIL` and `VIEW_EMAIL_LOG` (kn-notify's package, granted to System Administrator) replace `MANAGE_EMAIL_TEMPLATES` for sending and the log; template admin is the collection's `VIEW_SETUP` / `CUSTOMIZE_APPLICATION`. | yes | Least privilege per job; permissions are catalog data (spec p2/04) |
| C7 | The log is tenant-wide behind `VIEW_EMAIL_LOG`; a record's mail is a filter. Today the log is read only per record, with a check that the caller may read the record. Slice 30's timeline applies the record check. | yes | The timeline's source is a query over the log (Phase 2 design call 6); the log itself is an admin view |
| C8 | Delivery is durable: queued through kn-notify's outbox and a JetStream work queue, retried with backoff on transient failures up to `notify.delivery.max-attempts`, at least once. Today an in-memory `@Async` executor: a restart loses queued mail, and a failure is never retried. | yes (`attempts`, retries) | Rule 8 |
| C9 | Secret variables (`x-kn-secret`) never reach the subject, the log or an answer, and the rendered parts are cleared once the message is `SENT` or `FAILED`. Today the body is not stored, but logs carry recipients. | no | Rule 5: claim and reset links are credentials |
| C10 | SMTP and sender configuration are `notify.*` settings (platform; the From name also tenant); authentication names a vault credential. Today `spring.mail.*` and `kelta.email.*` properties plus a per-tenant SMTP override in `tenant` columns and the vault. | no | Rule 1, rule 5; tenant relays are Phase 5 |
| C11 | Every mail carries `Auto-Submitted: auto-generated`. Today only flow mail does. | yes (a header) | Every Phase 2 mail is automatic (RFC 3834) |
| C12 | `.invalid` failures and every other permanent failure are `FAILED` with a code in `lastError` (`RESERVED_RECIPIENT`, `RELAY_NOT_CONFIGURED`, `CREDENTIAL_UNAVAILABLE`, `RELAY_REJECTED`, `TOO_LARGE`, `ATTEMPTS_EXHAUSTED`). | yes | One readable failure vocabulary |
| C13 | `notify.send` takes an idempotency key: a retried call never mails twice. | no (internal) | Callers retry on timeout (rule 8) |
| C14 | The API cap is a setting (`notify.api.max-sends-per-hour`, P T N, a tenant may only lower it). Today a constant. | no | Rule 1 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Per-tenant SMTP override (`/api/admin/tenant/email-settings`, the tenant columns) | Phase 5, as a `providers` entry with a vault credential (`notify.tenant-email-settings`) | inventory decision; 10 requests in 30 days |
| Suppression list, unsubscribe, `List-Unsubscribe` | Phase 5 (`notify.suppression-unsubscribe`); only non-transactional flow mail used it | 0 requests |
| The `EMAIL_ALERT` flow action, Reply-To, attachments, replies with threading headers | Phase 3 (flows) and the mailbox and report modules that need them | `notify.email-alert-action` |
| The template columns `folder`, `related_collection_id`, `is_active`, `smtp_credential_id` | `folder` and the related collection were editor grouping (slice 19's editor groups by key prefix); an inactive template is a deleted row; a per-template credential is Phase 5's providers | `MIG/V1__baseline.sql:779-797` |
| The name-keyed system rows (`user_invite`, `password_reset`, `welcome`) | duplicates of the keyed rows, sent by today's SSO JIT invite only | `MIG/V1__baseline.sql:3050-3052` |
| `user.welcome`, `user.email_verification`, `user.mfa_enrolled`, `user.mfa_disabled` | no sender before Phase 5; they ship with their senders | — |
| `kelta.email.enabled=false` (a no-op service) | an unset `notify.smtp.host` fails each delivery visibly instead of dropping mail | `W/config/EmailConfig.java:79-115` |
| Log retention | a Phase 3 job type, like record versions (Phase 2 design call 5); built as `notify.email-log.retention`, spec p3/04 C14 | — |
| SES, SMS, push, in-app notifications | later phases and rows (`notify.ses-feedback`, `notify.push`, `notify.in-app-notifications`) | inventory |

## 5. Open questions

### Product decisions approved by Craig (2026-11-02)

Craig approved all three recommendations below. These are implementation decisions, not
evidence that the service or its routes have been built.

- **Q1. The `/api/` segment `notify`.** kn-notify's API needs a first segment under `/api/` that
  kn-core does not own; adding one to `public-api/api-prefixes.yaml` is a contract change only
  you make. *Recommendation:* add `notify` (owner kn-notify): one segment for the module's whole
  API (email now; SMS, push and in-app later), so `/api/notify/email-messages`. The alternative,
  `email-messages` as its own segment, needs a new segment per resource. Phase 4 decides how a
  platform module's routes look under protocol v2; until then this is the edge's ordinary
  prefix rule. Approval unblocks the contract prefix change and public routes; implementation
  must still land the prefix before wiring those routes.
- **Q2. Three grants instead of one.** `SEND_EMAIL`, `VIEW_EMAIL_LOG`, and template admin by the
  collection's permissions, where today one `MANAGE_EMAIL_TEMPLATES` does all three (C6).
  *Recommendation:* yes; System Administrator gets both new permissions from the package, so no
  admin loses a job, and a support profile can send without reading every tenant mail.
- **Q3. A tenant-wide log** (C7). Today only a record's log is readable, and only by a caller
  who may read the record. *Recommendation:* a tenant-wide log behind `VIEW_EMAIL_LOG` (an admin
  needs it to answer "did the invite go out?"), and the record check in slice 30's timeline.

### Design calls (recommended; the reviewer may overturn)

- **D1. Messages in kn-notify's schema, templates in core.** Above (Where things live). The log
  is the queue's rows: one store, and the rendered parts never sit in a generic collection.
  When protocol v2's storage adapters land (Phase 4), `email-messages` can become a collection
  bound to kn-notify's adapter without changing the resource.
- **D2. The send is a resource create.** `201` with the queued message (the resource exists
  once queued), not `202`: the client gets a URL to watch the status.
- **D3. Overrides are edits with provenance**, not a second row per tenant: Phase 1's provenance
  already keeps an edited package row through upgrades, and history already reverts.
- **D4. Keys are free text with a grammar**, not a catalog: the package's keys are rows, a
  tenant's own keys are rows; a `templateKey` that matches no row is the error.
- **D5. No template cache in kn-notify.** One internal read per send (at today's volume, a few
  hundred a day across all tenants) keeps rule 3 trivially true. A cache, if ever needed, fills
  only in a `ConfigChanged` handler for `message-templates`.
- **D6. At least once.** Delivery prefers a rare duplicate to a lost mail; `notify.send`'s
  idempotency key removes the caller-side duplicates.
- **D7. The record linkage is not verified** by kn-notify (it would need core's authorization of
  the caller on that record). The linkage only filters the log. The timeline asks for mail only
  after the record read succeeded; that is display, and `VIEW_EMAIL_LOG` stays the boundary.
- **D8. `kn-template` lives in kn-sdk-rust**, so kn-core's validator and kn-notify's renderer use
  one parser; Phase 3's prompt templates and flow mail reuse it.

### Contradictions with other specs

- The Phase 2 plan's row 07 names `POST /api/email/send`; spec p2/40 (JSON:API exactly) and C1
  replace it with `POST /api/notify/email-messages`. This PR updates the row.
- Spec p2/04 says modules ship their `permissions` "in Phase 4". kn-notify's package is vendored
  by kn-core and applied by `kn migrate` like the edge's and identity's, so its two permissions
  ship now; Phase 4 moves the package onto protocol v2 unchanged.

## 6. Test map

The original sixteen public jobs remain. Two additional black-box regressions exercise numeric
JSON variable comparisons/rendering in subject/HTML/text and JSON:API create/list/get resource,
negotiation and error contracts (p2/40). The resulting eighteen cases require configured Mailpit
when selected. Discovery/typechecks are not delivery evidence; both-topology live execution
remains pending.

Black-box cases are `acceptance/platform/tests/email.spec.ts` (Kelta Next; every case
`forSlice('p2/07')`, so it skips until the slice is built). Internal tests are named as the
implementer should write them (`<crate>::<module>::<test>`).

| Rule | Test | Where |
|---|---|---|
| R1, R2, R12, R13, C11 | `email.spec.ts › Email › a send renders the template and reaches the recipient` (subject, both parts, From, `Auto-Submitted`) | Kelta Next |
| C4 | `email.spec.ts › Email › variable values are escaped in the HTML part only`; `kn_template::tests::html_escapes_text_does_not`, `::strict_undefined_fails`, `::no_loader_refuses_include`, `::fuel_stops_a_loop` | Kelta Next; kn-sdk-rust unit |
| R3 | `email.spec.ts › Email › an unknown template key is refused and nothing is sent` | Kelta Next |
| C4, R1 | `email.spec.ts › Email › a missing required variable is refused and nothing is sent` | Kelta Next |
| R6, R7, C1 | `email.spec.ts › Email › the message is created QUEUED and its log entry ends SENT` | Kelta Next |
| R8, C12 | `email.spec.ts › Email › a .invalid recipient is never sent and is logged FAILED` | Kelta Next |
| R9, C7 | `email.spec.ts › Email › the log lists a record's mail, newest first` | Kelta Next |
| R4, C6 | `email.spec.ts › Email permissions › a member cannot send`, `› a member cannot read the log` | Kelta Next |
| R14 | `email.spec.ts › Email › another tenant's message is not found` (needs `TENANT_B_*`) | Kelta Next |
| C3 | `email.spec.ts › Email templates › the recipient's locale, then its language, then the default` | Kelta Next |
| R11, C2, D3 | `email.spec.ts › Email templates › a tenant edit of a package template is used, and a revert restores it` | Kelta Next |
| C4 (save) | `email.spec.ts › Email templates › a template with a syntax error is refused on save`, `› a template that uses an undeclared variable is refused`; `kn_core::notify::validator::tests::*` (each rule and code) | Kelta Next; kn-core unit |
| C9 | `email.spec.ts › Email templates › a secret variable may not be in the subject`, `› Email › a secret variable never reaches the log`; `kn_notify::store::it::parts_are_cleared_when_sent`, `::parts_are_cleared_when_failed` | Kelta Next; kn-notify integration |
| R5, C14 | `kn_notify::api::it::hourly_cap_answers_429_with_retry_after`, `::service_sends_are_not_capped`; the setting's `at-most-inherited` check is spec p1/04's | kn-notify integration |
| R6, C8 | `kn_notify::delivery::it::transient_failure_retries_with_backoff`, `::permanent_failure_fails_at_once`, `::attempts_exhausted_fails`, `::crash_while_sending_is_redelivered_after_the_lease` (a test relay that drops the connection), `::two_workers_never_send_one_message_twice_within_a_lease` | kn-notify integration (Postgres, NATS, a test SMTP server) |
| C8 | `kn_notify::store::it::message_and_outbox_row_commit_together`; the kn-outbox crash suite covers the relay | kn-notify integration |
| R10, C13 | `kn_notify::api::tests::internal_send_is_token_first_idempotent_and_bypasses_public_cap`, `kn_notify::api::tests::startup_gate_refuses_writes_and_internal_token_still_precedes_parsing`; `kn/tests/notify.rs › notify_send_reaches_smtp_sink_through_the_loopback_listener` (real child process + SMTP protocol sink, not Mailpit; pending CI execution) | kn-notify integration; kn integration |
| C12 | `kn_notify::delivery::it::unset_relay_fails_relay_not_configured`, `::named_credential_fails_credential_unavailable` | kn-notify integration |
| C10 | kn-core package check: every `notify.*` definition loads (`metadata::package::tests`), kn-protocol `npm run check` | kn-core unit; kn-protocol CI |
| R14 | `kn_notify::store::it::rls_hides_other_tenants` | kn-notify integration |
| JSON:API | the generic conformance suite of spec p2/40 over the three operations of `openapi/notify/email-messages.yaml` | `acceptance/api/` (spec p2/40) |
| Wiring | `kn/tests/compose.rs` (Mailpit in `compose/infra.yaml`; no host port in the gate stacks; `kn-notify` and its migrate in the split stack); `kn::tests::services_match_split_binaries`; the route-table snapshot `kn_notify::routes::tests::route_table` (rule 7) | kn unit; kn-notify unit |

**Fixtures the Phase 2 gate needs** (slice 39's `acceptance/gate/env.sh` and `fixtures.sh`):
`MAILPIT_URL` (`http://mailpit:8025` on the stack's network), the four `notify.*` platform values
of Wiring, and the suite's existing `ADMIN_TOKEN`, `MEMBER_TOKEN`, `TENANT_B_BASE_URL`,
`TENANT_B_TOKEN`. The platform suite's `cases:` count in `acceptance/gate/p1.yaml` grows by this
file's cases, which skip there as later-phase cases.

## 7. Contracts touched

kn-protocol (kelta-io/kn-protocol#32, merged 2026-11-02, ahead of the code):

- `openapi/notify/email-messages.yaml` (new): the three public operations, `x-kn-caller`.
- `openapi/internal/notify.yaml` (new): `POST /internal/notify/send` (kn-notify) and
  `GET /internal/message-templates/{tenantId}/{key}` (core), with their callers.
- `schemas/notify/email-message.v1.schema.json` (the resource's attributes),
  `schemas/notify/message-template.v1.schema.json` (a `message-templates` record),
  `schemas/internal/notify-send.v1.schema.json` (request and answer),
  `schemas/internal/message-template-variants.v1.schema.json` (core's answer).
- `packages/system-modules/kn-notify/`: `package.json` (namespace `notify`),
  `platform/setting-definitions.json` (the 18 settings), `routes.json` (the edge routes, target
  `kn-notify`). kn-protocol's check validates the file; `kn-routes`, which `kn migrate` and the
  edge run, refuses its `/api/notify` routes until Q1's prefix is listed, so kn-core vendors the
  package after the Q1 PR.
- `schemas/internal/edge-route.v1.schema.json`: `target.service` gains `kn-notify`.
- `errors.yaml`: `UNKNOWN_TEMPLATE` (400), `TEMPLATE_RENDER_FAILED` (400), `SEND_LIMIT_EXCEEDED`
  (429); field codes `templateSyntax`, `undeclaredVariable`, `secretVariable`.
- Not in this PR: `public-api/api-prefixes.yaml` `notify` (Q1); the package's collection and
  record files (`collections/message-templates.json`, `records/message-templates.json`,
  `records/permissions.json`, `records/profile-system-permissions.json`), written by the
  implementer with kn-core's loader change, in the formats of `schemas/metadata/package.v1`.

## 8. Docs to update

- kn-notify `CLAUDE.md` and `.claude/docs/` (new repo): the flow, the store, the worker, the
  settings, the test commands.
- kn-core `CLAUDE.md`: the `message-templates` validator, the internal template route, the
  vendored kn-notify package and the loader's system-module tenant content.
- kn-sdk-rust `CLAUDE.md`: `kn-template`.
- kn-dev `CLAUDE.md`: `kn serve` (kn-notify on the loopback listener, the edge's `kn-notify`
  upstream, `KN_NOTIFY_URL` refused), `kn migrate` (`provision-notify-stream`), `kn outbox dead`
  (the `notify` schema), the dev, split and gate stacks (Mailpit, the platform values),
  `distribution.yaml` (kn-notify, Mailpit).
- [`../ops/homelab-staging.md`](../ops/homelab-staging.md) §6: V9 (done in this spec's PR);
  homelab-argo `kelta-next-staging/README.md` → Verify: V9.
- [`README.md`](README.md) row 07: this spec (done in this spec's PR).
- `acceptance/platform/README.md`: the email case table and the inventory rows (done here);
  `inventory/features.yaml`: the test ids (`extract_acceptance.py --sync-features`, done here),
  `status` when built.
- This status line.
