# P6.05 — kn-support: the repo, mailboxes and inbound mail (security)

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [support gate evidence](../../reports/p6-support-gate.json), support v0.4.1). Implementation, 2026-11-22: the kn-dev part (`kn-sns`, kn-notify on it, kn-files'
> `message/rfc822` tests, the security path) in kelta-io/kn-dev#742, released as kn-sdk-rust
> `v0.43.0`; kn-support 0.1.0 in kelta-io/kn-support#1; its stack service (C27) and the black-box
> cases in the kn-dev PR that follows. The security review requirement applies to those PRs. The changes the
> build made to this spec are marked "As built" or folded into R24, C2, C3, C6, C10, C14, C19–C21, C25, C26
> and §6. The cases entered slice 11's gate. Drafted 2026-11-19. Craig approved the Phase 6 slice list on 2026-11-19 and decided
> its Q1 the same day: two of the tenants due to move use support mailboxes, so support (04–07) is
> built (`README.md` → Decisions). **Security slice**: the reviewer bot reviews this spec on its PR
> before Craig does, and §9 answers each finding. §5's one product question, Q1, is decided as
> recommended (Craig, 2026-11-19); the spec is written to it.
> **Security paths:** one new kn-dev entry, kn-sdk-rust's SNS crate `kn-sns` (C17, the verifier
> moved out of kn-notify, README design call 5), and kn-notify's use of it (C18; kn-notify is listed
> whole). kn-files' sniffer and default allow-list gain `message/rfc822` (C14; `kn-files/` is listed
> whole by spec p6/04). In kn-support, its own CODEOWNERS lists the inbound route, both verifiers,
> the credential handling, the S3 reader, the reply token, the MIME parser and the sanitizer (C26).
> Every code PR of this slice waits for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-support (new, `kelta-io/kn-support`), kn-sdk-rust (`kn-sns`, new), kn-notify (uses
> `kn-sns`), kn-files (C14), kn-dev (`compose/modules.yaml`, the Phase 6 test overlay,
> `acceptance/tenant-modules/kn-support/`, inventory) · **Extractor session:** the p6/05 extractor
> session, 2026-11-19 · **Implementer session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `0841659a`.

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/`:

- `MWC` = `controller/MailboxWebhookController.java`, `MAC` = `controller/MailboxAdminController.java`
- `IMA` = `service/mailbox/inbound/InboundMailAdapter.java`, `SSA` = `…/inbound/SesSnsInboundAdapter.java`,
  `GHA` = `…/inbound/GenericHmacInboundAdapter.java`
- `MIS` = `…/inbound/MailboxIngestService.java`, `MP` = `…/inbound/MimeParser.java`,
  `MTR` = `…/inbound/MailboxThreadResolver.java`, `NIM` = `…/inbound/NormalizedInboundMail.java`
- `MHS` = `service/mailbox/MailboxHtmlSanitizer.java`, `MVS` = `service/mailbox/MailboxVerpService.java`,
  `SIS` = `service/mailbox/SesInboundMailStore.java`, `MAG` = `service/mailbox/MailboxAccessGuard.java`,
  `UA` = `service/mailbox/UnattendedAddress.java`, `MSS` = `service/mailbox/MailboxSecretService.java`
- `MTRP` = `repository/MailboxThreadRepository.java`, `V191` = `kelta-worker/src/main/resources/db/migration/V191__support_mailbox.sql`
- `DOC` = `.claude/docs/specs/support-mailbox/README.md` and `aws-setup.md` (the reference's own design notes)

"Spec p4/NN", "p5/NN" and "p6/NN" are earlier slices, and their terms are used as defined there:
package, install, consent, principal, `writableBy: module`, module route, `public` route,
`UntrustedHeaders`, module setting, credential type, port call. The Phase 6 README's design calls
2, 4, 5, 7 and 11 apply.

## 1. Scope

Inventory rows: `support.mailbox-admin`, `support.inbound-ingest`.

A tenant runs a shared support inbox. Its admin creates a **mailbox** for an address
(`support@…`). Mail sent to that address reaches Kelta Next, is checked, parsed and sanitized, and
lands in a **thread** of the mailbox, beside the earlier mail of the same conversation. Attachments
are stored with the message. Agents read the threads (and, from slice 06, answer them).

This slice builds **kn-support**, a new out-of-tree repo, as a registered tenant-tier module on
`kn-module` (spec p4/10), the way kn-billing and kn-alerting are built (specs p4/12, p6/01):

- four package collections: mailboxes, inbound events, threads and messages (C2–C5);
- one `public` module route that takes inbound mail for a mailbox, from **Amazon SES through SNS**
  (C7–C9) or from a **generic HMAC sender** (C10);
- the ledger that dedupes deliveries by the provider's event id, then messages by their
  `Message-ID` (C6, C11);
- the MIME parser (C12), the allow-list HTML sanitizer (C13), attachments stored through kn-files'
  port (C14), and thread resolution: the reply token, then `In-Reply-To` and `References`, then the
  subject (C15, C16);
- a redrive job for deliveries that did not finish (C19);
- the setup page and the copy (C21);
- in kn-dev: kn-notify's SNS verifier moves into a kn-sdk-rust crate, `kn-sns`, which kn-notify and
  kn-support both use (C17, C18).

Slice 06 builds the console (claim, assign, status, replies) and mints the reply tokens this slice
verifies. Slice 07 builds SLAs, escalation and auto-reply. Neither changes a shape fixed here; each
adds fields (§5 → Hand-offs).

**Gate suites:** this slice moves none. Its black-box cases go in
`acceptance/tenant-modules/kn-support/` (`forSlice('p6/05')`), the suite slice 01 creates
(kelta-io/kn-dev#699). As in slice 01, the implementer writes them from §6 in the slice's kn-dev PR,
once that suite is on `main`; no gate list names the suite yet, so no count changes. Slice 11 adds
them to `acceptance/gate/p6.yaml`.

### Production usage (read 2026-11-19, aggregates only)

Read-only aggregates from the reference's production database (`default_transaction_read_only`),
counts only, no tenant identifiers. Every mailbox in production belongs to a tenant due to move.

| Fact | Count |
|---|---|
| Mailboxes | 3, in 2 tenants; all `SES_SNS`, all active, each with a pinned topic and a VERP domain; none with a CIDR allow-list; all at the default limits (25 MiB message, 20 attachments, 25 MiB each, 7-day subject window) |
| Inbound events | 51, all `SES_SNS`, all `ROUTED`, every one with an SNS `MessageId` and a stored raw copy; 21 in the last 30 days; first 2026-09-02, last 2026-11-13. 0 `DUPLICATE`, `REJECTED` or `FAILED` |
| Inbound messages | 44 (7 events' messages were deleted since). 42 carry a `Message-ID`, but only **31 distinct**: 4 `Message-ID`s arrived 3–5 times each, within 72 minutes, as separate SNS deliveries, so **11 of 42 are duplicate copies** the ledger did not catch (C11) |
| Message size (raw) | median 5.4 KB, 90th percentile 5.5 KB, largest 10.6 KB; 90 KB in the last 30 days |
| Bodies | 17 HTML and text, 6 text only, 21 neither (attachment-only mail); sanitized HTML median 428 characters, largest 859 |
| Attachments | 21, all `application/zip` DMARC aggregate reports, 1 per message at most (spec p6/04 §1) |
| Verdicts (SES) | 40 all `PASS`; 1 spam `FAIL`; 1 SPF and DMARC `GRAY`; 2 with no DMARC verdict; virus `PASS` on all 44 |
| Threading | 25 threads (12 open, 11 archived, 1 resolved, 1 spam). **0 joins by reply token** (no inbound recipient carried one; 1 outbound reply was ever sent), **0 by `In-Reply-To` or `References`** (no inbound message carried either), **19 by subject**: the 11 duplicate copies, and 8 genuine follow-ups from the same sender |
| Auto-submitted, bulk, bounce | 0 flagged |
| Member access | 5 rows, all `USER` and `MANAGER`; every member holds every mailbox of their tenant |
| Requester verified | 0 threads |

So the jobs are real and small: a few mails a day, all from SES with an S3 action, all small. The
subject fallback is the only threading rule prod ever used, and the `Message-ID` dedupe would have
removed a quarter of the stored mail. Both stay. Mailbox roles never told two members apart (Q1).

### Terms

| Term | Meaning |
|---|---|
| mailbox | A `kn_support_mailboxes` record: one address that receives mail, its provider and its limits. |
| mailbox key | The mailbox's `key` field: the last path segment of its inbound URL. An identifier, not a secret: it sits in provider consoles and logs. |
| inbound URL | `{platform.public-base-url}/{slug}/modules/kn-support/inbound/{key}`. The setup page shows it. |
| delivery | One `POST` to the inbound URL. |
| provider | How a mailbox's mail arrives: `ses` (SES receipt rule → SNS) or `hmac` (a sender that signs raw MIME). Set on the mailbox, never by the request. |
| event | A `kn_support_inbound_events` record: the ledger row of one delivery. |
| thread | A `kn_support_threads` record: one conversation of a mailbox. |
| message | A `kn_support_messages` record: one mail in a thread. |
| reply token | The signed thread reference in a reply address, `<local>+r<thread><tag>@<domain>` (C15). Slice 06 mints it; this slice verifies it. |
| closed thread | A thread whose `status` is `resolved`, `closed`, `spam` or `archived`. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A mailbox has a name, an address unique within the tenant, a provider, limits, and an active flag. Only an admin creates, edits and deletes mailboxes. Deleting a mailbox deletes its threads, messages and attachments. | `MAC:139-217`; `V191` (`mailbox_address_key`, cascades) |
| R2 | A delivery is routed by its URL's mailbox key **only**. `To`, `Cc`, `Delivered-To`, `X-Original-To` and SES's `destination` are attacker-controlled and never choose a mailbox. | `DOC` "Routing uses only the URL's mailboxKey"; `MWC:110` |
| R3 | The verifier is chosen by the mailbox's provider, never by the request, so a caller cannot pick the weakest. | `IMA:8-11`; `DOC` |
| R4 | Every delivery is authenticated, and before anything else reads the payload, the subscription-confirmation path included. | `MWC:154-159`; `IMA:28-31` |
| R5 | SES: the SNS signature must verify **and** the message's `TopicArn` must be the mailbox's pinned topic; a valid signature alone proves only that some AWS account signed. | `SSA:86-95`; `DOC` "Signature alone is not enough for SES" |
| R6 | A subscription confirmation is confirmed only after verification, and only by fetching a `SubscribeURL` on an SNS host. An unsubscribe confirmation is never acted on. | `SSA:53-84` |
| R7 | SES's setup notification, and any notification that is not a received mail, creates no thread. | `SSA:115-120` |
| R8 | SES with an S3 action: the notification names the stored object, and the full raw MIME is read from S3. An inline `content` (SES's SNS action) is used as is. | `SSA:122-141`; `SIS:61-74`; `DOC` aws-setup (S3 action, not an SNS action: the SNS action caps the mail size) |
| R9 | HMAC: the sender posts raw RFC 5322 bytes with a header `t=<unix seconds>,v1=<hex HMAC-SHA256>` over `t + "." + body`; the timestamp must be within 300 s; the comparison is constant-time; the current **and** the previous secret verify while a rotation overlaps, and an expired previous secret does not. | `GHA:1-89`; `MWC:193-208`; `MAC:219-247` |
| R10 | A delivery is recorded in a ledger **before** it is parsed, so a message that crashes the parser is not retried forever. A delivery whose provider event id (SNS `MessageId`) was seen before is a no-op; without a provider id, the body's SHA-256 is the key. | `MWC:171-180`; `V191` (`uq_mailbox_inbound_event_*`) |
| R11 | The raw message is stored before parsing, so it can be parsed again. | `MIS:65-71` |
| R12 | A message over the mailbox's size limit is refused, not truncated. Attachments beyond the per-message count or over the per-attachment size are dropped and the message is kept. | `MP:44-47`, `:173-182`; `V191` defaults 25 MiB, 20, 25 MiB |
| R13 | MIME walking: attachment-ness is decided first, by disposition or filename, not by type; of `multipart/alternative` the **last** text and HTML parts win; a `message/rfc822` part is kept whole as an attachment and never descended into; a non-text part without a disposition is an attachment; nesting stops at depth 20; an unreadable part is skipped, not fatal. | `MP:90-167` |
| R14 | Headers are decoded (RFC 2047); the first `From` address is lower-cased; filenames lose path separators, control characters, bidi overrides and zero-width characters, and an empty one becomes `attachment`. Bodies over 256 KiB characters are truncated, marked so. | `MP:192-330` |
| R15 | Mail is marked **bulk** (`Precedence` bulk/junk/list, or a `List-Id`/`List-Unsubscribe`/`List-Help` header), **bounce** (`Return-Path: <>` or `multipart/report`), **auto-submitted** (`Auto-Submitted` other than `no`), or from an **unattended** address (local part `noreply`, `no-reply`, `mailer-daemon`, …, matched by leading token). Such mail needs no reply. | `MP:250-270`; `UA:1-67`; `MIS:137-150` |
| R16 | HTML is sanitized **once, at ingest**, by an allow-list built up from nothing: listed elements and attributes only; links keep `http`, `https`, `mailto` only, checked after entity decoding, and get `rel="noopener noreferrer nofollow"` and `target="_blank"`; remote images are never loaded but parked for an explicit load; `cid:` images are mapped to their part; comments are dropped; input over 2 MiB or 50,000 nodes is refused and the text body kept. | `MHS:1-163` |
| R17 | When a message has no text part, its text is rendered from the sanitized HTML. Zero-width, bidi and control characters (but newline and tab) are removed from the text a human reads. | `MP:336-360`; `MIS:88-90` |
| R18 | Thread resolution, strongest first: (0) a reply token in a recipient address, whose signature verifies; (1) `In-Reply-To` naming a message of the mailbox; (2) any id in `References`, newest first; (3) the same normalized subject from the same requester, with the thread's last message within the mailbox's window (default 7 days, off at 0); else a new thread. A token whose signature fails counts as no token, never as a refusal. | `MTR:30-74`; `MVS:63-90`; `MTRP:44-61` |
| R19 | A message that resolves to a closed thread opens a **new** thread linked to the old one; it never reopens it. The subject rule never matches a closed thread. | `MTR:75-93`; `MTRP:63-70` |
| R20 | Subject normalization strips any run of reply and forward prefixes (`re`, `aw`, `fw`, `fwd`, `tr`, `antw`, `sv`, `vs`, `vb`, `res`, each optionally `[n]`; here the install setting `subject-prefixes`, C24), collapses white space, lower-cases, and caps at 255. | `MTRP:321-336` |
| R21 | A virus verdict of `FAIL` keeps the message but stores none of its attachments, and marks the thread spam; a spam verdict of `FAIL` marks the thread spam. An SPF failure alone never drops mail. | `MIS:84-117`; `DOC` Traps |
| R22 | SES's verdicts (SPF, DKIM, DMARC with its policy, spam, virus) are stored as received. A generic sender's self-reported verdicts are never accepted: its mail has none. | `SSA:143-162`; `GHA:96-102` |
| R23 | An attachment's type is read from its bytes; the sender's declared type is kept for display only. | `MIS:173-206` |
| R24 | Who may read a mailbox's mail is decided per tenant; a caller without access gets `404`, never `403`, for a thread or mailbox. **As built:** a caller with no read grant on the collection gets core's `403 FORBIDDEN` for it (the platform's answer, which names the collection, never a record); a caller who may read the collection but not a record gets `404`. | `MAG:1-118` |
| R25 | One tenant's mailboxes, mail and ledger never reach another tenant, and another tenant's mailbox key does not route. | `V191` (RLS on every table) |

## 3. Deliberate changes

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Identity and manifest.** Module id `kn-support`, `tier: tenant`, runtime `http`, on `kn-module` (spec p4/10). The platform operator registers its version; a tenant admin installs it with consent (spec p4/03). One deployment serves every install. The first install sends `allowDestructive: true` (`writableBy` collections, as kn-billing's).<br><br>**Manifest:**<br>- `permissions.objects`: `read` on `kn_support_mailboxes`; `read`, `create`, `edit` on `kn_support_inbound_events`, `kn_support_threads` and `kn_support_messages`; `system: []`.<br>- `routes`: C7's one route.<br>- `jobs`: `redrive` (C19).<br>- `requires`: `{port: "kn-files.attachments", version: 1}` (C14).<br>- `credentials`: `inbound-hmac` and `reply-token`, each of type `kn-support-signing-key`; `ses-s3` of type `kn-support-aws-s3` (C20).<br>- `egress.hosts`: the S3 hosts of `KN_SUPPORT_S3_HOSTS`, the store host of `KN_SUPPORT_FILES_HOSTS` and the SNS hosts of `KN_SUPPORT_SNS_CERT_HOSTS` with each listed region filled in (C22), labelled "declared by the module" (spec p4/04 C26). | yes (consent) | README design calls 1, 2. Consent names only what this slice uses. Slice 06 widens it (the `kn-notify.send` port, its routes); an upgrade shows the widening |

### Data

Every collection is a package collection, `kind: data`, written as in spec p6/01 C2–C6 ("lookup"
is `LOOKUP`, "master" is `MASTER_DETAIL`, per spec p1/08 C22). Slices 06 and 07 add fields and
picklist values; they rename or retype none of these.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C2 | **`kn_support_mailboxes`**, tenant-edited.<br><br>**Fields:**<br>- `name`: `STRING`, required, max 100;<br>- `key`: `STRING`, required, unique, `immutable`, `^[a-z0-9][a-z0-9-]{0,62}$`, the mailbox key;<br>- `address`: `EMAIL`, required, unique, max 254, lower case (`^[^A-Z]*$`), the address mail is sent to;<br>- `description`: `TEXT`;<br>- `provider`: `PICKLIST` `ses` \| `hmac`, required, default `ses`;<br>- `sesTopicArn`: `STRING`, `^arn:aws(-[a-z]+)*:sns:[a-z0-9-]+:[0-9]{12}:[A-Za-z0-9_-]{1,256}$` (p5/13 C15's grammar);<br>- `sesBucket`: `STRING`, S3 bucket-name grammar `^[a-z0-9][a-z0-9.-]{1,61}[a-z0-9]$`;<br>- `replyDomain`: `STRING`, a DNS name, max 253 (the domain of reply tokens, C15);<br>- `maxMessageBytes`: `INTEGER`, 1–41943040, default 26214400 (the effective cap is the smaller of this and kn-files' effective upload limit, C11);<br>- `maxAttachments`: `INTEGER`, 0–100, default 20;<br>- `maxAttachmentBytes`: `INTEGER`, 1–41943040, default 26214400;<br>- `subjectThreadingDays`: `INTEGER`, 0–90, default 7 (0 turns the subject rule off);<br>- `active`: `BOOLEAN`, default true.<br><br>Packaged validation rules (spec p6/01 C9): `ses-needs-topic` refuses `provider = ses` with no `sesTopicArn` (`errorField: sesTopicArn`); `ses-needs-bucket` refuses `provider = ses` with no `sesBucket` (`errorField: sesBucket`); `hmac-has-no-topic` refuses `provider = hmac` with a `sesTopicArn` or `sesBucket` (`errorField: provider`). Messages `module.kn-support.error.*`.<br><br>**As built:** no collection of C2–C5 sets a display field: kn-protocol's package `collections` record takes only `displayFieldId`, a field id a package cannot know before install. The setup views name the columns they show. | yes | R1, R2, R3, R12, R18. The mailbox is the tenant's configuration, a record the admin edits on the setup page; the platform's grants, validation and audit apply. 40 MiB is SES's own cap on a received mail. The key is a readable slug, not 32 random bytes: authentication is always required (C8, C10), and the tenant is already in the path, so a guessable key opens nothing |
| C3 | **`kn_support_inbound_events`**, `writableBy: module` (spec p4/12 C32). The ledger, one row per delivery that passed verification.<br><br>**Fields:**<br>- `mailbox`: master to `kn_support_mailboxes`;<br>- `provider`: `PICKLIST` `ses` \| `hmac`, required;<br>- `providerEventId`: `STRING`, required, max 255: the SNS `MessageId`, or `sha256:<hex>` of the body for `hmac`;<br>- `status`: `PICKLIST` `received` \| `routed` \| `duplicate` \| `ignored` \| `failed`, required, default `received`;<br>- `reason`: `STRING`, max 64, a code (C6), never a provider's text;<br>- `attempts`: `INTEGER`, default 0;<br>- `lastAttemptAt`: `DATETIME` (also the re-run lease, C11);<br>- `sourceBucket`, `sourceKey`: `STRING` (max 63, max 1024): where SES stored the mail;<br>- `rawSize`: `INTEGER`;<br>- `spf`, `dkim`, `dmarc`, `dmarcPolicy`, `spam`, `virus`: `STRING`, max 20: SES's verdicts (C9), written by the claim, so a re-run applies them (C19); none for `hmac`;<br>- `message`: lookup to `kn_support_messages`.<br><br>`uniqueConstraints: [{fields: [mailbox, providerEventId]}]`. The raw copy is the event's kn-files attachment (C14). | yes (admins read it) | R10, R11. The unique pair is the claim: one create decides, so two concurrent deliveries of one event cannot both ingest. Admins see every delivery and its outcome, which the reference showed nowhere |
| C4 | **`kn_support_threads`**, `writableBy: module`.<br><br>**Fields:**<br>- `mailbox`: master to `kn_support_mailboxes`;<br>- `subject`: `STRING`, max 500;<br>- `normalizedSubject`: `STRING`, max 255 (R20);<br>- `requesterEmail`: `EMAIL`, required, max 254;<br>- `requesterName`: `STRING`, max 200;<br>- `status`: `PICKLIST` `open` \| `waiting` \| `resolved` \| `closed` \| `spam` \| `archived`, required, default `open`;<br>- `needsReply`: `BOOLEAN`, default true (false for R15's mail);<br>- `parent`: lookup to `kn_support_threads` (R19);<br>- `messageCount`: `INTEGER`, default 0;<br>- `lastMessageAt`, `lastInboundAt`: `DATETIME`;<br>- `originEvent`: lookup to `kn_support_inbound_events`, the event that created the thread.<br><br>`uniqueConstraints: [{fields: [originEvent]}]`, so a re-run of one event cannot open a second thread (C11). | yes | R18, R19, R21. `needsReply` is what slice 06 (refuse a reply) and slice 07 (start no SLA clock) read, so R15 is decided once at ingest |
| C5 | **`kn_support_messages`**, `writableBy: module`.<br><br>**Fields:**<br>- `thread`: master to `kn_support_threads`;<br>- `mailbox`: lookup to `kn_support_mailboxes`;<br>- `direction`: `PICKLIST` `inbound` \| `outbound`, required;<br>- `kind`: `PICKLIST` `email` \| `note`, required, default `email`;<br>- `dedupeKey`: `STRING`, required, max 64 (C11);<br>- `messageId`, `inReplyTo`: `STRING`, max 998;<br>- `references`: `TEXT`;<br>- `fromAddress`: `EMAIL`, max 254; `fromName`: `STRING`, max 200;<br>- `toAddresses`, `ccAddresses`: `TEXT`; `replyToAddress`: `STRING`, max 254;<br>- `subject`: `STRING`, max 500;<br>- `bodyText`: `TEXT`; `bodyHtml`: `TEXT`, the **sanitized** HTML only (C13); `snippet`: `STRING`, max 300;<br>- `bodyTruncated`, `htmlDropped`: `BOOLEAN`, default false;<br>- `blockedImages`: `INTEGER`, default 0;<br>- `headers`: `JSON`, the kept headers (C12);<br>- `spf`, `dkim`, `dmarc`, `spam`, `virus`: `STRING`, max 20; `dmarcPolicy`: `STRING`, max 20;<br>- `autoSubmitted`: `STRING`, max 40; `bulk`, `bounce`, `unattended`: `BOOLEAN`, default false;<br>- `attachmentsDropped`: `INTEGER`, default 0;<br>- `rawSize`: `INTEGER`;<br>- `sentAt`, `receivedAt`: `DATETIME`;<br>- `inboundEvent`: lookup to `kn_support_inbound_events`, the event that created the message.<br><br>`uniqueConstraints: [{fields: [mailbox, dedupeKey]}]`. Slice 06 writes `outbound` and `note` rows. | yes | R13–R17, R22. The raw HTML is not stored as a field: it stays in the raw copy (C14), so no generic read path can serve unsanitized markup. Reference stored both (`body_html`, `body_html_sanitized`) |

### Inbound mail

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **Codes.** An event's `reason` is one of: `mailbox-inactive`, `duplicate-message` (C11), `too-large`, `too-complex` (C12), `unparseable`, `raw-copy-refused` (C14), `busy` (C12), `source-missing`, `source-forbidden`, `source-unavailable`, `files-unavailable`, `bucket-not-pinned` and `bad-object-key` (C9), `attempts-exhausted` (C19), `platform-unavailable` (the platform's API or a port answered unavailable: the event stays `received` for C19). A notification that is not received mail creates no event (C9), so it has no code. Logs and metrics carry the mailbox id, the provider, the status and the reason, never an address, subject, body, header value, secret or signature. | yes | Rule 5; a closed set of codes an admin can act on |
| C7 | **One `public` module route** in `module-routes.json` (spec p4/06 C1): key `inbound`, `POST /inbound/*`, `auth: public`, `kind: http`, `timeoutMs` 30000, `maxBodyBytes` 4194304 (the platform's maximum). Its public URL is the inbound URL (§1 Terms). The handler, in order: (1) the path's last segment must be a mailbox key (C2's pattern), else `404`; (2) the mailbox is read through the records API as the install's principal, `filter[key]=<key>`, which reads only the install's tenant; none → `404`; (3) the mailbox's `provider` picks C8 or C10; (4) after verification, an inactive mailbox records an event `ignored` (`mailbox-inactive`) and answers `200`. Every answer has no body. A mailbox read that fails or times out answers `503`. Every module `5xx` reaches the sender as core's `502 MODULE_ERROR` (spec p4/06 C16), which SNS and an HMAC sender retry like any `5xx`. The handler's own budget is 25000 ms, under the route's 30000, so it always answers before core's `504` (C23). | yes | R2–R4, R25. One route serves every mailbox: a route is per install (spec p4/06), and the path segment names the mailbox within it. Verifying before the active check means an anonymous caller cannot learn which mailboxes are paused. The reference answered `200` to every forgery (`MWC:42-48`); here a forgery is `401` or `403`, as spec p5/13 C14 does for kn-notify, so a misconfigured sender shows its failure in its own delivery logs, and SNS's bounded retries stop on their own |
| C8 | **SES through SNS**, with `kn-sns` (C17). The body is read up to 524288 bytes (more is `413`), then kn-sns runs spec p5/13 C14's steps 1–6 in order with this mailbox's policy: the topic list is `[sesTopicArn]`; `SignatureVersion` at least the install setting `sns-min-signature-version` (`1` or `2`, default `2`); `Timestamp` at most `sns-max-age-seconds` old (60–86400, default 3600) and at most 300 s ahead; the certificate URL on a host of `KN_SUPPORT_SNS_CERT_HOSTS` with the region token (C22); the certificate chaining to a trusted root and naming a subject of `KN_SUPPORT_SNS_CERT_SUBJECTS`; the signature. Each failure answers kn-sns' status (`400` shape, `403` everything else, `503` when the certificate cache is busy). Then by `Type`: a `SubscriptionConfirmation` is confirmed by spec p5/13 C18's rules through kn-support's egress (C22): `200`, `403` or `503`; an `UnsubscribeConfirmation` is logged and answers `200`, never fetched; a `Notification` goes to C9. | yes | R4–R6. The same verifier and the same answers as kn-notify's SES route, so one tested implementation guards both. The topic pin is per mailbox, so a tenant's two mailboxes cannot take each other's mail |
| C9 | **The SES notification.** `Message` must be a JSON object, else `400`. An absent or different `notificationType` than `Received` (SES's setup notification, a bounce or delivery notice sent to the wrong topic) answers `200` and records nothing (R7). Otherwise:<br>- the verdicts are `receipt.spfVerdict.status`, `dkimVerdict`, `dmarcVerdict`, `spamVerdict`, `virusVerdict` and `receipt.dmarcPolicy`, each kept only when it is one of `PASS`, `FAIL`, `GRAY`, `PROCESSING_FAILED`, `DISABLED` (DMARC policy: `none`, `quarantine`, `reject`);<br>- the envelope recipients are `receipt.recipients` (at most 100 addresses), used only for the reply token (C15);<br>- with a non-empty `content`, the raw message is that content, base64-decoded when `receipt.action.encoding` is `BASE64`, else its UTF-8 bytes;<br>- else `receipt.action.type` must be `S3` with `bucketName` and `objectKey`, else `400`. `bucketName` must equal the mailbox's `sesBucket`, else the event is recorded `failed` (`bucket-not-pinned`) and the answer is `200`. `objectKey` must be 1–1024 bytes of UTF-8 with no control character, no empty segment and no `.` or `..` segment (split on `/`), else `failed` (`bad-object-key`); the S3 path is built from the bucket and each segment percent-encoded as SigV4 canonicalizes it, never normalized. The bucket and key go on the event as `sourceBucket`, `sourceKey`.<br><br>Then the ledger claim (C11) with `providerEventId` = the SNS `MessageId`, and ingest (C11–C16). | yes | R7, R8, R22. The S3 action carries mail of any size SES accepts. The bucket pin is a second line behind the topic pin: whoever can publish to the topic still reads only the bucket the admin named, and the key rules stop a key from leaving it |
| C10 | **The generic HMAC sender.** The body is the raw message, `Content-Type` `message/rfc822`. In order, each failure answering `401` with no body, before any secret is read where it can be: (1) the one header `Inbound-Signature` (from `UntrustedHeaders`; not a `kn-*` name, because kn-edge and kn-module drop every client `kn-*` header on a public route) parses as comma-separated `k=v` pairs with exactly one `t` (decimal seconds) and one or two `v1` (64 hex digits each), else `401`; (2) `abs(now − t)` is at most the install setting `hmac-tolerance-seconds` (60–3600, default 300), else `401`; (3) the credential `inbound-hmac` (C20) is read from the secret cache (C20), and a read that fails for good (`CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NOT_DECLARED`, `MODULE_NOT_ACTIVE`) answers `401`, a transient one `503`; (4) `hex(HMAC-SHA256(secret, t + "." + slug + "." + key + "." + body))`, with `slug` the install's tenant slug and `key` the mailbox key (the last two segments of the inbound URL's path), is compared in constant time (`subtle`) with every `v1`, for `current` and then for `previous` while `previousUntil` is in the future; no match is `401`. Then the ledger claim with `providerEventId` = `sha256:` and the hex SHA-256 of the body, and ingest. The body's size is at most the route's 4194304 bytes; a larger message must come through SES. Every refusal logs a reason code (`no-header`, `bad-header`, `stale`, `no-secret`, `no-match`) at `info`. | yes | R9, R22. The tenant slug and the mailbox key in the signed string bind a signature to one mailbox of one tenant, so the install's one HMAC secret (C20) cannot be replayed from one mailbox's sender to another, nor from one tenant to another that shares a sender and its secret. The header check comes before the credential read, so anonymous posts cannot spend the install's credential-read budget (spec p4/04 C24 (6)), as kn-billing's webhook does (spec p4/12 C9) |
| C11 | **The ledger, the lease and the dedupe.** **Claim:** create the event (`received`, `attempts` 1, `lastAttemptAt` now). A unique violation on `(mailbox, providerEventId)` means the delivery arrived before. If that event is `routed`, `duplicate`, `ignored` or `failed`, answer `200` with nothing done. If it is `received` with `lastAttemptAt` within the last 60 s, another run holds it: answer `503`, so the sender retries later. Else **take the lease:** update the event with `If-Match` (spec p6/02 C21), setting `lastAttemptAt` now and `attempts` + 1; losing that race (`ClientError::Stale`, `409 STALE_WRITE`) is the same `503`. The redrive job (C19) takes the same lease. One run at a time holds an event, and `attempts` loses no count.<br><br>**Raw copy:** for SES the raw message is read (inline, or C9's S3 object, C20), then stored (C14) before parsing. A raw message over `maxMessageBytes`, or one kn-files refuses as too large, records `failed` (`too-large`); one it refuses for any other reason records `failed` (`raw-copy-refused`). A raw copy is never dropped silently.<br><br>**Resume:** each record a run creates names its event: the thread's `originEvent`, the message's `inboundEvent`. A unique violation on a record whose event is this event is the run's own earlier work: it is read and the run continues from it.<br><br>**Message dedupe:** after parsing, `dedupeKey` is the hex SHA-256 of `"mid\n" + lower(Message-ID without angle brackets) + "\n" + lower(From address) + "\n" + <content digest>`, where the content digest is the SHA-256 of the normalized subject, the text body and each attachment's SHA-256 in order. It takes this form only when both the `Message-ID` and the `From` exist and SES's DMARC verdict is not `FAIL`; otherwise the key is the hash of `"event\n" + <event id>`. Creating the message under `(mailbox, dedupeKey)` decides. A unique violation on another event's message means the same mail is already stored: the event becomes `duplicate` (`duplicate-message`), with `message` set to the existing one.<br><br>**Answer:** `200` once the event is `routed`, `duplicate`, `ignored` or `failed`. A failure after the claim leaves the event `received` for the redrive job (C19). The answer is then `200` when the mail is recoverable without the sender: SES with an S3 source on the event, or any delivery whose raw copy is stored. Otherwise it is `503`, so the sender retries; this covers inline SES content and HMAC mail whose raw copy did not store. | yes | R10, R11. Prod shows the gap: 11 of 42 stored messages were copies of 4 mails, each a separate SNS delivery, so the event id alone never caught them. A `Message-ID` and `From` are both chosen by the sender, so the key also binds the content: a stranger who learns a `Message-ID` cannot pre-empt the real mail with other content. Mail that failed DMARC never dedupes against another delivery. The lease and the per-event lookups make a re-run, a redelivery during a slow run and the redrive job converge on one thread and one message, as kn-billing's ledger does (spec p4/12 C10) |
| C12 | **The MIME parser** (`crates/kn-support/src/mime/`, on `mail-parser`, Apache-2.0 or MIT). **Before** `mail-parser` builds anything, a linear pre-scan of the raw bytes reads each `Content-Type` boundary and counts parts and nesting, `message/rfc822` bodies included; more than 1000 parts or 20 levels records `failed` (`too-complex`). `mail-parser` is then called so that it does not parse a `message/rfc822` part's body (R13 keeps it whole). Each parse also takes, from one process-wide budget of `KN_SUPPORT_INGEST_MAX_BYTES` (C22), permits equal to 8 times the raw size, waiting at most 5000 ms; a wait that fails leaves the event `received` (`busy`) for C19, so concurrent large mails across every install cannot exhaust memory. R13's walk and R14's decoding then run, with: at most 20 levels; at most 1000 parts walked; the kept headers `Message-ID`, `In-Reply-To`, `References`, `Date`, `Subject`, `From`, `To`, `Cc`, `Reply-To`, `Return-Path`, `Auto-Submitted`, `Precedence`, `List-Id`, `List-Unsubscribe`, `List-Help`, `X-Auto-Response-Suppress`, `Content-Type`, `Authentication-Results`, `Received-SPF`, `X-Original-To` and `Delivered-To`, each its first value, at most 2000 characters; `References` at most 50 ids; `To` and `Cc` at most 100 addresses each; R15's flags, with the unattended tokens from the install setting `unattended-local-parts` (array of 1–100 lower-case tokens; default `mailer-daemon`, `postmaster`, `no-reply`, `noreply`, `do-not-reply`, `donotreply`, `bounce`, `bounces`, `notifications`, `notification`); a body over 262144 characters truncated with `bodyTruncated: true`; R17's text rules on the body text, the subject and every display name; `snippet` the first 300 characters of the normalized text. Attachments: R12's limits from the mailbox (`maxAttachmentBytes` also capped by kn-files' effective limit, which C14's port enforces), each dropped one counted in `attachmentsDropped`; R14's filename cleaning, then at most 255 characters; `Content-ID` without angle brackets; `inline` when it has a `Content-ID` or an `inline` disposition. A message that cannot be parsed at all records `failed` (`unparseable`). | yes | R12–R15, R17. The pre-scan and the byte budget bound the parse itself, not only the walk: any internet sender can post a part bomb up to `maxMessageBytes`, and one deployment serves every tenant. A maintained parser instead of a hand walk; the walking rules are this module's and are tested (§6). `mail-parser` decodes charsets and encoded words, so the reference's mojibake cases are covered by its corpus plus ours. Rule 1: the unattended list is a setting, since two tenants may disagree |
| C13 | **The allow-list sanitizer** (`crates/kn-support/src/sanitize/`, on `html5ever`'s tree builder, MIT or Apache-2.0, the parser kn-notify uses, spec p5/13 D19). It parses the HTML into a tree and writes out only what the list names, so nothing is ever copied from the input: elements `p`, `br`, `div`, `span`, `a`, `b`, `strong`, `i`, `em`, `u`, `s`, `blockquote`, `pre`, `code`, `ul`, `ol`, `li`, `dl`, `dt`, `dd`, `h1`–`h6`, `hr`, `table`, `thead`, `tbody`, `tfoot`, `tr`, `th`, `td`, `caption`, `img`; attributes `a[href, title]`, `img[src, alt, width, height]`, `td[colspan, rowspan]`, `th[colspan, rowspan, scope]` (widths and spans digits only, at most 4). An element not on the list is unwrapped (its children kept); `script`, `style`, `template`, `noscript`, `iframe`, `object`, `embed`, `svg`, `math`, `textarea`, `title` and `head` are dropped with their content; comments, doctypes and processing instructions are dropped. No `style`, `class`, `id`, `srcset` or event attribute is ever written. **URLs**, read as a browser reads them (entities decoded, leading and trailing controls and spaces trimmed, tabs and line breaks removed, scheme lower-cased): `a[href]` keeps only an absolute URL whose scheme is `http`, `https` or `mailto` (a relative, protocol-relative or schemeless value goes, as does any other scheme) and gains `rel="noopener noreferrer nofollow"` and `target="_blank"`; `img[src]` with `http` or `https` becomes `data-kn-remote-src` plus `data-kn-blocked="1"` and counts in `blockedImages`; with `cid:` it becomes `data-kn-cid` when the rest matches `^[!-~]{1,250}$`; any other `src` goes. Text and attribute values are escaped on output. Input over 2 MiB, or a tree over 50,000 nodes, is not sanitized: `bodyHtml` stays empty and `htmlDropped` is true; the text body is kept. | yes | R16. The reference's policy, with one tree-building parser instead of jsoup. `ammonia` is refused by `deny.toml`'s licences (spec p5/13 D19). Writing from the tree means an unbalanced or nested trick cannot survive as raw input. The console (slice 06) still renders the result in a sandboxed frame: a sanitizer is half the defence (`MHS:10-13`) |
| C14 | **Attachments and the raw copy go to kn-files** (spec p6/04 C9), through `kn-files.attachments` v1 as the install's principal (port calls, spec p4/07 C8, `timeoutMs` 10000). The port's create is not relied on to be idempotent. For each kept part: `create` on `{collection: kn_support_messages, record: <message id>, name, size, declaredType, sha256}`, a `PUT` of the bytes to the answered upload link with its headers, then `complete`. The upload link's host must be one of `KN_SUPPORT_FILES_HOSTS` (C22), else the part is not sent. The **raw copy** is the same on `{collection: kn_support_inbound_events, record: <event id>, name: "message.eml", declaredType: "message/rfc822"}`. On a re-run (C11, C19), `list` the record's attachments first: a part whose `name` and `sha256` are `STORED` is skipped, and one that is still `PENDING` is deleted (`delete`) and created again (**as built:** kn-files' `list` answers `STORED` rows only, so a re-run creates every part not stored, and a `PENDING` row a failed run left is expired by kn-files' sweep, spec p6/04 C12), so repeated runs never pile up pending rows against `files.max-attachments-per-record`. A virus `FAIL` stores no part (the raw copy is still stored: admins only). A message part kn-files refuses (`Files.TypeNotAllowed`, `Files.TooLarge`, `Files.LimitReached`, `Files.StorageFull`) is dropped and counted in `attachmentsDropped`; a refused raw copy fails the event instead (C11); `Files.Unavailable` or a timeout leaves the event `received` (`files-unavailable`). **kn-files gains `message/rfc822`** (amends spec p6/04 C4 and C10): it joins C4's default allow-list, and C10's sniffer answers `message/rfc822` when the declared type is `message/rfc822`, the first 8 KiB hold no NUL, and the first line is a header field (`^[!-9;-~]+:`). This check is its own branch, before the UTF-8 text branch: 8-bit bytes (Latin-1 bodies, a code point cut at 8 KiB) are allowed, since RFC 5322 mail need not be UTF-8. A download is always an attachment (spec p6/04 R9), so a stored mail never renders. | yes | R11, R21, R23 and spec p6/04 §4 ("Raw MIME copies of inbound mail: slice 05 decides"). It keeps them: HTML is sanitized once, at ingest, so a sanitizer fix or a parse failure needs the original, and the SES spool expires (30 days in the reference's setup). Who reads a message reads its attachments (kn-files' parent check), and only admins read the ledger, so only admins download a raw copy. Forwarded mail (R13) is a `message/rfc822` attachment too, which kn-files would otherwise refuse |
| C15 | **The reply token** (`crates/kn-support/src/reply_token.rs`). Form: `<local>+r<thread><tag>@<domain>`, where `<thread>` is the thread's UUID as 26 lower-case Crockford base32 characters, `<tag>` is the first 64 bits of `HMAC-SHA256(key, "kn-support/reply/v1\n" + tenantId + "\n" + threadId)` as 13 lower-case Crockford base32 characters, and `<domain>` is the mailbox's `replyDomain`. Matching is case-insensitive. The key is the credential `reply-token` (C20): `current`, then `previous` while `previousUntil` is in the future. **Verifying (this slice):** the recipients are, in order, SES's envelope recipients (signed, C9), then `To`, `Cc`, `Delivered-To` and `X-Original-To`; the first address whose local part ends in `+r` and 39 base32 characters, whose domain is the mailbox's `replyDomain`, and whose tag verifies in constant time, names the thread, which must belong to this mailbox. A tag that fails, a thread of another mailbox, or a missing key counts as no token (R18). **Minting** is slice 06's, with these rules; the token plus the separator adds 41 characters to the local part, so slice 06 falls back to a plain reply address when the local part would exceed 64. | yes | R18. The reference signed with one platform-wide secret and 32 bits of tag (`MVS:13-17`, `:36-45`). Here the key is the tenant's, in its vault, so no deployment shares one and a tenant rotates its own; 64 bits make a forged token as costly as guessing a thread id twice over, and the tenant id in the signed text keeps one tenant's token from verifying in another even if two tenants chose one key |
| C16 | **Thread resolution** (`crates/kn-support/src/threads.rs`), R18–R20 through the records API as the principal, each lookup within the mailbox: (0) the reply token (C15); (1) `inReplyTo` equal to a message's `messageId` (`filter[mailbox]`, `filter[messageId]`); (2) each id of `References`, newest first, the same way; (3) when `subjectThreadingDays` > 0 and the normalized subject is not empty, the thread with that `normalizedSubject` and `requesterEmail` (the lower-cased `From`), not closed, with `lastMessageAt` within the window, newest first. A match on a closed thread (0–2) creates a new thread with `parent` set. SES mail whose DMARC verdict is `FAIL` never joins by subject (3): a forged `From` cannot post into another requester's open thread. A new thread takes `requesterEmail` from `From` (else `unknown@invalid`), `status` `spam` when R21 says so, else `open`, and `needsReply` false for R15's mail. A new thread carries `originEvent` (C4), so a re-run finds it (C11). The message is then created (C11) and the thread's `messageCount`, `lastMessageAt` and `lastInboundAt` updated with `If-Match` (spec p6/02 C21): on `ClientError::Stale` (`409 STALE_WRITE`) the thread is read again and the update recomputed, at most 3 times. | yes | R18–R21. Prod: every one of 19 joins was by subject, so the subject rule stays, bounded as the reference bounded it (same requester, a window, never a closed thread). Header and token joins had no prod hits but are what replies from slice 06 will use |

### kn-sdk-rust and kn-notify

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C17 | **`kn-sns`, a kn-sdk-rust crate** (`kn-sdk-rust/crates/kn-sns/`, a new security path, C26). kn-notify's verifier moves into it unchanged in behavior: the envelope (`Envelope::parse`, the string to sign, `Kind`), the certificate URL rule (`cert_url`, the `{region}` token of spec p5/13 C16), the certificate check and the signature (C17 there: PEM, valid now, the webpki roots plus `KN_TLS_EXTRA_CA_FILE`, RSA 2048–8192, a SAN subject from the caller's list, version 1 SHA-1, version 2 SHA-256), the bounded certificate cache (32 entries, single-flight, at most 4 fetches, a failed fetch remembered 60 s, the caller's cache seconds), now keyed by the certificate URL **and** the policy's subject list, so a certificate accepted under one policy is never served to another, and a narrowed list takes effect at once; each `verify` names a fetch scope (kn-notify: the tenant whose route was called; kn-support: the install), and one scope holds at most 1 of the 4 fetch slots, so one tenant's fresh certificate URLs cannot keep another's misses busy; the `SubscribeURL` check (C18 there) and the timestamp rule (C14 step 4 there). One entry point runs C14 steps 1–6 in order: `Verifier::verify(&Policy, body) -> Result<Verified, Refusal>`, where `Policy` holds the topic list, the minimum version, the maximum age, the certificate hosts and subjects, and `Refusal` maps to `400`, `403` or `503`. The caller injects the certificate fetch (`Fetch`, a closure), so kn-sns makes no network call of its own and holds no settings. It depends only on crates the SDK already links (`aws-lc-rs`, `rustls-pki-types`, `webpki-roots`, `base64`, `url`, `jiff`, `futures`, `tokio`). It ships in the next `sdk-rust` release, exported to the mirror like the other SDK crates. | no | README design call 5: one SNS verifier. A tenant module cannot link kn-notify, and two copies of a signature check would drift. Injecting the fetch keeps the crate free of egress policy: kn-notify fetches through the platform's `net.egress.*`, kn-support through its own (C22) |
| C18 | **kn-notify uses `kn-sns`.** `crates/kn-notify/src/feedback/` keeps its route, the tenant's topic setting, the outcomes, metrics and suppression writes (spec p5/13 C13–C22), and builds a `Policy` from its settings (`notify.feedback.ses.*`) per request. Its `signature.rs` and `cert_url.rs` go; their unit tests move with the code into kn-sns. Each `verify` names the tenant as its fetch scope (C17). No answer, setting, log or metric changes (the cache's subject key and per-scope fetch slot only narrow what one tenant can do to another), and spec p5/13's black-box cases (`acceptance/platform-modules/tests/ses-feedback.spec.ts`) pass unchanged. | no | The move is behavior-neutral; the cases that already guard kn-notify prove it |

### Credentials, settings and configuration

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C19 | **The redrive job** `kn-support.redrive`: a module job type (`jobs: [{key: "redrive", timeoutMs: 120000}]`, spec p4/04) with a `scheduled-jobs` row `kn-support-redrive` every 5 minutes seeded by the package. Each run, as the principal, within 100 s: the events with `status` `received` and `lastAttemptAt` older than 2 minutes, oldest first, at most 50, each re-run (C11), from its raw copy when stored, else from its SES source, with the verdicts the event kept (C3): the notification is not kept, and a re-run must still drop a virus `FAIL`'s attachments and never join a DMARC `FAIL` by subject. An event whose `attempts` reach the install setting `redrive-max-attempts` (1–50, default 10) becomes `failed` (`attempts-exhausted`). A source that S3 answers `404` is `failed` (`source-missing`). A `403` stays `received` (`source-forbidden`) and does not count toward `attempts`, so the admin can fix the credential; an event still `source-forbidden` 7 days after its creation becomes `failed`. A run takes the event's lease (C11) first and skips an event it cannot take. | yes (admins read it) | The reference left a failed ingest `RECEIVED` for "a repair job" that was never built (`MWC:185-188`). README design call 7: every sweep is a job type with a seeded schedule |
| C20 | **Two credential types** (spec p4/04 C22; `owner: module:kn-support`, `scopes: ["tenant"]`, `testable: false`):<br>- **`kn-support-signing-key`**: secret `{current: string, previous?: string}`, each `^[A-Za-z0-9+/=_-]{32,512}$`; property `previousUntil` (an RFC 3339 time, optional; by `pattern`, since the platform's credential schemas take no `date-time` format). Two credentials of this type are declared: `inbound-hmac` (C10) and `reply-token` (C15). These are the **two secret slots**: an admin rotates by moving `current` to `previous`, setting `previousUntil`, and writing a new `current`; the old secret stops verifying at `previousUntil` with no further step. No host binding: the plan shows `CREDENTIAL_UNBOUND` (spec p4/04 C25), as for kn-billing's.<br>- **`kn-support-aws-s3`**: properties `accessKeyId` (`^[A-Z0-9]{16,128}$`), `region` (`^[a-z]{2}(-[a-z]+)+-[0-9]+$`) and `endpoint` (an `https` URL, `http` only when the deployment sets `KN_SUPPORT_INSECURE_HTTP` (C22, test stacks), the binding property, `x-kn-secret-binding`); secret `{secretAccessKey}`. Declared once, as `ses-s3`. Core's destination check (spec p4/04 C25) opens it only when `endpoint`'s host is one of the consent's egress hosts (C22).<br><br>**Reading** (`PlatformClient::read_credential`, spec p4/04 C24, `purpose` `support-inbound-verify`, `support-reply-token` or `support-ses-read`): each is held as a `Secret` per install for at most 60 s, and refetched at most once per 10 s after a signature or token mismatch, so a rotation takes effect within 60 s. Only these reads are cached. A secret is never logged, returned, stored in a record or put in a span. | yes (admins) | R9 and the README row: "a generic HMAC sender with two secret slots in the vault". Rule 5: secrets are vault credentials, never settings or fields. The reference minted the secret server-side and showed it once (`MAC:139-170`, `MSS`), which needs the module to write the vault; here the admin writes it, and the vault keeps it. The S3 key is per install because the reference's was platform-wide config (`SIS:28-49`), which would let any tenant's notification read the operator's buckets |
| C21 | **The setup page** `kn-support.setup` (`/m/kn-support/setup`, area `setup`, `setupCategory: extensions`, permission `VIEW_SETUP`), a `kn.setup-tabs` view of at most 4 tabs (spec p6/01 As built): **Mailboxes** (list, detail, new, edit as setup routes `kn-support.setup.mailbox`, `.mailbox-new`, `.mailbox-edit`; the detail shows the inbound path, the formula field `inboundPath` (`'/modules/kn-support/inbound/' + key`, after the workspace's address), and the delete confirm says that threads and mail go with it), **Deliveries** (the events, newest first, filterable by `mailbox`, `status` and `reason`, read-only), **Threads** (read-only, until slice 06's console), **Credentials** (`kn.section` titles naming the three credentials and the rotation steps (the catalog has no text block), linking to core's credentials page). Every setup route requires `VIEW_SETUP`: a tenant module's own permission is not setup-grade (core's `routeSetupPermission`), so the module declares none, and the collection grants below decide who reads and edits what. **Grants the tenant makes** (listed in kn-support's `README.md`): admins: read, create, edit, delete on `kn_support_mailboxes`, read on the other three, `VIEW_SETUP`; agents: read on `kn_support_mailboxes`, `kn_support_threads` and `kn_support_messages`, and `KN_FILES__USE` (seeded for internal profiles by kn-files). Copy: `module.kn-support.*` messages, area `app`. | yes | R1, R24 as data: README design call 9, no bundle; every admin screen is a view (CLAUDE.md memory: admin UI is metadata) |
| C22 | **Bootstrap config** (`kn_support::Config::from_env`, rule 6), `kn-module`'s `ModuleConfig` plus:<br>- `KN_SUPPORT_STATE_DIR` (the SDK's file install store, as kn-billing's);<br>- `KN_SUPPORT_SNS_CERT_HOSTS` (default `sns.{region}.amazonaws.com,sns.{region}.amazonaws.com.cn`, kn-sns' grammar) and `KN_SUPPORT_SNS_CERT_SUBJECTS` (default `sns.amazonaws.com`);<br>- `KN_SUPPORT_SNS_CERT_TIMEOUT_MS` (500–30000, default 5000) and `KN_SUPPORT_SNS_CERT_CACHE_SECONDS` (60–86400, default 3600);<br>- `KN_SUPPORT_S3_HOSTS` (the S3 endpoints mail may be read from, `host:port`, default `s3.us-east-1.amazonaws.com:443,s3.us-west-2.amazonaws.com:443,s3.eu-west-1.amazonaws.com:443`) and `KN_SUPPORT_AWS_REGIONS` (the regions filled into the SNS hosts for the manifest's declared egress, default `us-east-1,us-west-2,eu-west-1`);<br>- `KN_SUPPORT_FILES_HOSTS` (the `host:port` of the platform store's public endpoint, `files.store.public-endpoint`, where kn-files' upload links point; required);<br>- `KN_SUPPORT_INGEST_MAX_BYTES` (67108864–4294967296, default 536870912: the process-wide parse budget of C12);<br>- `KN_SUPPORT_EGRESS_ALLOWED_HOSTS` (exact `host:port` entries allowed to resolve to a private address, default empty);<br>- `KN_SUPPORT_INSECURE_HTTP` (default `false`; `true` allows `http` S3 endpoints and upload links, logs a `warn` at startup, and only the test overlays set it);<br>- `KN_TLS_EXTRA_CA_FILE` (extra trust roots, as kn-egress reads it).<br>Any other `KN_SUPPORT_*` name is refused (exit `78`).<br><br>**Egress:** every call kn-support makes outside the platform (certificate, `SubscribeURL`, S3, upload links on `KN_SUPPORT_FILES_HOSTS`) goes through `kn-egress` (the SDK crate) with this policy: `https` only (unless the flag), no redirect, one lookup, the address checked against private and reserved ranges unless the exact `host:port` is in `KN_SUPPORT_EGRESS_ALLOWED_HOSTS`, the connect and total deadlines of C23, a byte cap per call. The S3 endpoint is the credential's `endpoint` (path-style `GET {endpoint}/{bucket}/{key}`, SigV4 signed by `aws-sigv4`), which core has bound to a host of `KN_SUPPORT_S3_HOSTS`. | no (operators) | Rule 6, as kn-billing's `KN_BILLING_STRIPE_API_BASE` (spec p4/12 C24): an `http` tenant module has no platform-scope settings (spec p4/04 C20, D2), and these are operator values fixed for the deployment. A tenant must never widen where a certificate may come from. What an `http` module's server calls cannot be enforced by the platform (spec p4/04 C26), so the module enforces it with the platform's own egress crate. The default regions are SES's receiving regions in the reference's setup; an operator adds others |
| C23 | **Every remote call has a deadline** (rule 8): records API and port calls, `kn-module`'s client timeout (default 10000 ms) and C14's `timeoutMs`; credential reads 5000 ms; the certificate `KN_SUPPORT_SNS_CERT_TIMEOUT_MS`, at most 16384 bytes; `SubscribeURL` the same deadline; S3 the install setting `s3-timeout-ms` (1000–15000, default 10000) for connect and total, at most `maxMessageBytes`; each upload `PUT` 30000 ms; the route's handler has a 25000 ms budget, under the route's 30000 ms, and each step takes the smaller of its own deadline and what is left, so a slow step leaves the event `received` for C19 rather than overrunning into core's `504`. No retry inside a request; redelivery and C19 retry. | no | Rule 8 |
| C24 | **Install settings** (`module-settings.json`, spec p4/04 C20): `hmac-tolerance-seconds`, `sns-min-signature-version`, `sns-max-age-seconds`, `s3-timeout-ms`, `unattended-local-parts`, `redrive-max-attempts`, `subject-prefixes` (array of 1–50 lower-case tokens, default R20's list; used by C16) (defined in C8, C10, C12, C16, C19, C23). Each is a JSON Schema the platform enforces at the write. | yes | Rule 1: a tenant whose topic signs with version 1, or whose sender's clock drifts, changes its own install, not the deployment |

### The repo and its delivery

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C25 | **`kelta-io/kn-support`**, set up as kn-alerting was (spec p6/01 C11–C14), in six steps:<br>1. `gh repo create kelta-io/kn-support --private`, with kn-billing's merge settings: default branch `main`, squash merge only, auto-merge allowed, delete branch on merge; kn-billing's licence.<br>2. Branch protection like kn-billing's: the `protect-main` ruleset requires `ci / Quality Gate` and `conformance / Quality Gate`.<br>3. The secret `KN_DEPLOY_KEYS`: a read-only deploy key of the mirror `kelta-io/kn-sdk-rust`.<br>4. kn-dev's additive secret `KN_SUPPORT_DEPLOY_KEY` (a read-only deploy key of kn-support), as `KN_BILLING_DEPLOY_KEY`, so `distribution.py` and the stacks read the repo.<br>5. The `kn-conformance` package grants `kelta-io/kn-support` Actions read access (a GitHub UI step, Craig's, as for kn-billing and kn-alerting).<br>6. The `kelta-agents` App is already installed on every repo of the org: nothing to do.<br><br>**Layout**, kn-alerting's: a workspace (edition 2024, `unsafe_code = "forbid"`, kn-dev's `rust-toolchain.toml` and `deny.toml`); `crates/kn-support/` with `config.rs`, `inbound/` (route, `ses.rs`, `hmac.rs`, `ledger.rs`), `mime/`, `sanitize/`, `threads.rs`, `reply_token.rs`, `credentials.rs`, `s3.rs`, `files.rs`, `egress.rs`, `redrive.rs`, `main.rs` (explicit wiring); `module/kn-module.src.json`, `module/package/` (`package.json`, `module-routes.json`, `module-settings.json`, as kn-billing's) and `module/package/records/` (`collections.json`, `fields.json`, `validation-rules.json`, `credential-types.json`, `job-types.json`, `scheduled-jobs.json`, `ui-views.json`, `ui-routes.json`, `ui-messages.json`); `tests/protocol/` with a `SOURCE` file; `kn-conformance.json` (no route fixture: the kit's records API holds no mailbox, so every inbound call is `404` (C7) before auth, and `conformance.yml` and `tests/conformance.rs` skip `auth.valid`, `auth.replayed-jti` and `auth.unknown-kid-refetches` with that reason); `Dockerfile` (static musl on distroless); `CLAUDE.md`, `README.md` (install, grants, AWS setup, rotation), `.claude/docs/inbound.md`, `docs/runbooks/inbound.md`.<br><br>**CI and releases**, kn-alerting's: `ci.yml` calls kn-dev's `rust-ci.yml@main` (`image: true`, `image-push: tags`); `conformance.yml` calls `module-conformance.yml@main`; `vX.Y.Z` tags push `ghcr.io/kelta-io/kn-support`. **SDK tag:** the `sdk-rust` release that first carries `kn-sns` (C17), the same tag for every SDK crate. | no | README → Each module: an out-of-tree tenant module repo |
| C26 | **Security paths.** kn-support's `.github/CODEOWNERS` lists `/.github/`, `crates/kn-support/src/inbound/`, `credentials.rs`, `reply_token.rs`, `s3.rs`, `egress.rs`, `files.rs`, `mime/`, `sanitize/`, `config.rs` (the insecure-HTTP flag) and `module/package/module-routes.json` and `module/package/records/credential-types.json`, each with a reason in its `CLAUDE.md` (README → Security slices: an out-of-tree module keeps its own list, as kn-billing does, spec p4/12 C30). kn-dev's `.github/security-paths.yaml` gains the `kn-sns` entry (§7). | no | Rule 10: the route is the only thing between the internet and a tenant's support mail |
| C27 | **kn-support beside the test stacks.** `compose/modules.yaml` gains `kn-support`, built from its repo's git context (`KN_DEV_SUPPORT_REF`, the latest tag), on `127.0.0.1:${KN_DEV_SUPPORT_PORT:-8094}`, in the `tenant-modules` profile, behind the module fixture's proxy path `/kn-support`, as kn-alerting's (spec p6/01 C15, As built). Its test configuration: `KN_SUPPORT_INSECURE_HTTP=true`; `KN_SUPPORT_S3_HOSTS` and `KN_SUPPORT_EGRESS_ALLOWED_HOSTS` naming the Phase 6 test overlay's MinIO and `sns-fixture:8444`; `KN_SUPPORT_SNS_CERT_HOSTS=sns-fixture:8444`; `KN_SUPPORT_SNS_CERT_SUBJECTS=sns-fixture`; `KN_TLS_EXTRA_CA_FILE` the test CA bundle that already trusts the SNS fixture (spec p5/13 Annex B). The overlay's MinIO one-shot (spec p6/04 C17) also creates a bucket `ses-inbound` and a read-only key for it. The cases skip without `KN_SUPPORT_URL` and without the Phase 6 test overlay. Slice 11 puts kn-support in the Phase 6 gate overlays and pins it in `distribution.yaml`. | no | Black-box cases need the real module, a signing SNS and an S3 that holds the mail, all local (README design call 11) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/api/support/mailboxes` and its `access` and `rotate-secret` routes, the `support` gateway route | Mailboxes are records (C2), rotation is the vault (C20), access is grants (Q1) | `MAC`; 3 requests in 30 days |
| `/api/webhooks/mail/{mailboxKey}` | The module route (C7) | `MWC` |
| Per-mailbox member roles (`mailbox_access`: `VIEWER`, `AGENT`, `MANAGER`, for users and groups) | §5 Q1: in prod every member holds every mailbox of their tenant, all as `MANAGER`. A module cannot filter reads (README design call 4), and core has no membership-scoped access yet. Read is a profile grant (C21); slice 06's act and manage permissions take the roles' place | prod: 5 rows, 0 differences |
| `inbound_allowed_cidrs` | No mailbox sets one, and a module route does not see the caller's address (spec p4/06 C14) | prod: 0 |
| `POSTMARK`, `MAILGUN`, `CLOUDMAILIN` providers | Never built (no adapter); each is one verifier beside C8 and C10 when a tenant needs it | `V191` check constraint; no class |
| `SES_SNS_INLINE` as its own provider | C9 reads inline `content` and S3 under one provider | `SSA:1-9` |
| A server-minted secret shown once, its `inbound_secret_hint` and a fixed overlap in minutes | The admin writes the vault credential and sets `previousUntil` (C20) | `MAC:139-247`; `MSS` |
| The 45 MB request cap | SES's mail arrives through S3 up to `maxMessageBytes` (≤ 40 MiB); an HMAC post is capped by the platform's 4 MiB route limit | `MWC:64-65`; prod largest 10.6 KB |
| `200` to every forgery and failure | C7: refusals are `4xx` so the sender's logs show them; transient failures are `503` or the redrive job | `MWC:42-48` |
| Stored unsanitized HTML (`body_html`) | Only the sanitized field exists; the original is in the raw copy (C5, C14) | `V191` |
| SLA, escalation, auto-reply, AI-draft and verified-requester fields on mailboxes and threads | Slices 06 and 07 add what they need; `ai_draft_enabled` has no use (no slice 8 in the reference) | `V191`, `V192`–`V194` |
| The worker's platform-wide SES S3 key (`kelta.mailbox.ses-inbound.*`) and its IRSA fallback | A per-install vault credential (C20) | `SIS:28-49` |

## 5. Open questions

- **Q1. Per-mailbox teams: wait?** Today each mailbox has its own members, as viewer, agent or
  manager, through users or groups. In prod every member holds every mailbox of their tenant, all
  as manager, so the roles never told two people apart. A module cannot narrow who reads what
  (README design call 4), and core has no access rule scoped by a membership list yet.
  *Recommendation:* no per-mailbox teams now. Who reads support mail is a profile grant on the
  module's collections; slice 06's permissions say who acts on a thread and who manages. When a
  tenant needs two teams on two mailboxes, a generic core slice adds membership-scoped row access
  (the seam of `core.authz.record-shares`, spec p2/14), and kn-support uses it. **Decided as recommended**
  (Craig, 2026-11-19: "Yes, as recommended"). The spec is written to it.

Every other call above is a design call.

### Hand-offs to slices 06 and 07

- **06 reads** threads and messages (C4, C5) and their attachments through kn-files; refuses a reply
  when `needsReply` is false or the thread is `spam`; mints reply tokens with C15's form, key and
  length rule; writes `outbound` and `note` messages under the same `dedupeKey` constraint (an
  `outbound` key is `"out\n" + <message id>`); adds `assignee`, the act and manage permissions,
  thread statuses beyond C4's if it needs them, and `replyFromAddress` and `replyFromName` on the
  mailbox.
- **07 adds** SLA fields to mailboxes and threads, set when this slice creates a thread with
  `needsReply` true and a status other than `spam` (README row 07: due times fixed at creation);
  the creation path in `threads.rs` is the one place it hooks.

## 6. Test map

### Black-box (`acceptance/tenant-modules/kn-support/`, `forSlice('p6/05')`)

Two case files, `mailboxes.spec.ts` (M) and `inbound.spec.ts` (I), with `support/support.ts`. The
suite installs kn-support in tenants A and B in `beforeAll` (uninstall with `removeData` in
`afterAll`), creates the three credentials through core's credentials API, and posts SES
deliveries signed by an SNS fixture (spec p5/13 Annex B's, copied into the suite with its CA) whose
`content` is inline or whose raw MIME it first puts into MinIO's `ses-inbound`, and HMAC
deliveries signed by `support.ts`. Raw messages are files in `kn-support/fixtures/`. Every case
reads only variables the gate sets or skips without them (`KN_SUPPORT_URL`, the Phase 6 test
overlay's `MINIO_URL`), so `env.sh`'s R3 test stays green. A case that changes an install setting
restores it in `afterEach`.

| Rule | Test |
|---|---|
| C1 | M `› the install's consent lists the inbound route, the redrive job, the kn-files port and the three credentials` |
| R1, C2 | M `› an admin creates a mailbox; a duplicate address or key is refused` |
| C2 | M `› an ses mailbox needs a topic and a bucket; an hmac mailbox takes neither` |
| C2 | M `› a mailbox key cannot be changed` |
| R1, C21 | M `› without the mailbox grants an internal user cannot create or edit a mailbox` |
| C3–C5 | M `› no caller but the module writes events, threads or messages, MODIFY_ALL_DATA included` |
| R1 | M `› deleting a mailbox deletes its threads, messages and their attachments` |
| C21 | M `› (browser) the setup page lists mailboxes and deliveries and shows the inbound URL` |
| R25 | M `› tenant B reads none of tenant A's mailboxes, threads or events` |
| R2, C7 | I `› an unknown mailbox key is 404, and recipients never choose the mailbox` |
| R25, C7 | I `› tenant A's mailbox key under tenant B's slug is 404` |
| R5, C8 | I `› ses: a bad signature is 403 and records nothing` |
| R5, C8 | I `› ses: another topic than the mailbox's is 403, also one pinned on another mailbox` |
| C8 | I `› ses: SignatureVersion 1 is 403 under the default; the install setting admits it` |
| C8 | I `› ses: a stale Timestamp is 403` |
| C8 | I `› ses: a certificate URL on an unlisted host is 403 and never fetched` |
| C8 | I `› ses: a body that is not an SNS message is 400; over 524288 bytes is 413` |
| R6, C8 | I `› ses: a subscription confirmation is confirmed once; an unsigned one is 403 and never fetched` |
| R6, C8 | I `› ses: an unsubscribe confirmation is 200 and fetches nothing` |
| R7, C9 | I `› ses: the setup notification is 200 and creates nothing` |
| R8, C9 | I `› ses: inline content becomes a thread with its message` |
| R8, C9 | I `› ses: an S3 action notification reads the mail from the bucket` |
| C9 | I `› ses: a notification naming another bucket than the mailbox's is failed bucket-not-pinned` |
| C9 | I `› ses: an objectKey with a dot segment, an empty segment or a control character is failed bad-object-key and fetches nothing` |
| C19 | I `› ses: an S3 object that is missing is failed source-missing by the redrive job` |
| R9, C10 | I `› hmac: a signed post becomes a thread` |
| R9, C10 | I `› hmac: no header, a bad header, a stale t or a wrong signature is 401` |
| R9, C10, C20 | I `› hmac: the previous secret verifies until previousUntil, then is 401` |
| C10 | I `› hmac: a signature for another mailbox's key is 401` |
| C10 | I `› hmac: a signature for the same key under another tenant's slug is 401, with one secret in both` |
| R10, C11 | I `› a repeated SNS MessageId is 200 and stores one message` |
| R10, C11 | I `› a repeated hmac body is 200 and stores one message` |
| C11 | I `› the same Message-ID from the same sender in a new delivery is a duplicate event` |
| C11 | I `› the same Message-ID from another sender is a new message` |
| C11 | I `› the same Message-ID and sender with other content is a new message` |
| C11 | I `› ses: mail that fails DMARC never dedupes and never joins by subject` |
| C11 | I `› two concurrent deliveries of one event store one thread and one message` |
| C11, C14 | I `› an 8-bit (Latin-1) mail stores its raw copy as message/rfc822` |
| C12 | I `› a part bomb or a nesting bomb is failed too-complex` |
| R12, C11 | I `› a mail over maxMessageBytes is failed too-large` |
| R12, C12 | I `› attachments beyond maxAttachments or over maxAttachmentBytes are dropped and counted` |
| C7 | I `› an inactive mailbox records an ignored event after verification, and a forgery to it is still refused` |
| R13, C12 | I `› multipart/alternative keeps the last text and html parts` |
| R13, C12 | I `› a filename on a text part makes it an attachment, not the body` |
| R13, C12, C14 | I `› a forwarded message is one message/rfc822 attachment and its body is not the message` |
| R14, C12 | I `› encoded-word subjects and names are decoded; bidi and zero-width characters are removed` |
| R15, C12 | I `› bulk, bounce, auto-submitted and unattended mail opens a thread that needs no reply` |
| R16, C13 | I `› the stored html keeps no script, style, event attribute or javascript: link` |
| R16, C13 | I `› remote images are parked as data-kn-remote-src and counted; cid images are mapped` |
| R17, C12 | I `› html-only mail gets its text from the sanitized html` |
| R18, C15, C16 | I `› a reply token in a recipient joins its thread` |
| R18, C15 | I `› a token with a wrong tag, or of another mailbox's thread, falls through to the other rules` |
| R18, C16 | I `› In-Reply-To, then References newest first, join the thread` |
| R18, R20, C16 | I `› the same normalized subject from the same requester within the window joins; another requester does not` |
| C16 | I `› subjectThreadingDays 0 turns the subject rule off` |
| R19, C16 | I `› a reply to a resolved thread opens a new thread whose parent is the old one` |
| R21, C9 | I `› a virus FAIL stores no attachment and marks the thread spam` |
| R21, C9 | I `› a spam FAIL marks the thread spam; an SPF FAIL alone does not` |
| R22, C9, C10 | I `› ses verdicts are stored; an hmac mail has none, whatever its headers say` |
| R23, C14 | I `› an attachment's contentType is sniffed and declaredType kept` |
| C14 | I `› the raw copy is an attachment of the event, readable by admins and not by agents` |
| R24, C21 | I `› an agent reads threads and messages; a user without the grant gets 403 for the threads` |
| C19 | I `› a delivery left received is finished by the redrive job` |

### Internal (kn-support)

| Rule | Test |
|---|---|
| C2–C5 | `tests/package_shapes.rs::collections_are_the_specs` (fields, types, `writableBy`, unique constraints equal §3) |
| C2–C5, C20, C21 | `tests/package_schemas.rs` (every package file against kn-protocol's schemas under `tests/protocol/`) |
| C21 | `tests/view_catalog.rs` (catalog blocks only, names and paths in the namespace, every message key exists) |
| C1 | `tests/contracts.rs::manifest_declares_what_it_uses` (objects, route, job, port, credentials, egress from config) |
| C7 | `inbound::tests::the_provider_comes_from_the_mailbox_never_the_request`, `::an_inactive_mailbox_is_checked_after_verification` |
| C8 | `inbound::ses::tests::the_policy_is_the_mailboxs` (topic, version, age, hosts, subjects), `::refusals_map_to_kn_sns_status` |
| C9 | `inbound::ses::tests::verdicts_keep_known_values_only`, `::inline_base64_and_utf8`, `::s3_action_needs_bucket_and_key`, `::the_bucket_pin` |
| C10 | `inbound::hmac::tests::header_grammar`, `::header_checked_before_any_credential_read`, `::constant_time_both_slots`, `::previous_expires_at_previous_until`, `::the_key_is_in_the_signed_string`, `::refusal_reasons_are_logged_without_values` |
| C11 | `inbound::ledger::tests::claim_is_one_create`, `::a_received_event_is_rerun`, `::dedupe_key_binds_from`, `::no_message_id_falls_back_to_the_event`, `::answer_200_only_when_recoverable`, `::inline_content_without_a_raw_copy_is_503`, `::a_rerun_resumes_its_own_thread_and_message`, `::the_lease_admits_one_run`, `::dedupe_key_binds_content_and_skips_dmarc_fail`, `::refused_raw_copy_fails_the_event` |
| C12 | `mime::tests::prescan_bounds_parts_and_depth_before_parsing`, `::parse_takes_the_byte_budget`, `::rfc822_body_is_not_parsed`, `mime::tests::*` (each R13 walk rule, depth and part caps, header caps, R15 flags, filename cleaning, truncation, an unreadable part, a corpus of real-world shapes: Apple Mail, Outlook, Gmail, a DMARC report, a bounce) |
| C13 | `sanitize::tests::*` (the allow-list, unwrap versus drop, every URL scheme trick: entities, controls, tabs, `javascript:`, `data:` on `a`; remote and `cid` images; size and node limits; nothing copied from input: a fuzz case comparing output to the list) |
| C14 | `files::it::parts_go_through_the_port_and_skip_stored_ones`, `::refused_parts_are_counted`, `::unavailable_leaves_received`, `::pending_parts_are_deleted_before_recreate`, `::upload_link_on_another_host_is_not_sent`, `::virus_fail_stores_no_part_but_the_raw_copy` (a `TestPlatform` port stand-in) |
| C15 | `reply_token::tests::form_and_length`, `::tenant_in_the_signed_text`, `::constant_time_both_slots`, `::wrong_domain_or_mailbox_is_no_token`, `::case_insensitive` |
| C16 | `threads::tests::order_of_rules`, `subject::tests::subject_normalization_vectors` (from the `subject-prefixes` setting), `::closed_thread_gets_a_child`, `::subject_never_matches_closed`, `::counters_retry_on_stale`, `::dmarc_fail_never_joins_by_subject` |
| C19 | `redrive::it::reruns_received_and_exhausts_attempts`, `::stays_inside_its_budget`, `::s3_404_is_source_missing_403_stays_uncounted`, `::takes_the_lease`, `files::it::a_rerun_keeps_the_virus_verdict` |
| C20 | `credentials::tests::cached_60s_refetched_10s_after_mismatch`, `::secrets_are_never_debug_or_serialize` |
| C22 | `config::tests::unknown_variable_refused`, `::insecure_http_needs_the_flag`, `::egress_blocks_private_addresses_unless_listed`, `::egress_follows_no_redirect` |
| C23 | `s3::tests::sigv4_vectors`, `::object_key_segments_are_encoded_not_normalized`, `::every_call_has_a_deadline` (stalled stand-ins for S3, the certificate and the upload link) |
| rule 5 | `it::no_secret_address_or_body_in_any_log_or_span` |
| C25 | `kn-conformance run` in `conformance.yml` and in process in `tests/conformance.rs` |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C17 | `kn_sns::tests::aws_vectors_v1_v2`, `::subject_only_when_present`, `::short_rsa_key_refused`, `::untrusted_chain_refused`, `::subject_not_listed_refused`, `::cache_is_bounded`, `::fetches_are_single_flight`, `::cache_is_keyed_by_subjects`, `::one_scope_holds_one_fetch_slot`, `::fifth_concurrent_fetch_is_busy`, `::failed_fetch_remembered_60s`, `::cert_url::region_token_is_one_region_label`, `::s3_bucket_host_refused`, `::no_other_wildcard`, `::port_must_match`, `::path_shape`, `::subscribe_url_needs_action_and_topic` (moved from kn-notify with the D11 test-only chain), and `::verify_runs_the_steps_in_order` (no fetch before the cheap checks pass) |
| C18 | `kn_notify::feedback::tests::*` (unchanged) and `acceptance/platform-modules/tests/ses-feedback.spec.ts` (unchanged, 100% of its cases) |
| C14 | `kn_files::sniff::tests::message_rfc822_only_when_declared_and_header_shaped`, `::message_rfc822_allows_8bit` |
| C27 | `kn::tests::compose` (the `kn-support` service, its profile, its CA bundle and hosts) |

Every rule of §2 and every change of §3 has a test above.

## 7. Contracts touched

- kn-support's own: `kn-module.src.json` and its package (C1–C5, C7, C19–C21, C24).
- kn-sdk-rust: the crate `kn-sns` (C17) and its place in the mirror's workspace; the next
  `sdk-rust` release.
- kn-notify: `feedback/` uses `kn-sns` (C18); no contract changes.
- kn-files (spec p6/04 C4, C10): `message/rfc822` in the default allow-list and the sniffer (C14).
  Spec p6/04 is amended in this PR to say so.
- No kn-protocol, OpenAPI, AsyncAPI or event-type change: mailboxes, events, threads and messages
  use the generic records API, the inbound route is a module route whose bodies SNS and RFC 5322
  fix (CLAUDE.md rule 2: a shape another standard mandates), and attachments use kn-files' port as
  specified.

### Security paths

New entry in `.github/security-paths.yaml`, added by the PR that adds the crate:

```yaml
  - path: /kn-sdk-rust/crates/kn-sns/
    spec: p6/05
    reason: "the SNS signature verifier kn-notify and kn-support share: topic pin, certificate URL, chain and subject, signature and the SubscribeURL check (kn-dev spec p6/05 C17, p5/13 C14-C18)."
```

The existing `/kn-notify/crates/kn-notify/src/feedback/` entry's reason gains "uses kn-sns" (C18).
`kn-files/` is listed whole by spec p6/04.

## 8. Docs to update

- kn-dev: `kn-sdk-rust/CLAUDE.md` (the `kn-sns` crate), `kn-notify/CLAUDE.md` and its
  `docs/runbooks/feedback.md` (the verifier's new home), `.claude/docs/stacks.md` (kn-support in
  `compose/modules.yaml`, the `ses-inbound` bucket), `acceptance/tenant-modules/README.md` (the
  kn-support cases and their inventory rows), `kn-files/.claude/docs/` (`message/rfc822`).
- kn-support: `CLAUDE.md`, `README.md`, `.claude/docs/inbound.md` (the route, the ledger, the
  rules of C11–C16), `docs/runbooks/inbound.md` (AWS: an SES receipt rule with an S3 action whose
  notification topic is subscribed over HTTPS to the inbound URL, `SignatureVersion` 2 on the
  topic, raw message delivery off, the bucket's read-only key and lifecycle; the HMAC sender's
  header; rotating each signing key).
- `inventory/features.yaml`: `support.mailbox-admin` and `support.inbound-ingest` → `port`,
  `target.phase: 6`, `decisionSource: reviewed` (done in this spec's PR); green at slice 11's gate.
- `specs/p6/README.md`: slice 05's Spec column; this status line.

## 9. Review dispositions

The reviewer bot's review on kelta-io/kn-dev#701. Every finding is accepted.

| # | Finding | Disposition |
|---|---|---|
| 1 | A re-run cannot tell its own work from a duplicate; concurrent runs | Accepted. C3 (`lastAttemptAt` is the lease), C4 `originEvent` unique, C5 `inboundEvent`; C11 lease with `If-Match` and resume on its own records; C19 takes the lease; C7/C23 handler budget 25 s; tests added |
| 2 | Walk caps do not bound the parse | Accepted. C12 pre-scan before `mail-parser`, no parse of `message/rfc822` bodies, a process-wide byte budget (`KN_SUPPORT_INGEST_MAX_BYTES`, C22), reasons `too-complex` and `busy`; tests added |
| 3 | `message/rfc822` sniffer contradicts p6/04; lost raw copies | Accepted. C14 and p6/04 C10 agree: its own branch, 8-bit allowed; a refused raw copy fails the event (`too-large`, `raw-copy-refused`); C2 notes kn-files' limit caps `maxMessageBytes` |
| 4 | Port idempotency unspecified; pending rows pile up | Accepted. C14 no longer relies on create idempotency; a re-run deletes and re-creates a `PENDING` part |
| 5 | Bucket pin optional; object key path tricks | Accepted. C2 `ses-needs-bucket`; C9 object-key rules, encoded not normalized, `bad-object-key`; test added |
| 6 | HMAC replay across tenants | Accepted. C10 signs the tenant slug and the mailbox key; test added |
| 7 | Spoofed `From` decides dedupe and subject join | Accepted. C11 binds a content digest and skips DMARC `FAIL`; C16 no subject join on DMARC `FAIL`; tests added |
| 8 | kn-sns cache ignores the policy; shared fetch slots | Accepted. C17 keys the cache by URL and subjects, and gives each scope (tenant or install) at most one fetch slot; C18 says so |
| 9 | `412` versus `409 STALE_WRITE` | Accepted. C16 retries on `ClientError::Stale` |
| 10 | Inline copy recorded nowhere | Accepted. C11: without a stored raw copy, inline SES content answers `503` |
| 11 | `503` becomes `502`; S3 timeout may use the whole deadline | Accepted. C7 notes `502 MODULE_ERROR`; `s3-timeout-ms` at most 15000; C23 25 s budget |
| 12 | Hardcoded reply prefixes | Accepted. Install setting `subject-prefixes` (C24, R20) |
| 13 | Upload host not declared | Accepted. `KN_SUPPORT_FILES_HOSTS` (C22) in the manifest's egress (C1); C14 refuses a link elsewhere |
| 14 | Relative `href`, `cid` grammar | Accepted. C13 |
| 15 | `403` attempts exhaust into a terminal state | Accepted. C19: `source-forbidden` attempts are not counted; `failed` after 7 days |
