# P6.06 — kn-support: the console and replies

> **Amended by [p4/16](../p4/16-retire-module-code-ui.md) C11** (C16): the mail body is
> `kn.html-document`.
>
> **Status:** ✅ Built and formally gate-tested (2027-01-02; [support gate evidence](../../reports/p6-support-gate.json), support v0.4.1). Implementation, 2026-11-22. The kn-dev part: `Call::record` for direct actions
> (kelta-io/kn-dev#762, released as kn-sdk-rust v0.44.0), the view runtime's `module` adapter (#763),
> the Trusted Types rule for the mail frame (#764), `kn-notify.send` version 2 (#766), view routes as
> a collection's record page (#767), the view inputs (#768) and the server-side check of a module
> invoke (#770); the edge serving a new install's public routes without waiting behind other
> tenants' config events (#772). The kn-support part: module 0.2.0 in kelta-io/kn-support#2, #3 and
> #4. Every case of `console.spec.ts` passed on a local stack. As-built notes follow §3 and C13, C15
> and C17; Q1 (§5) was found while building.
> **Security paths:** not a security slice in the README's list, but its code PRs touch security
> paths, so each waits for Craig's review (CLAUDE.md rule 10):
> - kn-dev: kn-notify (listed whole) gains `kn-notify.send` version 2 (C13);
> - kn-support's own list (`.github/CODEOWNERS`, spec p6/05 C26) keeps `reply_token.rs`, which now
>   also mints (C12), and gains the reply sender `src/reply.rs` (C11: the one place that decides a
>   reply's recipient and headers) and the mail body component `ui/src/mail-body/` (C16: the one
>   place hostile HTML is rendered).
>
> This spec PR touches no security path.
> **Repos:** kn-support (C1–C12, C14–C18), kn-notify and kn-protocol (C13), kn-sdk-web and
> kn-shell (C15), kn-dev (`acceptance/tenant-modules/kn-support/console.spec.ts`, inventory) ·
> **Extractor session:** the p6/06 extractor session, 2026-11-22 · **Implementer session:** must
> be a different session.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `0e37380d`, kn-support `d0242ba`.

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/` unless they start
with `kelta-ui/`:

- `MC` = `controller/MailboxController.java`, `MRS` = `service/mailbox/MailboxReplyService.java`
- `MTRP` = `repository/MailboxThreadRepository.java`, `MAG` = `service/mailbox/MailboxAccessGuard.java`
- `MVS` = `service/mailbox/MailboxVerpService.java`
- `MHB` = `kelta-ui/app/src/components/MailboxHtmlBody/MailboxHtmlBody.tsx`,
  `MCP` = `kelta-ui/app/src/pages/app/MailboxConsolePage/MailboxConsolePage.tsx`

"Spec p4/NN", "p5/NN" and "p6/NN" are earlier slices, and their terms are used as defined there:
package, install, consent, principal, `writableBy: module`, direct action (spec p5/16 C1), port
call, module UI bundle and component (spec p4/08), view runtime and adapter (spec p2/29, p3/12
C13). Spec p6/05's terms (mailbox, thread, message, reply token, closed thread) are used as defined
there. README design calls 2, 4, 6 and 9 apply.

## 1. Scope

Inventory row: `support.console`.

Spec p6/05 files a support mailbox's mail into threads. This slice lets the support team work
them:

- an **agent** opens the inbox, reads a thread and its messages (the HTML in a sandboxed frame,
  attachments as downloads), **claims** it, moves its **status**, and **replies**;
- a **manager** also **assigns** a thread to someone else or unassigns it;
- the reply is mailed through `kn-notify.send` to the thread's requester only, from the mailbox,
  with a **reply token** in `Reply-To` and the threading headers, so the customer's answer joins
  the thread (spec p6/05 C15, C16).

The pieces:

- thread, message and mailbox fields (C2–C4);
- four **direct actions** (spec p5/16): `claim`, `assign`, `set-status`, `reply`, each on its
  thread record and gated by one of two module permissions (C5–C11);
- `kn-notify.send` **version 2**: Reply-To, From, the threading headers and `Auto-Submitted`, and
  the `Message-ID` in the answer (C13);
- the view runtime's **`module` adapter**, so a view's button calls a direct action (C15);
- the console pages as seeded views (C17) and one custom component, **`kn-support.mail-body`**
  (C16).

Slice 07 builds SLAs, escalation and auto-reply on these fields and actions.

**Gate suites:** none moves. The black-box cases are a new file,
`acceptance/tenant-modules/kn-support/console.spec.ts` (`forSlice('p6/06')`), written with this
spec. No gate list names the suite yet; slice 11 adds it to `acceptance/gate/p6.yaml`.

### Production usage (read 2026-11-22, aggregates only)

Read-only aggregates from the reference's production database (`default_transaction_read_only`),
counts only, no tenant identifiers. Every mailbox belongs to a tenant due to move.

| Fact | Count |
|---|---|
| Console API requests | 134 in 30 days, 2 tenants (inventory) |
| Threads | 28: 13 open, 11 archived, 3 spam, 1 resolved; 1 ever assigned; none `WAITING_ON_CUSTOMER` |
| Outbound replies | **1** ever (2026-09-12), delivered; 0 notes; 0 auto-submitted |
| Read markers (`mailbox_thread_read`) | 11 rows, 3 users |
| Mailboxes | 3; all set `reply_from_address` and a VERP domain |
| Threads with a verified requester | 0 |

So the console is used to read (134 requests) far more than to answer (1 reply). Reading, claiming
and replying must all work; the reply path must be safe more than it must be rich.

### Terms

| Term | Meaning |
|---|---|
| agent | An internal user holding `KN_SUPPORT__AGENT` (C5) and read on threads and messages. |
| manager | An agent who also holds `KN_SUPPORT__MANAGER` (C5). |
| support action | One of this slice's four direct actions, called through `POST /api/module-action-calls` with the thread as its `record` (spec p5/16 C4). |
| reply | An `outbound` `kn_support_messages` record and the mail kn-notify sends for it. |
| last inbound | The thread's inbound message with the latest `receivedAt`. |
| reply address | The `Reply-To` of a reply: the reply token address (spec p6/05 C15) when the mailbox has a `replyDomain` and the token fits, else the mailbox's `address`. |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An agent sees the threads of the mailboxes they may read, newest activity first, filterable to open, unassigned, closed or all; a thread they may not read is `404`, never `403`. | `MC:127-147`, `:418-434`; `MTRP:156-195` |
| R2 | Opening a thread shows every message in order, each with its sender, recipients, subject, text, the **sanitized** HTML only, its SPF/DKIM/DMARC and spam verdicts, its bulk, bounce and auto-submitted flags, and its attachments with the sniffed type beside the declared one. The raw HTML never leaves the server. | `MC:166-186`, `:469-521` |
| R3 | An agent **claims** a thread (assignee = themselves). A closed thread is not assigned. | `MC:188-199`; `MTRP:239-247` |
| R4 | Only a manager **assigns** a thread to another user or unassigns it. Assigning to someone who cannot work the thread is refused. | `MC:201-227`; `MAG:118-131` |
| R5 | An agent moves a thread to `open`, `waiting`, `resolved`, `closed`, `archived` or `spam`; anything else is `400`. `resolved` stamps the resolution time and `closed`/`archived` the close time, each once. | `MC:229-248`; `MTRP:249-282` |
| R6 | A reply carries **no recipient parameter**: it goes to the thread's requester, so the console cannot relay mail to an address the caller chose. | `MC:250-286`; `MRS:23-35` |
| R7 | A reply body is plain text, required, at most 100,000 characters. | `MC:60-62`, `:267-274` |
| R8 | A reply is refused, with a reason the agent can read, when the last inbound is a bounce or auto-submitted (a mail loop), when the requester's address is unattended, when there is no address, and when the address is suppressed after a bounce. | `MRS:93-134`, `MC:405-414` |
| R9 | The reply's subject is the thread's with one `Re: ` added unless it already starts with `re:` (any case); no subject gives `Re: (no subject)`. | `MRS:310-317` |
| R10 | The reply is from the mailbox (`reply_from_address`, else its address; `reply_from_name`, else its name). | `MRS:139-145` |
| R11 | `Reply-To` is the thread's signed reply address, else the mailbox's address. `In-Reply-To` is the last inbound's `Message-ID`; `References` is its chain plus that id, the last 20 ids. A header value that fails validation is dropped and the reply still goes. | `MRS:183-242`; `MVS:20-60` |
| R12 | A sent reply is recorded as an outbound message with its author, its `Message-ID` and its delivery state, and stamps the thread's first response (once) and last outbound times. | `MRS:156-172`, `:244-275`; `MTRP:283-301` |
| R13 | The message body is rendered in a frame with an empty `sandbox` and a `default-src 'none'` policy; remote images stay blocked until the agent loads them, with the count shown; the frame has a fixed height and runs no script. | `MHB:1-143` |
| R14 | An attachment downloads, never renders: `Content-Disposition: attachment`, `nosniff`, a type from the bytes; a failed virus scan does not download. | `MC:288-369` |
| R15 | One tenant's agents never see or act on another tenant's threads. | RLS on every table (`V191`) |

## 3. Deliberate changes

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The manifest and package grow** (spec p6/05 C1 said this slice widens the consent; the upgrade shows it, spec p4/03 C25).<br><br>**Manifest:**<br>- `permissions.objects` adds read on `users`, with field grants (spec p4/02 C15a) that leave only `email`, `status`, `userType` and `name` visible (as spec p6/02 C1);<br>- `actions`: `claim`, `assign`, `set-status`, `reply`, each `direct: true` with its `permission` (C5), not `async`, `timeoutMs` 10000 (`reply` 20000);<br>- `requires` adds `{port: "kn-notify.send", version: 2}` (C13).<br><br>**Package** (new files beside 05's): `records/permissions.json` and `records/profile-system-permissions.json` (C5); `records/flow-tools.json` (the four actions' rows, spec p4/04 C1: input and output schemas, `errors` C10); `records/message-templates.json` (C11); `ui/` (C16) and the views, routes, menu item and messages of C17.<br><br>The upgrade from 0.1.0 adds fields, rows and capabilities and drops nothing: not destructive. | yes (consent) | README design call 2. Consent names what the module uses (spec p4/12 C3) |

### Data

Spec p6/05's collections keep every field; this slice adds these (spec p6/05 §5 → Hand-offs).

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C2 | **`kn_support_threads` gains:**<br>- `assignee`: `LOOKUP` to `users`;<br>- `assignedAt`: `DATETIME`;<br>- `awaitingReply`: `BOOLEAN`, default false;<br>- `firstResponseAt`, `lastOutboundAt`, `resolvedAt`, `closedAt`: `DATETIME`.<br><br>Ingest (spec p6/05 C16) sets `awaitingReply` to the thread's `needsReply` on every inbound message it files; a sent reply (C11) sets it false. Every write goes through `If-Match` with spec p6/05 C16's three retries. The status picklist is unchanged. | yes | R3, R5, R12. `assignee` replaces the reference's `ASSIGNED` status: who holds a thread and where it stands are two questions, and a thread a manager unassigns should not change status. `awaitingReply` replaces per-user read markers (§4) |
| C3 | **`kn_support_messages` gains:**<br>- `author`: `LOOKUP` to `users` (an outbound message's agent);<br>- `deliveryStatus`: `PICKLIST` `sending` \| `queued` \| `sent` \| `failed` \| `suppressed` (outbound only);<br>- `emailMessage`: `STRING`, max 36 (the `email-messages` id kn-notify answered, spec p4/07 C22).<br><br>An outbound message's `messageId` is the `Message-ID` kn-notify answers (C13), so the customer's `In-Reply-To` finds it (spec p6/05 C16 rule 1). | yes | R2, R12. The email log keeps the delivery's own state; the message keeps what the console needs |
| C4 | **`kn_support_mailboxes` gains** `replyFromAddress` (`EMAIL`, max 254, lower case) and `replyFromName` (`STRING`, max 100). Both optional. | yes | R10 |

### The actions

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C5 | **Two module permissions** (`records/permissions.json`, spec p5/14 C7): `KN_SUPPORT__AGENT` ("Work support threads: claim, change status, reply") and `KN_SUPPORT__MANAGER` ("Assign support threads to others"), each `setupGrade: false`, `delegationGrantable: false`. `records/profile-system-permissions.json` grants both to the System Administrator profile. kn-support's `README.md` lists the grants a tenant gives its agents: read on mailboxes, threads and messages, `KN_FILES__USE`, and `KN_SUPPORT__AGENT`; managers also `KN_SUPPORT__MANAGER`. | yes | R1, R4. Spec p6/05 Q1 (decided): per-mailbox roles are profile grants. The reference's `AGENT` and `MANAGER` roles become these two permissions, and `VIEWER` is read alone |
| C6 | **Every action is a direct action on its thread** (spec p5/16 C1–C5): `POST /api/module-action-calls` with `action` `kn-support.<key>`, `parameters`, optional `idempotencyKey` and the `record` relationship `{type: "kn_support_threads", id}`. **Core decides who may:** the caller is a user holding the action's permission, and the caller can read the record, else `404` (spec p5/16 C4 (4), (7)): the same answer for a thread of another mailbox the caller may not read, another tenant's and an unknown id (R1, R15). **The module acts as its principal** and writes the thread and message records (`writableBy: module`). Each action reads the thread first, as the principal; a call without a `record`, or with a record of another collection, answers the error `Support.Invalid`. The call's `caller.sub` is the acting user: it is the claim's assignee and the reply's `author`, never a parameter. | yes | README design call 4: who sees what is core's rule. Core checks the caller's read of the thread before the module runs, so the module filters nothing for the user. A direct action, unlike a module route acting for its caller (spec p5/01), writes as the module, which is what `writableBy: module` collections need; and flows can call the same actions (spec p4/04) |
| C7 | **`claim`**: parameters `{}`. A closed thread (spec p6/05 terms) answers `Support.ThreadClosed`. Else `assignee` = the caller and `assignedAt` = now (a thread the caller already holds is answered unchanged). Output `{thread: <id>, assignee: <id>}`. | yes | R3 |
| C8 | **`assign`** (permission `KN_SUPPORT__MANAGER`): parameters `{assignee: <user id> \| null}`. A closed thread: `Support.ThreadClosed`. `null` unassigns (`assignee` and `assignedAt` cleared). Otherwise the module reads the user (`GET /api/users/{id}`, C1's fields): not found, not `ACTIVE`, or `userType` other than `INTERNAL` answers `Support.AssigneeInvalid`. Output as C7's. | yes | R4. The reference checked membership of the mailbox, which Kelta Next does not have (spec p6/05 Q1: every holder of the read grant reads every mailbox). What remains checkable is that the assignee is a person who can sign in as staff; whether their profile holds the grants is the admin's grant, which core enforces when they open it |
| C9 | **`set-status`**: parameters `{status}`, one of `open`, `waiting`, `resolved`, `closed`, `archived`, `spam` (the input schema refuses anything else: `400` before the call, spec p5/16 C4 (6)). Any status may follow any other, as in the reference. `resolved` sets `resolvedAt` when it is empty; `closed` and `archived` set `closedAt` when it is empty; no transition clears either. Setting the current status changes nothing. Output `{thread, status}`. | yes | R5. Slice 07 adds the SLA effects to this action |
| C10 | **Errors.** Each action's `flow-tools` row lists the error names it raises, so spec p5/16 C5 maps them to `outcome: error`: `Support.Invalid`, `Support.ThreadClosed`, `Support.AssigneeInvalid`, `Support.Spam`, `Support.AutomatedMail`, `Support.NoReplyAddress`, `Support.Suppressed`, `Support.TemplateMissing`, `Support.SendRefused`, `Support.SendLimited` (with `cause` the seconds to wait), `Support.Unavailable` (a platform or port call failed or timed out; nothing was sent, a repeat is safe, C11). `cause` is a code, never an address, header or body. `ui-messages` rows `module.kn-support.errors.<name>` (area `app`) hold the text the console shows (C15). | yes | R8: a refusal the agent can read. A closed set the console and flows can act on |
| C11 | **`reply`**: parameters `{body}` (string, 1–100000 characters; the input schema is closed, so any other member, a recipient included, is `400` before the call). In order:<br>1. **Guards**, each answering its error with nothing written: the thread's status is `spam` → `Support.Spam`; the last inbound has `bounce` true, or an `autoSubmitted` other than `no` → `Support.AutomatedMail`; the requester's address is empty, under `.invalid`, or unattended by the install setting `unattended-local-parts` (spec p6/05 C12) → `Support.NoReplyAddress`.<br>2. **Claim the reply:** create the outbound `kn_support_messages` record: `thread`, `mailbox`, `direction: outbound`, `kind: email`, `dedupeKey` = hex SHA-256 of `"out\n" + <the call's callId>`, `author` = the caller, `fromAddress`, `fromName`, `toAddresses` = the requester, `replyToAddress` = the reply address, `subject` (R9), `bodyText` = the body, `snippet`, `inReplyTo`, `references`, `deliveryStatus: sending`, `sentAt` now. A unique violation on `dedupeKey` means this call ran before: the record is read and, if its `deliveryStatus` is no longer `sending`, its outcome is answered again; else the send below repeats with the same key.<br>3. **Send** (C13) as the principal: `port: kn-notify.send`, `version: 2`, `op: send`, `idempotencyKey` the outbound record's id, `timeoutMs` the least of 10000 and the call's time left, `input`: `to` the requester; `templateKey` `kn_support.reply`; `variables` `{body, subject, mailboxName, agentName}` (`agentName` the caller's `name`, else empty); `record` the thread; `replyTo` the reply address; `fromName` the mailbox's `replyFromName`, else its `name`; `fromAddress` the mailbox's `replyFromAddress` when set; `inReplyTo` and `references` (R11: the last inbound's `messageId`, its `references` plus that id, the last 20; ids that fail C13's grammar are left out, and the reply still goes); `autoSubmitted: no`.<br>4. **Record the answer:** `output` with `QUEUED` or `SENDING` → `deliveryStatus: queued`; `SENT` → `sent`; `FAILED` → `failed` (answered `Support.SendRefused`); `SUPPRESSED` → `suppressed` (answered `Support.Suppressed`); each with `emailMessage` and `messageId` from the output. `Notify.UnknownTemplate` → `failed`, `Support.TemplateMissing`; `Notify.Invalid` → `failed`, `Support.SendRefused` (`cause` its constraint code); `Notify.LimitExceeded` → the record stays `sending`, `Support.SendLimited`; a port error, timeout or unavailable answer → the record stays `sending`, `Support.Unavailable`.<br>5. **The thread**, on `queued` or `sent` only: `firstResponseAt` when empty, `lastOutboundAt`, `lastMessageAt`, `messageCount` + 1, `awaitingReply: false`.<br><br>Output `{message: <outbound id>, deliveryStatus, messageId}`. | yes | R6–R12. The record before the send makes a repeated call (a timeout, a double click with one `idempotencyKey`) send one mail: kn-notify dedupes on the record's id (spec p4/07 C22). The guards are the loop rules the reference applied; suppression is kn-notify's one check (spec p5/13 C3): a support reply is transactional (README design call 6), so a `BOUNCE` stops it and an unsubscribe does not. Bulk mail (a list) may be answered, as in the reference. A first response counts once kn-notify accepted the mail: its later delivery state is the email log's (C3), and slice 07 decides what the SLA clock reads |
| C12 | **Minting the reply token** (`reply_token.rs`, spec p6/05 C15's form, key and rules): `local` is the mailbox `address`'s local part, the domain the mailbox's `replyDomain`, the key the credential `reply-token`'s `current`. No `replyDomain`, no `reply-token` credential (`CREDENTIAL_UNAVAILABLE`, `CREDENTIAL_NOT_DECLARED`), or a local part that would exceed 64 characters with the token → the reply address is the mailbox's `address`, and the reply still goes (threading then rests on `In-Reply-To`). A credential read that fails transiently answers `Support.Unavailable`. | yes | R11. Spec p6/05 C15 verifies exactly what this mints; one module holds both halves |

### Sending

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C13 | **`kn-notify.send` version 2** (kn-protocol `schemas/ports/kn-notify.send.v2.schema.json`; kn-notify's manifest `provides` `{port: "kn-notify.send", version: 2}`, which serves version 1 calls unchanged, spec p4/07 C1). The input is version 1's plus six optional members:<br>- `replyTo`: one addr-spec, at most 254, no display name;<br>- `fromName`: 1–100 characters, no control character; the display name for this message in place of `notify.from.name`;<br>- `fromAddress`: one addr-spec; accepted only when the tenant sends through its own relay (`notify.relay.host` set, spec p5/12) and its domain equals, ignoring case, the domain of `notify.relay.from-address`; it is then the `From` and the envelope sender. Otherwise `Notify.Invalid` (`cause` `fromAddress`);<br>- `inReplyTo`: one msg-id, `<` + 1–250 of `[!-;=?-~]` + `@` + 1–250 of the same + `>`;<br>- `references`: 1–20 msg-ids of the same grammar, at most 998 characters joined by single spaces;<br>- `autoSubmitted`: `auto-generated` (the default, today's header), `auto-replied`, or `no` (no `Auto-Submitted` header).<br><br>Every header value is checked against its grammar before anything is stored; a value outside it is `Notify.Invalid` with the member's pointer, never a header. The output gains `messageId`: the `Message-ID` the mail is sent with (`<{email-messages id}@{From domain}>`), now fixed when the message is queued and stored with it (its `From` domain decided then), so delivery and the answer agree. The six members are stored on the `email-messages` row and used by every delivery attempt; `replyTo`, `fromAddress` and `autoSubmitted` are readable attributes of the email log, and `inReplyTo` and `references` are not shown. `kn-notify.email` (the flow action) and the public send are unchanged.<br><br>**As built** (the implementer's calls on what this row left open): a `fromAddress` refusal's `cause` is `tenantRelay at /fromAddress` (a grammar refusal is `format at /fromAddress`); every delivery attempt checks the From rule again against the relay then in effect and fails `RELAY_NOT_CONFIGURED` (permanent) when the tenant dropped its relay or changed its domain since; `messageId` is the header value with its angle brackets (`<{id}@{domain}>`), and `null` when the tenant had no From address when the message was queued (the attempt then derives it, as before); a version 1 call's Message-ID is fixed and stored too, but not answered. `email-message.v1` `$defs/recordIdentifier.type` now takes a collection name with underscores (`^[a-z][a-z0-9_-]{0,99}$`, kn-notify's own check already did), so `record: {type: "kn_support_threads"}` is valid in versions 1 and 2. kn-notify's module version is 2.10.0. | yes (module authors) | R10, R11, R12. README design call 6: all mail goes through `notify.send`, so the send must carry what a reply needs. The From rule keeps a tenant to its own domain on its own relay (spec p5/12 C10: a tenant domain through the platform relay fails SPF and DMARC; the platform's own domain is never a tenant's to vary). Version 2, not a change to version 1, because a port version is additive (spec p4/07 C1). `no` exists because a human's reply is not automatic mail: marking it so tells the customer's systems to ignore it |
| C14 | **The reply template** `kn_support.reply` (`records/message-templates.json`, spec p4/07 C29): locale `en`, subject `{{subject}}`, text body `{{body}}` followed by an empty line and `{{agentName}}` and `{{mailboxName}}` on two lines, an HTML body with the same parts escaped and `white-space: pre-wrap`, `variables` schema of the four (none secret), `transactional: true`. The tenant edits it like any template (a signature, a footer), and an upgrade keeps the edit. | yes | Rule 1: what a reply looks like is the tenant's data, not code. The reference sent the bare body (`MRS:149-150`) |

### The console

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C15 | **The view runtime's `module` adapter** (kn-sdk-web `@kn/blocks/view-runtime`, `createModuleAdapter()`; kn-shell's `VIEW_ADAPTERS` installs it beside `flow`). An `invoke` action with `adapter: "module"` and `operation` a direct action's tool key (`<moduleId>.<key>`) calls `POST /api/module-action-calls` as the signed-in user: input members `collection` and `id` name the `record` together (one without the other refuses the run, as `flow.launch` does), and every other member is a parameter. Each run sends a fresh `idempotencyKey`, so one click is one call. On `outcome: output` the action list goes on, and the page's sources and lists read again, so the change shows without a reload. On `outcome: error` the list stops and the page shows the message `module.<moduleId>.errors.<name>`, else a generic message naming the error. A `404` (no such action, or the caller may not call it) is `VIEW_ADAPTER_UNAVAILABLE`, any other failure `VIEW_ACTION_FAILED`, never retried. The controller asks the `module` adapter for any operation of the key grammar whose first segment is not first-party (`kn`, `shell`, `core`) instead of a fixed table. In preview the action is inert, as today. | yes | The view schema already declares `adapter: "module"` ("a protocol-registered action … of the installed capability"), but no host installed it. With it, every module's direct actions are buttons an admin places in the builder: no module code per button (memory: admin UI is metadata; README design call 9) |
| C16 | **The component `kn-support.mail-body`** (kn-support's UI bundle `ui/`, built with `@kn/mfe-vite`'s `knModule` and registered with `registerComponent` and its descriptor, spec p4/08; kn-support is an operator-registered version, so its bundle runs on the app origin, spec p4/08 C2). Props: `html` (string, bindable: the message's `bodyHtml`), `blockedImages` (integer, bindable), `height` (120–2000, default 480). It renders one `iframe` whose `sandbox` attribute is the empty string, with `referrerpolicy="no-referrer"` and `srcdoc` a document whose `<meta http-equiv="Content-Security-Policy">` is `default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src 'none'; form-action 'none'; base-uri 'none'`, a `<meta name="referrer" content="no-referrer">`, the component's own fixed style, and the `html` as given. With `blockedImages` above 0 it shows the count and a **Load images** button (with the warning that loading tells the sender the mail was opened); a click rewrites each `data-kn-remote-src="…"` to `src="…"` in the given string (no parse) and widens `img-src` to `data: https:`. `cid:` images stay placeholders. The frame never gets a `sandbox` token, never runs a script, makes no request of its own and has a fixed height. Test ids `mail-body`, `mail-body-frame`, `mail-body-remote-images`, `mail-body-load-images`. The descriptor's category is `display`; placements `view`.<br><br>**The shell's Trusted Types.** Setting `srcdoc` is a TrustedHTML sink, and the shell's `default` policy passes it only through its generic no-script `srcdoc` rule (kn-shell `src/boot/trustedTypes.ts`, `isNoScriptSrcdoc`, mirrored in kn-sdk-web `harness/trustedTypes.ts`): the document must begin exactly with `<!doctype html><html><head><meta http-equiv="Content-Security-Policy" content="…">`, so the CSP meta comes first, before the charset and referrer metas. **The shell's CSP still applies** inside the frame: a `srcdoc` document inherits its parent's policy, so after **Load images** remote images load only from the origins the deployment's shell `img-src` admits, which is the edge setting `edge.image-origins` (filled into the `shell` profile of `edge.response-headers` as `{imageOrigins}`; empty by default, so by default no remote image loads even after Load images). | yes | R13. README design call 9: the one place the catalog cannot express (sandboxed third-party HTML). The sanitizer (spec p6/05 C13) is half the defence; the empty sandbox and the CSP do not depend on it. `cid:` images would need a download link per image inside an opaque frame; prod has none (§4) |
| C17 | **The console pages**, seeded views of area `app` (spec p2/29), each route needing `KN_SUPPORT__AGENT` (`ui-routes` `permission`), with a menu item **Support** in the app navigation for the same permission:<br>- **`kn-support.inbox`** (`/m/kn-support/inbox`): `kn.page-header` and a `kn.record-list` of `kn_support_threads` with `views: true` (saved views and the filter builder, so an agent saves "Assigned to me"), columns `subject`, `requesterEmail`, `mailbox`, `status`, `assignee`, `awaitingReply`, `lastMessageAt`, default sort `-lastMessageAt`, and filters status (Open = `open` and `waiting`, the default; Closed = `resolved`, `closed`, `archived`; Spam; All), unassigned (`assignee` empty) and mailbox; row detail `kn-support.thread`.<br>- **`kn-support.thread`** (`/m/kn-support/threads/:id`): `kn.record-detail` of the thread (subject, requester, mailbox, status, assignee, `needsReply`, `awaitingReply`, the times of C2); buttons **Claim**, **Assign** (a dialog with a user lookup; shown to managers), **Status** (a dialog with the six statuses) and **Reply** (a dialog with a multi-line body field and **Send**), each a `kn.button` whose click invokes its action through C15; a `kn.related-list` of the thread's messages, oldest first, columns `direction`, `fromAddress`, `snippet`, `receivedAt`, `sentAt`, `deliveryStatus`, row detail `kn-support.message`.<br>- **`kn-support.message`** (`/m/kn-support/messages/:id`): `kn.record-detail` of the message (from, to, cc, reply-to, subject, the verdicts, `bulk`, `bounce`, `autoSubmitted`, `unattended`, `attachmentsDropped`, `htmlDropped`, `author`, `deliveryStatus`), `kn-support.mail-body` bound to `bodyHtml` and `blockedImages` (shown when `bodyHtml` is not empty), `bodyText` as plain text, and `kn-files.attachments` for the message (spec p6/04 C15: downloads are attachments; agents hold no edit, so no upload or delete shows).<br><br>Spec p6/05 C21's setup tab **Threads** links to the inbox. Copy: `module.kn-support.console.*`.<br><br>**As built, the view inputs (kn-dev, 2026-11-22).** The dialogs collect input with three generic `@kn/blocks` view blocks, each writing one view state entry the view declares; an `invoke` input reads it as `{"$state": name}`, a `setState` clears it, and a preview edits them and invokes nothing:<br>- **`kn.text-input`** 1.0.0: `state` (required), `label` (required; text or a `$message` binding), `multiline` (default false), `rows` (2–20, default 4), `maxLength` (1–100000; the entry's own `maxLength` caps it too), `required` (default false), `placeholder` (text or binding). A labelled input or text area.<br>- **`kn.choice-input`** 1.0.0: `state`, `label`, `options` (required, 1–50 of `{value, label}`, `value` 1–200 characters, `label` text or binding), `required`. A labelled native select; its first option, "Choose…", writes `null` to a nullable entry, else `""`.<br>- **`kn.record-input`** 1.0.0: `state`, `label`, `collection` (required), `displayFields` (required, 1–5 field names; a row shows their values, typing searches the first by `icontains`), `filters` (fixed `eq` filters, field name to text), `required`. A labelled combobox over `GET /api/<collection>` as the signed-in user, writing the chosen record's id.<br><br>The `state` prop carries the props-dialect annotation **`x-kn-state: "string"`** (kn-protocol `component.v1`): on a node, an entry the view does not declare is `VIEW_STATE_UNRESOLVED` (a draft's warning, a publish's error) and an entry whose concrete type is not `string` (with or without `null`) is `VIEW_STATE_ASSIGNMENT`, at `/nodes/<i>/props/state`, in kn-core's validator and the client's `stateRefProblems` alike (kn-protocol `view-corpus.v1.json`); the runtime renders such a node as a node-local error. | yes | R1, R2, R14. README design call 9: every page is a seeded view the tenant can change in the builder. R14 is kn-files' (spec p6/04 R9) |
| C18 | **Deadlines** (rule 8): records and port calls through `kn-module`'s client, each the least of its own deadline and the action's time left; the `kn-notify.send` call 10000 ms; `GET /api/users/{id}` 5000 ms. No retry inside an action: the caller's repeat with the same `idempotencyKey` is the retry (C11 step 2). Logs and spans carry the thread id, the action, the outcome and the error name, never an address, subject, body or header value. | no | Rule 8; rule 5's spirit for mail content |

**C15 as built** (kn-sdk-web, the details the row leaves open):

- `ViewAdapters.module` is a `ViewModuleAdapter`, `(operation) => handler`: the controller asks it
  for any key whose first segment is not first-party, so no table lists module operations.
  `flow` and `service` stay fixed tables.
- A module call's failures are never `retryable` (no Retry button): a repeat is the user's own
  click, a new call with a new `idempotencyKey`. `collection` or `id` alone refuses the run before
  any request, as `VIEW_ACTION_FAILED`. An answer that is neither `outcome: output` nor
  `outcome: error` with an error `name` is `VIEW_ACTION_FAILED`.
- "The page's sources and lists read again": the view's sources abandon any read in flight and
  read again, and the host invalidates every record query of the tenant (`['kn', slug,
  'records']`), so `kn.record-detail`, `kn.record-list` and `kn.related-list` read again too.
- The generic message is `@kn/blocks`' `blocks.view.moduleError` ("That action was refused:
  {name}"), the error name as text.
- No view component writes user input into view state yet: a dialog's fields reach `parameters`
  only through `$state` bindings (`input: {body: {$state: "replyBody"}}`) once a component writes
  that state, which C17 needs (Assign, Status, Reply).
- **The server-side admission** (kn-core, 2026-11-22). kn-core's view checker
  (`Catalog::adapter`, core-authz `views.rs`) admits `adapter: "module"` with an operation of the
  form `<moduleId>.<key>` when it is a direct action of an install: the key is in the install's
  `tenant_module.direct_actions` (its version's direct actions as tool keys, the same filter as a
  call's, written by the apply with the version; migration `0108` fills it for existing installs)
  and the module's own `flow-tools` row of kind `module` exists (`owner` `module:<moduleId>`), so
  the operation's first segment alone admits nothing. It is one query on the caller's
  transaction, bound to the operations the definition names. Any other operation (a flow-only
  action, an action the module does not declare, a module no install has) is
  `VIEW_ADAPTER_UNAVAILABLE` at `/actions/<id>/adapter`, a draft's warning and a publish's error;
  `service` stays refused. No name oracle: a caller without `VIEW_SETUP` (the read of installed
  manifests) gets every well-formed key answered as found, as a flow name without
  `MANAGE_WORKFLOWS` (spec p3/12 C13). **Install ordering:** a package apply writes the package's
  rows before the install row, so the apply carries its version's direct actions
  (`PackageTree::direct_actions`, `ApplyContext::direct_actions`), and an operation of the module
  being installed or upgraded is checked against those alone, never the old install's list. A
  module's own views therefore validate in the apply that installs it, whatever order its
  `flow-tools` and `ui-views` rows are written in (DB tests
  `authz_it::module_installs::view_actions`).

### As built (kn-support, 2026-11-22)

What the rows left open, decided while building kelta-io/kn-support#2:

- **C1.** The module is version 0.2.0, with a `ui` member (the `kn-support.mail-body` bundle).
  `users` has no `name` field, so the agent's name in a reply is `firstName lastName`, joined by a
  space (empty when the user has neither).
- **C2.** A thread's `awaitingReply` is set by each inbound mail from its own `needsReply` (an
  automatic or unattended mail leaves it as it was) and cleared by an accepted reply.
- **C3.** An outbound message's `toAddresses` is one TEXT address, as inbound mail stores it.
- **C6.** The handler reads the thread from the call's `record` (kn-sdk-rust v0.44.0,
  `Call::record`). A missing record, or one of another collection, is `Support.Invalid` with
  `cause` `record`. kn-support's tests build the caller with `kn_jose::call::Caller`, a
  dev-dependency, until the SDK re-exports it.
- **C11.** The outbound message is written, keyed by the call id, before kn-notify is called; the
  thread is stamped only after kn-notify accepts. A repeat of the same call on the same replica is
  answered by kn-module's idempotency cache. A repeat that reaches the handler (another replica, a
  restart) resumes the stored message: `sending` calls kn-notify again with the same key, and any
  other status answers the first outcome. kn-notify's `messageId` loses its angle brackets before
  it is stored.
- **C16.** The frame's document is a no-script `srcdoc`, which the shell's default Trusted Types
  policy accepts (#764). Its CSP meta comes first, with `default-src 'none'` and only passive
  directives. The component descriptor carries `codeExport: null`, which the conformance kit's U9
  check needs.
- **C17.**
  - There is no **Support** menu item: a module cannot ship `ui-menus` (spec p4/08 C13; menus are
    the tenant's layout). The README tells the tenant to link the inbox route from the app menu,
    and the setup tab **Threads** opens with a button to the inbox.
  - The inbox uses the record list's `filters`, not `views: true`: `views: true` replaces `filters`
    with the filter builder, and the default Open filter would be lost. Its status filter is `in`
    (Open = `open,waiting`, the default), unassigned is `isnull` on `assignee`, and mailbox is `eq`.
  - **Assign** shows to every agent. Views have no permission binding, so core's refusal is the
    manager check.
  - The dialogs use `kn.record-input` (Assign: active internal users), six `kn.button`s (Status)
    and a multi-line `kn.text-input` (Reply). **Send** runs `reply`, then clears the body and
    closes the dialog; the clear and the close run only on `outcome: output`.
  - The thread page's fields and its messages list sit in the record detail's `body` slot (a
    `kn.record-section` of `kn.record-field`s, then the `kn.related-list`): a record block reads
    the record of the detail it sits in, and beside it renders nothing.
  - The thread and message routes name their collection in `params.collection`, so a related-list
    row's link (its first column) opens the module's page, not the generic record page (#767).

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `/api/support/threads`, `/threads/{id}`, `/threads/summary`, `/my-mailboxes`, the four `POST` routes, the attachment download route | Threads and messages are records (generic API, list views); the actions are direct actions (C6); downloads are kn-files' (spec p6/04) | `MC`; 134 requests |
| The `ASSIGNED` status | `assignee` (C2) | `MTRP:239-247`; 1 assigned thread |
| Per-user read markers (`mailbox_thread_read`) and "mark read on open" | `awaitingReply` (C2) shows the shared inbox's question, "who still owes this customer an answer". A read with a side effect would make every API read a write | 11 rows, 3 users |
| The summary counts and the shell badge (`open`, `unassigned`, `atRisk`, `breached`) | Each is a list view's filter (C17); a shell badge for any list is a generic shell feature when a tenant asks; slice 07 adds the SLA filters | `MC:149-164` |
| The "mine" tab | A saved list view per agent (C17, `views: true`): the view runtime has no current-user filter value, and one is a generic feature when a second module needs it | `MTRP:170-174` |
| Mailbox membership checks (`MailboxAccessGuard`) | Core's grants (spec p6/05 Q1, C6) | `MAG` |
| Internal notes (`kind: note`) | No route wrote one; 0 in prod. The picklist value stays (spec p6/05 C5) | `MC` has no note route |
| Inline `cid:` images in the body | C16; prod's 21 attachments are all zip reports | spec p6/05 §1 |
| `requester_verified`, `priority`, `category` on threads | Never set: 0 verified, every priority `NORMAL`, every category empty | prod |
| Recording a reply that the email service refused synchronously (`MRS:156-166`) | kn-notify queues; a later failure is the email log's (C3, C11) | — |

## 5. Open questions

The spec as written had none: every call above is a design call, and spec p6/05 Q1 (per-mailbox
teams wait; access is profile grants) is decided and this spec follows it. Q1 below was found while
building 06 and is the only open question.

**Q1 (not blocking 06): remote images in mail stay blocked even after Load
images.** The `srcdoc` frame inherits the shell's CSP, so a remote image loads only from an origin
in the edge setting `edge.image-origins` (`{imageOrigins}` in the `shell` profile of
`edge.response-headers`). Its default is empty, and an origin allow-list cannot name arbitrary
senders' hosts, so on a default deployment **Load images** rewrites the tags (`data-kn-remote-src`
to `src`) but the browser loads nothing. 06 does not widen the default. **Recommendation:** an
image proxy, a later generic slice: on an agent's **Load images**, the server (kn-files, or the
module through kn-files' port) fetches each remote image under egress rules, keeps only a sniffed
image type within a size cap, stores it as an attachment of the message, and the frame shows it
from the store's one origin, which an operator can list in `edge.image-origins`. Until then remote
images stay blocked, which is also the privacy-safe default (no read receipt to the sender). The
browser case checks only that the tags are rewritten.

## 6. Test map

### Black-box (`acceptance/tenant-modules/kn-support/console.spec.ts`, `forSlice('p6/06')`)

The suite installs kn-support in tenant A (and B when configured) as `inbound.spec.ts` does, with
`inbound-hmac` and `reply-token`; creates an agent (C5's grants), a manager (plus
`KN_SUPPORT__MANAGER`), a user holding `KN_SUPPORT__AGENT` without the read grants, and a portal
user; and files mail into threads through the HMAC sender. Replies are read in Mailpit. Every case
skips without `KN_SUPPORT_URL`; the mail cases without `MAILPIT_URL`; the browser cases without
`UI_*`.

| Rule | Test |
|---|---|
| C1 | `› the install's consent lists the four direct actions, their permissions and kn-notify.send v2` |
| C5, C6 | `› module-actions lists claim, set-status and reply to an agent, assign only to a manager, none to a user without the permissions` |
| R3, C7 | `› an agent claims an open thread and becomes its assignee` |
| R3, C7, C8 | `› claiming or assigning a closed thread is ThreadClosed` |
| R4, C8 | `› a manager assigns to an active internal user and unassigns; a portal, inactive or unknown user is AssigneeInvalid` |
| R4, C6 | `› assign is 404 to an agent without the manager permission` |
| R1, C6 | `› every action is 404 to a caller who cannot read the thread` |
| R5, C9 | `› set-status moves a thread through waiting, resolved, closed, open; resolvedAt and closedAt are stamped once; an unknown status is 400` |
| C2, C6 | `› no caller writes assignee, status or awaitingReply through the records API, MODIFY_ALL_DATA included` |
| R6, R9–R11, C11–C13 | `› a reply reaches the requester only (a recipient parameter is 400), with the subject Re:, the mailbox name, the reply token in Reply-To, In-Reply-To and References, and no Auto-Submitted` |
| R12, C2, C3, C11 | `› a reply records an outbound message with its author, Message-ID and deliveryStatus, and stamps firstResponseAt, lastOutboundAt and awaitingReply` |
| R12, C11 | `› a second reply keeps firstResponseAt` |
| C11 | `› two calls with one idempotencyKey send one mail and record one message` |
| R8, C11 | `› a reply after a bounce or auto-submitted mail is AutomatedMail; to an unattended requester NoReplyAddress; on spam Spam; none writes a message` |
| R8, C11 | `› a reply to a bounced address is Suppressed and records a suppressed message; an unsubscribed address still gets it` |
| R11, C12 | `› the customer's answer to the reply joins the thread by its reply token, and awaitingReply is true again` |
| R11, C12 | `› a mailbox without replyDomain replies with Reply-To the mailbox address` |
| C13 | `› replyFromAddress without the tenant's relay is SendRefused and records a failed message` |
| R7, C11 | `› an empty body or one over 100000 characters is 400 and sends nothing` |
| C14 | `› an edited kn_support.reply template is what the customer receives` |
| R15, C6 | `› tenant B's agent cannot act on tenant A's thread: 404` |
| R1, R2, R13, C16, C17 | `› (browser) an agent opens the inbox, a thread and an HTML message: the body is in an empty-sandbox frame and Load images puts the remote image tags in place (none load under the default image origins)` |
| C15, C17 | `› (browser) an agent claims and replies from the thread page and the reply shows in the thread` |

### Internal (kn-support)

| Rule | Test |
|---|---|
| C1–C4 | `tests/package_shapes.rs::collections_are_the_specs` (the new fields), `tests/contracts.rs::manifest_declares_what_it_uses` (actions, permissions, users field grants, `kn-notify.send` v2), `tests/package_schemas.rs` (flow-tools rows, permissions, template, views) |
| C2 | `threads::tests::inbound_sets_awaiting_reply_from_needs_reply` |
| C6 | `actions::tests::record_must_be_a_thread`, `::caller_is_the_actor_never_a_parameter` |
| C7, C8 | `actions::tests::claim_and_assign_refuse_closed`, `::assignee_must_be_active_internal`, `::claim_is_idempotent` |
| C9 | `actions::tests::status_stamps_once`, `::same_status_writes_nothing` |
| C10 | `actions::tests::error_names_match_flow_tools_rows` |
| C11 | `reply::tests::guards_in_order_write_nothing`, `::dedupe_key_is_the_call_id`, `::a_repeat_resumes_or_answers_the_first_outcome`, `::subject_gets_one_re`, `::references_keep_the_last_20_and_drop_bad_ids`, `::answer_mapping` (every row of step 4), `::thread_stamped_only_when_accepted`, `::never_logs_address_or_body` |
| C12 | `reply_token::tests::mint_then_verify_round_trip`, `::falls_back_without_domain_key_or_room` |
| C16 | `ui/src/mail-body/MailBody.test.tsx`: the `sandbox` attribute is exactly empty; the CSP; no request before Load images; the rewrite touches only `data-kn-remote-src`; the descriptor in the catalog |
| C17 | `tests/view_catalog.rs` (catalog blocks and `kn-support.mail-body` only, every message key exists, every invoked action is declared) |
| C18 | `reply::tests::every_call_has_a_deadline` |

### Internal (kn-dev)

| Rule | Test |
|---|---|
| C13 | `kn_notify::ports::tests::send_v2_members_checked_against_their_grammar`, `::from_address_needs_the_tenant_relay_and_its_domain`, `::auto_submitted_no_sends_no_header`, `::message_id_fixed_at_queue_and_answered`, `::v1_calls_unchanged`; `kn_notify::smtp::tests::reply_headers_written`; kn-protocol `kn-notify.send.v2` vectors |
| C15 | `kn-sdk-web` `view-runtime/module.test.ts` (record from `collection` and `id`, parameters, a fresh `idempotencyKey` each run, error message key, `404` → `VIEW_ADAPTER_UNAVAILABLE`, sources read again on success, inert in preview); kn-shell `src/views/adapters.test.ts` (`module` installed); kn-core `core_authz::views::tests::the_module_adapter_offers_the_direct_actions_read`, `core_views::tests::module_invokes_name_each_module_operation_once` and `authz_it::module_installs::view_actions` (a package view invokes its own direct action in the installing apply; a flow-only action, another module's undeclared action and an uninstalled module refuse the apply; an upgrade checks the new version's list) |
| C17 (view inputs) | `kn-sdk-web` `TextInput.test.tsx`, `ChoiceInput.test.tsx`, `RecordInput.test.tsx` (the label names the control; typing, choosing and picking set the entry); `view-runtime/inputs.test.tsx` (a dialog's `kn.text-input` feeds an `invoke` input, then `setState` clears it and `closeDialog` closes it; a preview edits and invokes nothing; an undeclared or non-string entry is a node-local error; the checker's `VIEW_STATE_UNRESOLVED` and `VIEW_STATE_ASSIGNMENT`); kn-core `core_views::tests::a_view_input_names_a_declared_string_state_entry` and the corpus cases |

Every rule of §2 and every change of §3 has a test above.

## 7. Contracts touched

- kn-protocol: `schemas/ports/kn-notify.send.v2.schema.json` (new, C13); `modules/kn-notify/kn-module.json`
  `provides` version 2; `schemas/ui/view.v1.schema.json`'s `invoke` description for
  `adapter: "module"` (C15). `email-messages`' new attributes (C13) in its OpenAPI.
  `schemas/ui/component.v1.schema.json`'s props-dialect annotation `x-kn-state` and
  `view-corpus.v1.json`'s view-input cases (C17, as built).
- kn-support's own: `kn-module.src.json` and its package (C1–C5, C10, C14, C17), `ui/` (C16).
- No change to the records API, `module-action-calls` or the action call body.

### Security paths

No new kn-dev entry: kn-notify is listed whole. kn-support's `.github/CODEOWNERS` adds
`/crates/kn-support/src/reply.rs` and `/ui/src/mail-body/`, with their reasons in its `CLAUDE.md`;
`reply_token.rs` is already listed.

## 8. Docs to update

- kn-dev: `kn-notify/CLAUDE.md` (send v2), `kn-sdk-web/CLAUDE.md` (the `module` adapter),
  `kn-shell/CLAUDE.md` (`VIEW_ADAPTERS`), `acceptance/tenant-modules/README.md` (the console cases).
- kn-support: `CLAUDE.md`, `README.md` (the grants, `replyFromAddress` and the tenant relay),
  `.claude/docs/console.md` (the actions and the reply path).
- `inventory/features.yaml`: `support.console` → `port`, `target.phase: 6`, `decisionSource:
  reviewed` (this spec's PR); green at slice 11's gate.
- `specs/p6/README.md`: slice 06's Spec column; this status line.
