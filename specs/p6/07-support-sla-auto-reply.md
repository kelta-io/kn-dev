# P6.07 — kn-support: SLAs, escalation and auto-reply

> **Status:** ✅ Built and formally gate-tested (2027-01-02; [support gate evidence](../../reports/p6-support-gate.json), support v0.4.1). Implementation, 2026-11-23. kn-support v0.3.0 (kelta-io/kn-support#5: C1–C15, C17), kn-notify's
> `tenant.appUrl` (kelta-io/kn-dev#774: C16), and `acceptance/tenant-modules/kn-support/sla-auto-reply.spec.ts`
> green on one local Phase 6 stack (21 cases). The implementer's calls are §3's "As built". Craig
> approved the Phase 6 slice list on 2026-11-19 and decided its Q1 the same day: support (04–07)
> is built (`README.md` → Decisions). He decided §5's two questions on 2026-11-22 ("Q1 no, Q2
> yes"), as recommended.
> **Security paths:** not a security slice in the README's list. Its code PRs touch:
> - kn-dev: kn-notify (listed whole) gains the reserved variable `tenant.appUrl` (C16); that PR
>   waits for Craig's review (CLAUDE.md rule 10);
> - kn-support's own list (`.github/CODEOWNERS`, spec p6/05 C26): the auto-reply sender reuses
>   spec p6/06 C11's `src/reply.rs`, already listed; the new `src/auto_reply/` (C11–C14: the one
>   place that decides to mail a stranger without a person) is added.
>
> This spec PR touches no security path.
> **Repos:** kn-support (C1–C15, C17), kn-notify (C16), kn-dev
> (`acceptance/tenant-modules/kn-support/sla-auto-reply.spec.ts`, inventory) · **Extractor
> session:** the p6/07 extractor session, 2026-11-22 · **Implementer session:** must be a
> different session.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `0e37380d`, kn-support `d0242ba`, plus spec p6/06 (PR
> kelta-io/kn-dev#760).

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/` unless they start
with `kelta-worker/src/main/resources/`:

- `MSS` = `service/mailbox/MailboxSlaSweep.java`, `MER` = `repository/MailboxEscalationRepository.java`,
  `MEDS` = `service/mailbox/MailboxEscalationDispatchService.java`
- `MTRP` = `repository/MailboxThreadRepository.java`, `MIS` = `service/mailbox/inbound/MailboxIngestService.java`,
  `MRS` = `service/mailbox/MailboxReplyService.java`
- `SARS` = `service/mailbox/SupportAutoReplySweep.java`, `SARP` = `service/mailbox/SupportAutoReplyPolicy.java`
- `MTM` = `service/mailbox/MailboxTemplateMatcher.java`, `MTG` = `service/mailbox/MailboxTemplateGuardHook.java`
- `MAC` = `controller/MailboxAdminController.java` (the auto-reply report)
- `V191`–`V194` = `kelta-worker/src/main/resources/db/migration/V191__support_mailbox.sql`,
  `V192__support_mailbox_sla.sql`, `V193__support_mailbox_templates.sql`, `V194__support_mailbox_auto_reply.sql`

"Spec p4/NN", "p5/NN" and "p6/NN" are earlier slices, and their terms are used as defined there.
Spec p6/05's and p6/06's terms (mailbox, thread, message, reply, reply address, last inbound,
support action) are used as defined there. README design calls 4, 6, 7 and 9 apply.

## 1. Scope

Inventory rows: `support.sla-escalation`, `support.auto-reply`.

Two jobs a support mailbox does without a person:

- **SLA and escalation.** A mailbox may promise a first response and a resolution within a time.
  Each new thread gets its **due times** when it is created. As a due time nears and passes, the
  mailbox's **escalation contacts** are mailed, level by level. Each thread shows whether each
  clock is pending, at risk, met or breached, and the inbox can filter on it.
- **Auto-reply.** A mailbox may answer a new customer's mail from a **reply template**, when the
  mail matches the template's keywords clearly and a list of **vetoes** all pass. **Shadow mode**
  (on by default) records what would have been sent without sending it. Every decision is a record,
  and the decision report is a list view of them.

Both run as module job types with seeded schedules (README design call 7). Both mail through
`kn-notify.send` (design call 6), auto-replies through spec p6/06's reply path.

**Gate suites:** none moves. The black-box cases are a new file,
`acceptance/tenant-modules/kn-support/sla-auto-reply.spec.ts` (`forSlice('p6/07')`), written with
this spec. No gate list names the suite yet; slice 11 adds it to `acceptance/gate/p6.yaml`.

### Production usage (read 2026-11-22, aggregates only)

Read-only aggregates from the reference's production database (`default_transaction_read_only`),
counts only, no tenant identifiers. Every mailbox belongs to a tenant due to move.

| Fact | Count |
|---|---|
| Mailboxes with an SLA | 2 of 3: first response 480–1440 min, resolution 2880–4320 min |
| Business hours, risk threshold, escalation user or group set | 0 |
| Thread SLA states (first response / resolution) | none/none 13; breached/pending 1; breached/breached 11; met/met 1; breached/met 2 |
| Escalations | 100: each of 4 levels on 14 first-response and 11 resolution clocks |
| Escalation levels with no contact | `BREACH_2`, `BREACH_3`: 50 escalations, no delivery |
| Escalation deliveries | 45 sent: email 30, push 15 (`WARN` email 5, push 10; `BREACH` email 25, push 5) |
| Escalation contacts | 6 (3 `WARN`, 3 `BREACH`); channels email 3, push 5 |
| Reply templates | 4, all active; 2 auto-send eligible; 1 requires a verified sender; 2 disclose account data; `min_confidence` 0.09–0.15 |
| Auto-reply decisions | 40, all `VETOED` `DISABLED_ON_MAILBOX`; 0 sent, 0 shadow |
| Mailboxes with auto-reply enabled | 1, its last decision 2026-09-12 |
| Threads with a verified requester | 0 |

So the SLA sweep and email escalation are used and must work. Auto-reply has never sent a mail:
the slice builds it safe, shadowed and visible, not rich.

### Terms

| Term | Meaning |
|---|---|
| clock | One of a thread's two promises: `first-response` and `resolution`. |
| due time | When a clock's promise ends: the thread's creation plus the mailbox's minutes, fixed at creation. |
| level | `warn` (the warn offset before due), `breach` (at due), `breach-2` and `breach-3` (their offsets after due). |
| escalation | One level of one clock of one thread that fired: a record, made once. |
| escalation contact | A user a mailbox mails for one level. |
| reply template | A tenant record naming a message template, a category and the keywords that select it. |
| decision | The record of one auto-reply evaluation of one inbound message: sent, shadow, vetoed or failed. |
| veto | One reason not to auto-reply. Any veto stops the reply. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A mailbox may set a first-response time and a resolution time, in minutes; either may be unset. | `V191:70-80` |
| R2 | A thread's due times are fixed when the thread is created, in wall-clock minutes, and never for spam, virus-flagged or unanswerable mail (no reply needed). | `MIS:155-170`; `MTRP:108-131` |
| R3 | The first-response clock stops on the first reply that is sent; the resolution clock on `resolved`, `closed` or `archived`. A clock stopped before its due time is met; one that passed it stays breached. | `MTRP:283-301`, `:261-281` |
| R4 | Marking a thread spam clears its clocks. | `MTRP:261-281` |
| R5 | A thread waiting on the customer makes no escalation while it waits; its due times are not extended. | `MSS`; `MTRP:261-281` |
| R6 | A sweep runs every minute and fires each level of each clock once, even when sweeps overlap: warn 30 minutes before due, breach at due, breach-2 60 and breach-3 240 minutes after. | `MSS:54-91`; `MER:62-88` |
| R7 | Each fired level mails the mailbox's contacts for that level, with the level, the clock, the due time, the subject, the requester, the mailbox and a link to the thread. A level without contacts mails nobody. | `MEDS`; `V192:78-110` |
| R8 | A mailbox may hold reply templates: a category (unique per mailbox), the message template, keywords that select it, keywords that exclude it, a priority, whether it may be sent automatically, and the confidence it needs. | `V193:14` |
| R9 | Matching reads the subject and body in lower case (at most 20,000 characters); an exclude keyword disqualifies a template; confidence is the share of its keywords that occur; a runner-up within 0.05 of the winner makes the match ambiguous. | `MTM:34`, `:90-110` |
| R10 | An auto-reply goes only when every veto passes: auto-reply on for the mailbox, a match, a template allowed to auto-send, enough confidence, no ambiguity, a category not blocked, DMARC passed, not automated or bulk mail, the requester's first contact, no attachments, a body not too long, the per-day budget not spent. Blocked categories default to billing, refund, cancellation, legal, security, complaint and account access. | `SARP:50-64`, `:88` |
| R11 | Shadow mode, on by default, records the decision and sends nothing. | `SARS:24-55` |
| R12 | An auto-reply is marked `Auto-Submitted: auto-replied` and threads like a reply. | `MRS:196-212` |
| R13 | Every evaluation is recorded with its outcome, veto, template, category, confidence and ambiguity, once per message. | `V194:11`; `SARS:150-200` |
| R14 | The report shows, for a period, the outcomes and vetoes, how many auto-replied threads the customer wrote to again within 72 hours, and the latest decisions. | `MAC:420-440` |
| R15 | A template may be sent automatically only when its variables are safe to show any sender. | `MTG:53`, `:110-125` |

## 3. Deliberate changes

### Data

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **`kn_support_mailboxes` gains:**<br>- `slaFirstResponseMinutes`, `slaResolutionMinutes`: `INTEGER`, 1–525600, optional;<br>- `autoReplyEnabled`: `BOOLEAN`, default false;<br>- `maxAutoRepliesPerDay`: `INTEGER`, 0–10000, default 200;<br>- `autoReplyBlockedCategories`: `ARRAY` of 1–64-character lower-case strings, at most 50, default R10's seven (`billing`, `refund`, `cancellation`, `legal`, `security`, `complaint`, `account-access`). | yes | R1, R8, R10. Per mailbox, as in the reference: two mailboxes of one tenant may promise different times |
| C2 | **`kn_support_threads` gains:**<br>- `slaFirstResponseDueAt`, `slaResolutionDueAt`: `DATETIME`;<br>- `slaFirstResponseState`, `slaResolutionState`: `PICKLIST` `none` \| `pending` \| `at-risk` \| `met` \| `breached`, default `none`;<br>- `autoReplyCount`: `INTEGER`, default 0. | yes | R2, R3. `at-risk` is set when `warn` fires; the reference had the value and never set it, so its inbox's "at risk" was computed per read |
| C3 | **`kn_support_escalation_contacts`** (tenant-edited; read and edit by grant): `mailbox` (master to mailboxes, delete cascades), `level` (`PICKLIST` `warn` \| `breach` \| `breach-2` \| `breach-3`, required), `user` (`LOOKUP` to `users`, required); unique (`mailbox`, `level`, `user`). | yes | R7. Email only (Q2); the reference's `channels` member waits for a push channel |
| C4 | **`kn_support_escalations`**, `writableBy: module`: `thread` (master, cascades), `clock` (`first-response` \| `resolution`), `level`, `dueAt`, `status` (`fired` \| `superseded`), `firedAt`; unique (`thread`, `clock`, `level`). | yes | R6: the unique key is the claim (C8) |
| C5 | **`kn_support_escalation_deliveries`**, `writableBy: module`: `escalation` (master, cascades), `user` (`LOOKUP`), `status` (`pending` \| `sent` \| `skipped` \| `failed`), `reason` (`STRING` ≤ 40, a code), `attempts`, `nextAttemptAt`, `emailMessage` (`STRING` ≤ 36); unique (`escalation`, `user`). | yes | R7. One row per mail, so a crash between the claim and the send loses nothing (C9): the reference claimed and then sent, and a crash lost the mail |
| C6 | **`kn_support_reply_templates`** (tenant-edited; read and edit by grant): `mailbox` (master, cascades), `category` (`STRING` 1–64, lower case `[a-z0-9-]`, required; unique per mailbox), `messageTemplate` (`STRING`, a `message-templates` key, required), `description` (`STRING` ≤ 500), `matchKeywords` and `excludeKeywords` (`ARRAY` of 1–100-character strings, at most 50 each; `matchKeywords` at least 1), `priority` (`INTEGER` 0–1000, default 100: lower wins a tie), `autoSend` (`BOOLEAN`, default false), `minConfidence` (`DOUBLE` 0–1, default 0.9), `active` (`BOOLEAN`, default true). | yes | R8. A template's words are the tenant's message template (spec p4/07 C29), edited and localized like any other; this record only selects it. `requiresVerifiedSender` and `disclosesAccountData` are not ported (§4) |
| C7 | **`kn_support_auto_reply_decisions`**, `writableBy: module`: `message` (master to messages, cascades; unique), `thread` (`LOOKUP`), `mailbox` (`LOOKUP`), `outcome` (`pending` \| `sent` \| `shadow` \| `vetoed` \| `failed`), `veto` (`PICKLIST` of C12's codes), `template` (`LOOKUP` to reply templates), `category`, `confidence` (`DOUBLE`), `ambiguous` (`BOOLEAN`), `reply` (`LOOKUP` to messages: the outbound reply), `reason` (`STRING` ≤ 40: a failure code), `decidedAt`, `followedUpAt` (`DATETIME`). | yes | R13, R14. The unique `message` is the claim (C11): the reference recorded the decision after sending, so two sweeps could both send |

### SLA and escalation

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C8 | **Due times at creation** (spec p6/05 C16's new-thread step in `threads.rs`): when the new thread's `needsReply` is true and its `status` is not `spam`, `slaFirstResponseDueAt` = creation + `slaFirstResponseMinutes` and `slaResolutionDueAt` = creation + `slaResolutionMinutes`, each only when the mailbox sets it, with its state `pending`. A thread a later message joins keeps its due times; a child of a closed thread (spec p6/05 C16) is a new thread and gets its own. Changing a mailbox's minutes changes no existing thread. | yes | R1, R2. Fixed due times are what the customer was promised at the time |
| C9 | **The SLA job** `kn-support.sla`: a module job type (`jobs: [{key: "sla", timeoutMs: 60000}]`) with a `scheduled-jobs` row `kn-support-sla` every minute, `overlap: skip`, seeded by the package. Each run, as the principal, within 50 s:<br>1. **Fire:** threads with a clock `pending` or `at-risk` whose `warn` time (due − `sla-warn-offset-minutes`) has passed and whose status is not `waiting`, oldest due first, at most `sla-batch-size`. For each clock, the passed levels (`warn`, `breach` at due, `breach-2` and `breach-3` at due + their offsets) that have no escalation: **only the highest** is created `fired` with its deliveries; each lower one is created `superseded` with none, so a late sweep sends one mail per clock, not four. The escalation create is the claim: a unique violation means another run made it, and that level is skipped. `warn` sets the clock `at-risk`; `breach` and above set it `breached`.<br>2. **Deliveries** of a fired escalation: one `pending` row per contact of the mailbox for that level, created with the escalation. A level with no contact creates no row.<br>3. **Send:** deliveries `pending` with `nextAttemptAt` empty or passed, oldest first, at most `sla-batch-size`. The user is read (`email`, `status`); an inactive user or one without an email is `skipped` (`user-inactive`). Then `kn-notify.send` v2 with `idempotencyKey` the delivery's id, `to` the user's email, `templateKey` `kn_support.escalation`, `variables` `{level, clock, dueAt, subject, requesterEmail, mailboxName, threadPath}`, `record` the thread. The answer maps as spec p6/02 C12's: accepted → `sent`; `SUPPRESSED` → `skipped` (`suppressed`); `UnknownTemplate`, `Invalid` → `failed`; `LimitExceeded`, unavailable, timeout → `attempts` + 1 and `nextAttemptAt` after 1, 2, 4, 8 minutes, `failed` (`attempts-exhausted`) after 5 attempts.<br>4. **Settle:** a `resolution` clock still `pending` or `at-risk` on a thread `resolved`, `closed` or `archived` becomes `met` (C10 sets it at the action; this repairs a crash between the two writes). | yes | R5, R6, R7. README design call 7. Idempotency on the delivery's id makes a retried send one mail (spec p4/07 C22). Late threads fired every passed level at once in the reference (prod: 100 escalations, of which 50 had no contact): one mail per clock says the same thing |
| C10 | **The support actions' clock effects** (spec p6/06 C9, C11 gain these writes in their thread update): a reply accepted by kn-notify (`queued` or `sent`) sets `slaFirstResponseState` `met` when it is `pending` or `at-risk` (`breached` stays); `set-status` to `resolved`, `closed` or `archived` sets `slaResolutionState` `met` likewise; to `spam` sets both states `none` and clears both due times; leaving `spam` sets nothing back. An auto-reply does not stop the first-response clock (Q1). | yes | R3, R4. Each clock is decided where its event happens, in the same thread write |
| C11 | **The escalation template** `kn_support.escalation` (`records/message-templates.json`): locale `en`; subject `[{{level}}] {{subject}}`; a text and an HTML body naming the clock, the due time, the requester and the mailbox, and the link `{{tenant.appUrl}}{{threadPath}}` (`threadPath` = `/m/kn-support/threads/<id>`); `variables` schema of the seven (none secret); `transactional: true`. Install settings (`module-settings.json`): `sla-warn-offset-minutes` (0–1440, default 30), `sla-breach-2-offset-minutes` (1–10080, default 60), `sla-breach-3-offset-minutes` (1–43200, default 240, more than breach-2's), `sla-batch-size` (1–1000, default 200). | yes | R6, R7. Rule 1: the offsets were constants in the reference; the words are the tenant's template |

### Auto-reply

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C12 | **The auto-reply job** `kn-support.auto-reply` (`jobs: [{key: "auto-reply", timeoutMs: 60000}]`), `scheduled-jobs` row `kn-support-auto-reply` every minute, `overlap: skip`. Each run, as the principal, within 50 s, at most `auto-reply-batch-size` messages, oldest first: inbound `email` messages created in the last 24 hours, with no decision, of mailboxes with `autoReplyEnabled` true. A mailbox with auto-reply off records nothing. For each message:<br>1. **Claim:** create the decision `pending`. A unique violation means another run has it: skip.<br>2. **Match** (C13) and **vet** (C14). A veto: `vetoed` with its code, the match's template, category, confidence and ambiguity, `decidedAt`. No send.<br>3. **Shadow:** with the install setting `auto-reply-shadow` true (the default), `shadow` with the match, no send.<br>4. **Send** through spec p6/06 C11 steps 2–5, as a reply with no author: the outbound message's `dedupeKey` from `"auto\n" + <decision id>`, `templateKey` the reply template's `messageTemplate`, `variables` `{subject, requesterName, mailboxName}` and nothing else, `autoSubmitted: auto-replied`, the reply address and threading headers as a person's reply. Accepted → `sent`, `reply` the outbound message, the thread's `autoReplyCount` + 1. `UnknownTemplate`, `Invalid`, `FAILED`, `SUPPRESSED` → `failed` with the code. `LimitExceeded` or unavailable → the decision stays `pending`, and the next run resumes it by its outbound message (spec p6/06 C11 step 2's repeat).<br>Install settings: `auto-reply-shadow` (default true), `auto-reply-batch-size` (1–500, default 50), `auto-reply-max-body-chars` (1–100000, default 4000), `auto-reply-ambiguity-margin` (0–1, default 0.05). | yes | R10–R13. The claim before the send makes two overlapping runs send one mail (the reference recorded the decision after sending, `SARS:186-196`). The reference also sent the template's stored `body_html` as the reply's text, its variables never substituted (`SARS:181-186`); here kn-notify renders it like every mail. Only three variables reach an auto-reply, so no template can show account data to an unverified sender (R15) |
| C13 | **Matching**: the message's subject, a space and its `bodyText`, lower-cased, cut at 20,000 characters. Each `active` template of the mailbox: any `excludeKeywords` entry found (case-blind substring) disqualifies it; otherwise confidence = matched `matchKeywords` ÷ all of them. The winner is the highest confidence, then the lower `priority`, then the earlier `category`; `ambiguous` when the runner-up's confidence is within `auto-reply-ambiguity-margin` of the winner's. No template above 0 → no match. | yes | R9 |
| C14 | **Vetoes**, the first that applies is recorded: `no-match`; `not-auto-send` (the winner's `autoSend` false); `low-confidence` (below its `minConfidence`); `ambiguous`; `blocked-category` (its category in the mailbox's `autoReplyBlockedCategories`); `dmarc-not-passed` (the message's DMARC verdict is not `PASS`: mail from the HMAC sender has none, so its mailboxes never auto-reply); `automated` (`bulk`, `bounce`, `unattended`, or `autoSubmitted` other than `no`); `not-first-contact` (the thread has another inbound message, or `autoReplyCount` above 0); `has-attachments`; `body-too-long` (`bodyText` over `auto-reply-max-body-chars`); `no-reply-address` and `spam` (spec p6/06 C11's guards); `daily-budget` (the mailbox's `sent` decisions since 00:00 UTC reach `maxAutoRepliesPerDay`). | yes | R10. The reference's per-thread limit (2) is implied by `not-first-contact`; `DISABLED_ON_MAILBOX` is not a decision (C12), which removes the 40 rows of noise prod shows |
| C15 | **The report** is records and views (README design call 9): a seeded view **`kn-support.auto-replies`** (`/m/kn-support/auto-replies`, permission `KN_SUPPORT__MANAGER`): a `kn.record-list` of `kn_support_auto_reply_decisions` with `views: true`, columns `decidedAt`, `mailbox`, `outcome`, `veto`, `category`, `confidence`, `followedUpAt`, filters by period (`decidedAt`), outcome and mailbox, grouped by `outcome` and by `veto`. **Follow-up:** spec p6/05 C16's counter update, filing an inbound message on a thread whose latest decision is `sent` within 72 hours and has no `followedUpAt`, sets it. The inbox (spec p6/06 C17) gains the filters At risk and Breached (either clock) and the columns of the two due times; the thread page shows both clocks. | yes | R14. A period, outcome and veto breakdown is a list view's filter and grouping; no endpoint |

### Platform

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C16 | **kn-notify's reserved variable `tenant.appUrl`** (spec p2/07's `tenant` gains a member): `{platform.ui-base-url, else platform.public-base-url}/{slug}` with no trailing slash, read with the tenant; empty when both settings are blank. Every render has it, so a module or flow mail can link into the tenant's app without knowing the platform's address. | yes (template authors) | R7. The thread link needs the app's address, which is the platform's setting, not a module's or a tenant's to keep (rule 1: one source) |
| C17 | **Deadlines and logs** (rule 8): every records and port call through `kn-module`'s client within the run's time left; the send 10000 ms. Logs and spans carry ids, outcomes, veto codes and counts, never an address, subject, body or keyword. | no | Rule 8; mail content stays out of logs |

### As built (kn-support, 2026-11-23)

The implementer's calls on what §3 left open. Module version 0.3.0.

- **C1, C2.** Threads also get **`slaState`**, a required `PICKLIST` of the clock states (default
  `none`): the worse of the two clocks (`breached`, `at-risk`, `pending`, `met`, `none`), written
  in every write that sets a clock's state. It is the inbox's one filter for C15's At risk and
  Breached ("either clock"); a list filter cannot `or` two fields.
- **C1, C6.** `ARRAY` fields take no item constraints in the field model, so the module normalizes
  `matchKeywords`, `excludeKeywords` and `autoReplyBlockedCategories` when it reads them: each item
  trimmed and lower-cased, one outside 1–100 characters ignored, the first 50 kept.
  `matchKeywords` is `required`; a template whose items all fail is skipped.
- **C3, C6, C15 (setup).** `kn.setup-tabs` takes at most four tabs, and the support setup page has
  four. Escalation contacts and reply templates are a second setup page,
  **`kn-support.setup.automation`** (`/m/kn-support/setup/automation`, *Support automation*, setup
  category `extensions`), two tabs; reply templates have detail, new and edit routes, contacts
  new and delete.
- **C8.** "Creation" is the instant kn-support opens the thread, the one it writes as the
  thread's `lastMessageAt`. The record's `createdAt` is stamped by the platform at insert, a few
  milliseconds later, so the suite measures due times from `lastMessageAt`.
- **C9.** The fire step lists each clock's running, due-within-warn threads not `waiting`, merges
  them oldest due first and reads each thread's escalations before it creates the missing levels
  (the unique key still decides a race). The clock's state is set from the highest passed level
  even when another run made it. Pending deliveries are read in two queries (`nextAttemptAt`
  empty, then passed). Order of a run: settle, fire, deliver. `FAILED` from kn-notify fails the
  delivery (`send-failed`); a missing escalation or thread fails it `gone`. Output counts
  `examined`, `fired`, `superseded`, `sent`, `skipped`, `failed`, `retried`, `settled`.
- **C12 (which messages).** Ingest files each inbound message with two new fields:
  **`autoReplyQueued`** (`BOOLEAN`, the mailbox's `autoReplyEnabled` at filing) and
  **`attachmentCount`** (`INTEGER`, the parts kept; `has-attachments` counts it plus
  `attachmentsDropped`). The job lists queued inbound messages, oldest first, and clears the flag
  once the message has a final decision, or when none is due: the mailbox is gone, inactive or
  has auto-reply off (no decision, C12), or the message is not an email. A queued message older
  than 24 hours gets a `failed` decision with reason `expired`. A claim conflict reads the
  decision: `pending` is resumed, any other clears the flag. A `pending` decision keeps the flag,
  so the next run resumes it.
- **C12 (send).** `reply.rs`'s steps 2–5 are one function, `reply::send`, called by `reply` and by
  the auto-reply with the outbound message's attributes, the port input and the thread's stamps.
  An auto-reply's stamps are `lastOutboundAt`, `lastMessageAt`, `messageCount` + 1 and
  `autoReplyCount` + 1, and leave `firstResponseAt`, `awaitingReply` and the clock (Q1). The
  `subject` variable is the reply subject (`Re: …`), as a person's reply's is. Its outbound
  message's `bodyText` is `Automatic reply: <message template>`: kn-notify renders the words, and
  the record keeps which template answered. Failure reasons: `template-missing`, `suppressed`,
  `send-failed`, `expired`, `gone`, and the reply guards' `spam` and `no-reply-address`.
- **C14.** `spam` also applies when the message's spam or virus verdict is `FAIL`. The daily budget
  is read once per mailbox per run and counted up as the run sends.
- **C15.** The report's period, outcome and mailbox filters and its grouping are the list's saved
  views (`views: true`): a module cannot seed `list-views`. The follow-up stamp is
  `threads::follow_up`, called after the counters; its failure is logged and never fails the
  delivery.
- **C16 (kn-dev).** The test map's `kn_notify::render::tests` are `kn_notify::template::tests`:
  kn-notify has no `render` module. In HTML, the escaping writes `/` as `&#x2f;`, which an
  attribute decodes back.
- **C17.** One `sla::Budget` (50 s, or the call's deadline when sooner) bounds every call of both
  jobs; a call past it is `ClientError::Timeout`.

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Business hours and their timezone | Never set; wall-clock minutes are what both SLA mailboxes promise | 0 mailboxes |
| `sla_risk_threshold_pct`, `escalation_user`, `escalation_group` | Never set; the warn offset and the contacts cover them | 0 mailboxes |
| `sla_paused_ms` and pause accounting | Never written; waiting suspends escalation without moving due times (R5) | reference |
| Push and SMS escalation channels | Q2 | 15 push deliveries |
| `requires_verified_sender`, `discloses_account_data` on templates | No requester is ever verified (0 threads), so the only safe answer to either is "never auto-send", which `autoSend` false says. Migration maps a template with either set to `autoSend` false | 0 verified; 2 + 1 templates |
| `auto_reply_min_confidence` on the mailbox | Never read; each template has its own | reference |
| `DISABLED_ON_MAILBOX` decisions | C12: a mailbox with auto-reply off is not evaluated | 40 rows |
| The auto-reply report endpoint | C15's view | `MAC:420-440` |
| The template guard's variable lists | C12 sends three variables only, so no template can reach more | `MTG` |

## 5. Questions (decided)

Craig, 2026-11-22: "Q1 no, Q2 yes".

| # | Question | Decision |
|---|---|---|
| Q1 | **Does an auto-reply stop the first-response clock?** The reference counted it. | **No** (decided). The clock is what wakes the escalation contacts; a keyword-matched answer that missed the point would silence them, and with 0 auto-replies ever sent nobody knows how often that happens. The report's follow-up count shows it; if it is low, a mailbox setting can let auto-replies count later. |
| Q2 | **Escalation by push** (15 of 45 deliveries in prod) is not built: email only until Kelta Next has a push channel. Is that acceptable for the move? | **Yes** (decided). Contacts keep getting email, which every contact already receives for `breach`; push returns as a channel of contacts when the platform has push. |

## 6. Test map

### Black-box (`acceptance/tenant-modules/kn-support/sla-auto-reply.spec.ts`, `forSlice('p6/07')`)

The suite installs kn-support as `console.spec.ts` does, with an agent and a manager, and an SES
mailbox (deliveries signed by the SNS fixture with every verdict `PASS`) for the auto-reply cases.
SLA cases use one-minute and two-minute times, a warn offset of 1 and breach offsets of 1 and 2,
and run the packaged jobs through `POST /api/job-runs`. Escalation and auto-reply mail is read in
Mailpit. Every case skips without `KN_SUPPORT_URL`; the mail cases without `MAILPIT_URL`.

| Rule | Test |
|---|---|
| R1, R2, C1, C8 | `› a new thread gets its due times from the mailbox, pending; a thread that needs no reply or is spam gets none` |
| C8 | `› a message joining a thread keeps its due times; changing the mailbox's minutes changes no thread` |
| R6, R7, C9, C11, C16 | `› warn sets at-risk and mails the warn contacts with the level, the subject and the thread link` |
| R6, C9 | `› breach sets breached and mails the breach contacts once, however many runs` |
| C9 | `› a late sweep fires only the highest passed level and records the lower ones superseded` |
| R7, C9 | `› a level without contacts mails nobody; an inactive contact is skipped` |
| R5, C9 | `› a waiting thread makes no escalation until it reopens` |
| R3, C10 | `› a reply before due meets the first-response clock; resolving meets the resolution clock` |
| R3, C10 | `› a clock that breached stays breached when the reply comes` |
| R4, C10 | `› marking a thread spam clears its clocks` |
| C3, C5 | `› contacts are tenant records; no caller writes escalations or deliveries` |
| R11, C12 | `› with shadow on, a matching first mail records shadow and sends nothing` |
| R10, R12, C12 | `› with shadow off, a matching first mail is answered from its template, Auto-Submitted auto-replied, threaded, and recorded sent` |
| R10, C14 | `› each veto is recorded with its code and sends nothing` (no-match, not-auto-send, low-confidence, ambiguous, blocked-category, automated, has-attachments, body-too-long, not-first-contact) |
| R10, C14 | `› HMAC mail is vetoed dmarc-not-passed` |
| R10, C14 | `› the daily budget stops auto-replies once spent` |
| C12 | `› a mailbox with auto-reply off records no decision` |
| R13, C7, C12 | `› one decision per message, however many runs` |
| Q1, C10 | `› an auto-reply leaves the first-response clock pending` |
| R14, C15 | `› a customer's mail within 72 hours of an auto-reply stamps followedUpAt` |
| R14, C15 | `› the auto-replies page is a seeded view whose route needs KN_SUPPORT__MANAGER` |

### Internal (kn-support)

| Rule | Test |
|---|---|
| C1–C7 | `tests/package_shapes.rs::collections_are_the_specs`, `tests/package_schemas.rs` (settings, template, views, jobs) |
| C8 | `threads::tests::due_times_only_when_needs_reply_and_not_spam`, `::join_keeps_due_times` |
| C9 | `sla::tests::levels_for_offsets`, `::only_the_highest_fires`, `::claim_by_unique`, `::waiting_skips`, `::delivery_backoff_and_exhaustion`, `::answer_mapping`, `::settle_repairs_resolution`, `::stays_inside_its_budget` |
| C10 | `actions::tests::reply_meets_first_response`, `::breached_stays_breached`, `::status_meets_resolution`, `::spam_clears_clocks` |
| C12 | `auto_reply::tests::claim_then_decide`, `::shadow_sends_nothing`, `::only_three_variables`, `::resume_pending` |
| C13 | `auto_reply::matcher::tests::vectors` (exclude, confidence, priority and category ties, ambiguity, the 20,000 cut) |
| C14 | `auto_reply::vetoes::tests::order_and_codes`, `::daily_budget_counts_sent_since_utc_midnight` |
| C15 | `threads::tests::follow_up_stamped_within_72_hours` |
| C17 | `sla::tests::never_logs_content`, `auto_reply::tests::never_logs_content` |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C16 | `kn_notify::render::tests::tenant_app_url_from_ui_base_url_else_public`, `::app_url_empty_when_unset`, `::app_url_is_reserved` |

Every rule of §2 and every change of §3 has a test above.

## 7. Contracts touched

- kn-protocol: spec p2/07's reserved `tenant` context gains `appUrl` (the message-template schema's
  description and kn-notify's render docs, C16).
- kn-support's own: the collections, settings, jobs, schedules, template, views and menu (C1–C15).
- No change to `kn-notify.send` beyond spec p6/06's version 2.

### Security paths

No new kn-dev entry: kn-notify is listed whole. kn-support's `.github/CODEOWNERS` adds
`/crates/kn-support/src/auto_reply/`, with its reason in its `CLAUDE.md`.

## 8. Docs to update

- kn-dev: `kn-notify/CLAUDE.md` (`tenant.appUrl`), `acceptance/tenant-modules/README.md`.
- kn-support: `CLAUDE.md`, `README.md` (SLA, contacts, reply templates, shadow mode),
  `.claude/docs/sla.md`, `.claude/docs/auto-reply.md`.
- `inventory/features.yaml`: `support.sla-escalation` and `support.auto-reply` → `port`,
  `target.phase: 6`, `decisionSource: reviewed` (this spec's PR); green at slice 11's gate.
- `specs/p6/README.md`: slice 07's Spec column; this status line.
