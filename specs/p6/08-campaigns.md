# P6.08 — kn-campaigns: mass email to the records a filter selects (security)

> **Status:** ✅ Built, 2026-11-24: kn-campaigns v0.1.0 (`kelta-io/kn-campaigns`, beside the test stacks, kn-dev #821); C16 (module quotas, #816) and C14 (`statuses`, #817) in kn-dev. In the Phase 6 gate list since 2026-12-08: the group `campaigns` (spec p6/11 C9), its 26 cases and kn-conformance against kn-campaigns' twin; not gated until that group passes its pair. **v0.1.0 cannot be installed** (found by the group's first local run, spec p6/11 §10): its package gives `kn_campaigns_recipients.send` the `inverseName` `recipients`, which `kn_campaigns_sends` already has as a count field (C3), so core refuses the install (`'recipients' is already a field or relationship of 'kn_campaigns_sends'`). C4 names no inverse and nothing reads one. **v0.1.1** (2026-12-08, kn-campaigns #2) drops it and checks core's inverse name rule on its package (`package_shapes::inverse_names_do_not_collide`); the group's target file, its test stacks' default build ref and its conformance outcomes (run 48100376536, unchanged from v0.1.0's) moved to v0.1.1, and the Phase 6 pin must name `v0.1.1`. Drafted 2026-11-23. Craig un-parked slices 08 and 09 on
> 2026-11-23 ("do 8 and 9", `README.md` → Status), so campaigns are built although no tenant due to
> move sends one. **Security slice:** the module holds `VIEW_ALL_DATA` and mails what it reads
> (C1, C4), and the slice adds module quotas to kn-core's module host (C16) and a status read to
> kn-notify's port (C14). The reviewer bot reviews this spec on its PR before Craig does. He decided
> §5's three questions on 2026-11-23 ("Yes, as recommended"): the operator's daily quota (C16),
> `KN_CAMPAIGNS__SEND` for the System Administrator only (C5), and kn-notify's `statuses` (C14).
> **Security paths:** kn-core's module host (C16: the manifest's `quotas[]`, the derived quota
> definitions, the consume route), kn-sdk-rust's `kn-module` (C16's client) and kn-notify (C14,
> listed whole). In kn-campaigns, its own
> CODEOWNERS lists the send path, the recipient resolver, the test send and the quota client (C24).
> Every code PR of this slice waits for Craig's review (CLAUDE.md rule 10).
> **Repos:** kn-campaigns (new, `kelta-io/kn-campaigns`), kn-core, kn-notify, kn-protocol, kn-sdk-rust
> (`kn-module`'s quota client, C16), kn-dev (`compose/modules.yaml`, the Phase 6 test overlay,
> `acceptance/tenant-modules/kn-campaigns/`, inventory) · **Extractor session:** the p6/08
> extractor session, 2026-11-23 · **Implementer session:** a later session, not this one.
> **Reference:** `kelta-io/kelta` at `59f778dc9ad44e75049b04952a10b3c9cac960ae`. Trust the code at
> that SHA over any doc. It shows the jobs, not the shapes: Java compatibility is dropped (Craig,
> 2026-11-02). Kelta Next read at kn-dev `da74ac49`.

Reference paths are relative to `kelta-worker/src/main/java/io/kelta/worker/`:

- `CAC` = `controller/CampaignAdminController.java`, `CTC` = `controller/CampaignTrackingController.java`
- `CRS` = `service/campaign/CampaignRunnerService.java`, `MFR` = `service/campaign/MergeFieldRenderer.java`,
  `TTS` = `service/campaign/TrackingTokenService.java`
- `CR` = `repository/CampaignRepository.java`, `CRR` = `repository/CampaignRecipientRepository.java`,
  `ESR` = `repository/EmailSuppressionRepository.java`
- `CPC` = `config/CampaignPollerConfig.java`, `TTQ` = `service/TenantTierQuotas.java`,
  `DES` = `service/email/DefaultEmailService.java`
- `V152` = `kelta-worker/src/main/resources/db/migration-archive/V152__add_email_campaigns.sql`
- `UI` = `kelta-ui/app/src/pages/CampaignsPage/CampaignsPage.tsx`

"Spec p4/NN", "p5/NN" and "p6/NN" are earlier slices, and their terms are used as defined there:
package, install, consent, principal, `writableBy: module`, direct action, port call, module
setting, module job, quota, `period` counter, bulk (non-transactional) mail. The Phase 6 README's
design calls 2, 4, 6, 7, 8 and 9 apply.

## 1. Scope

Inventory rows: `campaigns.campaigns`, `campaigns.suppressions`.

The tracking row stays `later` (§4).

A tenant's admin mails the people in a collection: the contacts of a region, the members of a plan,
everyone who signed up last month. They write the mail once as a message template, pick the
collection, the field that holds the address and a filter, send a test to themselves, then send
now or at a set time. The send runs under a daily cap, at a steady rate, and can be cancelled
while it runs. Afterwards the admin reads how many were sent, failed, suppressed, unsubscribed or
bounced, and who.

This slice builds **kn-campaigns**, a new out-of-tree repo, as a registered tenant-tier module on
`kn-module` (spec p4/10), the way kn-alerting and kn-support are built (specs p6/01, p6/05):

- three package collections: campaigns (tenant-edited), sends and recipients (`writableBy: module`)
  (C2–C4);
- four direct actions: `send`, `test-send`, `cancel`, and `refresh` (C6–C9);
- one module job, `kn-campaigns.run`, with a seeded per-minute schedule: it starts due sends,
  resolves recipients, sends batches through `kn-notify.send`, and reads back delivery states and
  feedback (C10–C15);
- the seeded pages and the menu (C18), the suppression page included, which is kn-notify's
  `email-suppressions` list (spec p5/13 C1), linked, not rebuilt;
- in kn-dev: **module quotas** in kn-core's module host (C16), so the module's
  `emails-per-day` quota is a platform quota per tier, and a **`statuses` operation** on
  `kn-notify.send` (version 3, C14), so the module reads the delivery state of the mail it sent and
  no other.

Every mail goes through `notify.send` as bulk mail (README design call 6), so kn-notify's
suppression check, one-click `List-Unsubscribe` and bounce and complaint feedback apply (spec
p5/13). kn-campaigns keeps no suppression list, unsubscribe link or tracking token of its own.

**Gate suites:** this slice moves none. Its black-box cases are
`acceptance/tenant-modules/kn-campaigns/campaigns.spec.ts` (`forSlice('p6/08')`), written with this
spec; they skip without kn-campaigns beside the stack (`KN_CAMPAIGNS_URL`).
`acceptance/gate/p6.yaml` runs them as the group `campaigns` (spec p6/11 C9, 2026-12-08), with
kn-conformance against kn-campaigns' twin. Their first run on a stack corrected two cases, neither
a rule: `filter-shape` is a validation rule, so its refusal is `422 VALIDATION_RULE_FAILED` (spec
p2/26 R2); the unknown-variable case declares `firstName` too, which its template's subject uses
(kn-notify refuses an undeclared variable, spec p2/07 C4).

### Production usage (README, prod aggregates)

| Fact | Count |
|---|---|
| Campaign rows | 125 in 2 tenants (campaigns and recipients together); 6 requests in 30 days |
| The three tenants due to move | 1 draft campaign, never sent (`README.md` → Decisions, Q1) |
| Tracking (`/api/track/open`, `/click`, `/unsubscribe`) | 0 requests in 30 days |
| Suppression list | 1 tenant, 3 rows (`notify.suppression-unsubscribe`) |

The job is real but nearly unused: no moving tenant has sent a campaign. The spec therefore keeps
every job the reference does and fixes its bugs, and spends no design on scale beyond the defaults
of the platform's existing caps (C17).

### Terms

| Term | Meaning |
|---|---|
| campaign | A `kn_campaigns_campaigns` record: what to send (a template) and to whom (a collection, an address field, a filter). Editable at any time. |
| send | A `kn_campaigns_sends` record: one run of a campaign, with a copy of the campaign's settings taken when it starts (C3). A campaign may be sent many times, one send at a time. |
| recipient | A `kn_campaigns_recipients` record: one address of one send, its source record and its delivery state. |
| active send | A send whose `status` is `scheduled`, `resolving` or `sending`. |
| resolve | Reading the records the filter selects, page by page, into recipients (C11). |
| batch | Up to `send.batch-size` pending recipients the job claims and mails together (C12). |
| UTC day | The quota's period: midnight to midnight UTC (spec p2/06 → Usage). |

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | A campaign names a target collection, the field holding each record's address, an optional filter (AND-combined conditions on fields) and the content to send. | `V152:24-55`; `CRS:56-62`, `:260-287` |
| R2 | A send mails each selected record whose address field holds a valid address, once per distinct address (case-insensitive here; the reference was case-sensitive). Records without a valid address are skipped and counted. | `CRS:151-155`; `CRR:27-33` |
| R3 | Record fields fill the mail's placeholders. | `CRS:196-198`; `MFR:13-38` |
| R4 | A test send mails one address the admin gives, with the campaign's content, without starting a send. | `CAC:215-230` |
| R5 | A campaign is sent now, or scheduled for a later time. A scheduled send starts on its own when its time comes. | `CAC:141-171`; `CR:107-122` |
| R6 | A send that has not finished can be cancelled; cancelled recipients are not mailed. | `CR:97-100` |
| R7 | A tenant sends at most its daily cap of campaign mail per day, a limit set per tier by the operator (FREE 500, PROFESSIONAL 50,000, ENTERPRISE 500,000, UNLIMITED none). | `TTQ:45`, `:75`, `:93`, `:111`, `:129`; `CRR:110-113` |
| R8 | Sends are paced: at most a set number of mails per second. | `CRS:137`, `:297-306` (default 20/s) |
| R9 | An address on the tenant's suppression list is not mailed, and is recorded as suppressed. | `CRS:157-176`; `ESR:25-30` |
| R10 | Every campaign mail lets its recipient unsubscribe, and the unsubscribe joins the tenant's one suppression list. | `CTC:107-112` (footer link; there was no header, §3 C13) |
| R11 | An admin reads a send's state and counts (recipients, sent, failed, suppressed, unsubscribed) and the per-recipient list. | `CAC:186-201`; `CRR` |
| R12 | An admin reads, adds and removes suppression list entries. | `CAC:244-257`; `UI:530-610` |
| R13 | Only holders of one campaign permission compose, send and cancel campaigns; the System Administrator holds it. | `CAC:270-281`; `TenantProvisioningHook.java:67`, `:207` |
| R14 | One tenant's campaigns, sends, recipients and quota never reach another tenant. | `V152:61-68` (RLS) |

## 3. Deliberate changes

### The module

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **Identity and manifest.** Module id `kn-campaigns`, `tier: tenant`, runtime `http`, on `kn-module` (spec p4/10). The platform operator registers its version; a tenant admin installs it with consent (spec p4/03). One deployment serves every install. The first install sends `allowDestructive: true` (`writableBy` collections, as kn-billing's).<br><br>**Manifest:**<br>- `permissions.system`: `[VIEW_ALL_DATA]` (C4: the module reads the target collection, which the tenant chooses after install);<br>- `permissions.objects`: `read`, `edit` on `kn_campaigns_campaigns`; `read`, `create`, `edit`, `delete` on `kn_campaigns_sends` and `kn_campaigns_recipients`; `read` on `collections`, `fields`, `message-templates` and `email-suppressions`;<br>- `actions`: C6–C9, each `direct`, permission `KN_CAMPAIGNS__SEND`;<br>- `jobs`: `run` (C10);<br>- `requires`: `{port: "kn-notify.send", version: 3}` (C14);<br>- `quotas`: `[{key: "emails-per-day", period: "day", default: 50000, …}]` (C16);<br>- `egress`: none. The module calls only the platform. | yes (consent) | README design calls 1, 2. Consent names everything the module uses, `VIEW_ALL_DATA` included, so the admin sees that the module reads every data record before installing it |
| C2 | **`kn_campaigns_campaigns`**, tenant-edited, `kind: data`.<br><br>**Fields:**<br>- `name`: `STRING`, required, max 200;<br>- `description`: `TEXT`;<br>- `collection`: `STRING`, required, max 63, `^[a-z][a-z0-9_]*$`, the target collection's name;<br>- `emailField`: `STRING`, required, max 63, `^[a-zA-Z][a-zA-Z0-9_]*$`, the field of that collection holding the address;<br>- `filter`: `JSON`, default `[]`: 0–20 conditions `{field, op, value}`, `op` one of spec p1/08 R13's operators, `value` a string, number, boolean or (for `in`) an array of at most 200 of them;<br>- `templateKey`: `STRING`, required, max 100, spec p2/07's key grammar: the `message-templates` key to send;<br>- `localeField`: `STRING`, max 63: a field holding the recipient's language tag;<br>- `fromName`: `STRING`, max 100; `fromAddress`: `EMAIL`, max 254; `replyTo`: `EMAIL`, max 254 (C13).<br><br>A packaged validation rule (spec p6/01 C9) `filter-shape` refuses a `filter` that is not an array of such objects (`errorField: filter`, message `module.kn-campaigns.error.filter-shape`). Whether the collection, the fields and the template exist is checked by `send` and `test-send` (C6, C7), not on save: an admin may write the campaign before the collection. | yes | R1, R3, R13. The campaign is configuration the admin edits on its record page; the platform's grants, validation and audit apply. It has no status: a send carries the state, so editing a campaign never races a running send, and a campaign can be sent again next month. The reference's `list_view_id`, `from_name` and `from_address` were stored and never used (§4); the from fields work here |
| C3 | **`kn_campaigns_sends`**, `writableBy: module`.<br><br>**Fields:**<br>- `campaign`: master to `kn_campaigns_campaigns` (deleting a campaign deletes its sends and recipients; a running send stops at its next batch, C12);<br>- `status`: `PICKLIST` `scheduled` \| `resolving` \| `sending` \| `sent` \| `cancelled` \| `failed`, required;<br>- `activeKey`: `STRING`, max 36: the campaign's id while the send is active, empty once it is final;<br>- `scheduledAt`, `startedAt`, `resolvedAt`, `completedAt`, `cancelledAt`: `DATETIME`;<br>- `requestedBy`, `cancelledBy`: `STRING`, max 36 (user ids from the call's `caller.sub`);<br>- the copy taken at start (C11): `collection`, `emailField`, `filter`, `templateKey`, `localeField`, `fromName`, `fromAddress`, `replyTo` (the campaign's types);<br>- `resolvePage`: `INTEGER`, default 0;<br>- `waitUntil`: `DATETIME`; `waitReason`: `PICKLIST` `daily-quota` \| `send-limit` \| `unavailable`;<br>- `reason`: `STRING`, max 64: a code of C19 when `failed`;<br>- counts, `INTEGER`, default 0: `matched`, `noAddress`, `duplicates`, `recipients`, `queued`, `sent`, `failed`, `suppressed`, `cancelled`, `unsubscribed`, `bounced`, `complained`;<br>- `feedbackCheckedAt`: `DATETIME` (C15).<br><br>`uniqueConstraints: [{fields: [activeKey]}]`: an empty `activeKey` does not collide, so a campaign has at most one active send. | yes (admins read it) | R5, R6, R11. One unique field decides "one active send per campaign" in one write, so two clicks on Send cannot start two sends. The copy keeps a send's history true after the campaign is edited |
| C4 | **`kn_campaigns_recipients`**, `writableBy: module`.<br><br>**Fields:**<br>- `send`: master to `kn_campaigns_sends`;<br>- `record`: `STRING`, required, max 36: the source record's id;<br>- `address`: `EMAIL`, required, max 254, lower case;<br>- `status`: `PICKLIST` `pending` \| `queued` \| `sent` \| `failed` \| `suppressed` \| `cancelled`, required, default `pending`;<br>- `reason`: `STRING`, max 64 (C19);<br>- `attempts`: `INTEGER`, default 0; `nextAttemptAt`, `claimedUntil`: `DATETIME`;<br>- `quotaDay`: `DATE`: the UTC day whose quota this recipient consumed (C12);<br>- `emailMessage`: `STRING`, max 36: the `email-messages` id kn-notify answered;<br>- `queuedAt`, `sentAt`: `DATETIME`;<br>- `feedback`: `PICKLIST` `unsubscribed` \| `bounced` \| `complained`; `feedbackAt`: `DATETIME`.<br><br>`uniqueConstraints: [{fields: [send, address]}, {fields: [send, record]}]`. | yes (admins read it) | R2, R9, R11. The unique pairs make the resolve idempotent and dedupe addresses in one write each. Holding addresses here is why the collection is admin-read only (C5) |
| C5 | **Permissions.** `records/permissions.json`: `KN_CAMPAIGNS__SEND` ("Send email campaigns to any record of any collection"), `setupGrade: false` (kn-core refuses a package grant of a setup-grade permission), `delegationGrantable: false`. `records/profile-system-permissions.json` grants it to the System Administrator profile only. A package cannot grant object permissions either, so the System Administrator reads the three collections through `VIEW_ALL_DATA`. kn-campaigns' `README.md` says what the permission means: its holder chooses any collection and field and mails their values to any address (a test send included), so it is granted only to someone the tenant would give `VIEW_ALL_DATA` (§5 Q2). | yes | R13. Core checks the permission on every action (spec p5/16 C4). The module reads with `VIEW_ALL_DATA` (C1), so the permission is the boundary, and it says so |

### The actions

Each is a direct action (spec p5/16 C1–C5), called as `POST /api/module-action-calls` with the
`record` relationship. Core checks `KN_CAMPAIGNS__SEND` and the caller's read of the record
before the module runs (spec p5/16 C4). The module acts as its principal. The call's `caller.sub`
is the acting user, never a parameter.

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C6 | **`send`** on a campaign: parameters `{at?}` (RFC 3339, optional; the input schema is closed). In order, each failure answering its error with nothing written:<br>1. `at`, when given, is after now and at most `send.max-schedule-days` (C17) ahead, else `Campaigns.ScheduleInvalid`.<br>2. **The checks of C11 step 1** against the campaign as it is now (collection, fields, template, filter, one record read), each its error.<br>3. **Create the send**: `campaign`, `status` `scheduled` with `scheduledAt` = `at` (or now when absent), `activeKey` = the campaign id, `requestedBy`. A unique violation on `activeKey` is `Campaigns.SendActive` (`cause` the active send's id).<br><br>Output `{send: <id>, status: "scheduled", scheduledAt}`. A send without `at` starts at the job's next run, within a minute. The idempotency key of the call (spec p5/16 C4) makes a repeated click one send. | yes | R5. "Now" is "scheduled for now": one start path, one state machine. The reference's status was writable on create, so a client could skip the cap check (`CR:45`); here only the module writes a send |
| C7 | **`test-send`** on a campaign: parameters `{to}` (one addr-spec, at most 254). In order: C11 step 1's checks; the **first record** the filter selects (`sort=id`, `page[size]=1`), else `Campaigns.NoRecipient`; one consume of the quota (C16), refused as `Campaigns.QuotaExceeded` (`cause` the seconds to the next UTC day); one `kn-notify.send` call as C13 builds it, with `to` the given address and the variables and locale of that record, `idempotencyKey` the call's `callId`. Answers: `QUEUED`/`SENDING`/`SENT` → output `{message: <email-messages id>, record: <record id>}`; `SUPPRESSED` → `Campaigns.Suppressed`; C13's errors as there. Nothing is written in the module's collections. | yes | R4. The test shows the real mail: the reference filled only `email` and left every other placeholder raw (`CAC:215-230`). It counts toward the cap and goes through the suppression check like any campaign mail, so a test cannot be used to pass either |
| C8 | **`cancel`** on a send: parameters `{}`. A send that is not active answers `Campaigns.NotActive`. Else `status` `cancelled`, `cancelledAt` now, `cancelledBy` the caller, `activeKey` cleared, written with `If-Match` (spec p6/02 C21); losing the race to the job re-reads and decides again (the job may have finished it). Output `{send, status}`. The job marks the remaining `pending` recipients `cancelled` (C12). | yes | R6. A sending send can be cancelled, which the reference refused (`CR:97-100`). At most one batch already claimed may still go out (C12) |
| C9 | **`refresh`** on a send: parameters `{}`. Runs C14 and C15 for this send now, within the action's deadline, then writes its counts and, with no recipient `pending`, finishes it (C12 step 7). Output the counts. | yes | R11: an admin reading results does not wait for the next run |

### The job

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **The job `kn-campaigns.run`** (`records/job-types.json`): `owner: module:kn-campaigns`, `runsAs: system`, `scopes: ["tenant"]`, `parametersSchema` `{}` (closed), `outputSchema` `{started, resolved, queued, suppressed, failed, cancelled, reconciled, feedback}` (integers), `timeoutSeconds: 120`, `retry` none (the next minute is the retry). Manifest `jobs[]` entry `runtime: http`, `timeoutMs: 120000`. **The schedule** (`records/scheduled-jobs.json`, spec p4/04 C16): `kn-campaigns-run`, cron `* * * * *`, `UTC`, `overlap: skip`, active. A run does, in order, until 80% of its deadline has passed and never starting a page or batch it cannot finish: (1) start due sends (C11 step 1); (2) resolve (C11); (3) send (C12); (4) read delivery states (C14); (5) read feedback (C15); (6) finish sends (C12 step 7). Its output is the counts. | yes (job runs are `job-runs` rows) | README design call 7. One job, one schedule, one writer of sends and recipients at a time per tenant (`overlap: skip`), so a send's counts have one writer. A crash loses nothing: every step's state is in the records, and the next run continues |
| C11 | **Start and resolve.** **Start:** a send `scheduled` with `scheduledAt` not after now. The module reads its campaign and checks, in order, each failure making the send `failed` with the code, `activeKey` cleared: the campaign is gone → the send was deleted with it, nothing to do; the collection exists and is a data collection the principal reads (`GET /api/collections?filter[name][eq]=`) else `collection-invalid`; `emailField` (and `localeField`, when set) is a field of it (`GET /api/fields`) else `field-invalid`; the template key has at least one variant, else `template-missing`; every variant is `transactional: false` (spec p5/13 C2), else `template-transactional`; every variable a variant declares is a field of the collection, else `template-variable-unknown`; one read of the filter (`page[size]=1`) answers `200`, else `filter-invalid` (a `400` from core: an unknown field or operator, a bad value). Then the copy (C3) is written, `startedAt` now, `status` `resolving`.<br><br>**Resolve:** pages of `GET /api/{collection}?filter[…]&sort=id&page[number]=n&page[size]=s&fields[{collection}]=<emailField>`, with `s` the least of `resolve.page-size` (C17) and core's `query.page-size.max-http`, kept on the send as `resolvePageSize` so a resumed resolve pages the same way, from `resolvePage` + 1, at most `resolve.max-pages-per-run` pages a run. Per record: the address is the field's value, trimmed and lower-cased; one that is not a string of 3–254 characters with one `@`, no white space or control character, and a dot in its domain counts in `noAddress`; else a recipient is created (`pending`). A unique violation on `(send, record)` is this run's own earlier work (skipped); on `(send, address)` it counts in `duplicates`. Each page ends with one `PATCH` of the send (`resolvePage`, `matched`, `noAddress`, `duplicates`, `recipients`). When `recipients` would pass `send.max-recipients` (C17), the send is `failed` (`too-many-recipients`), `activeKey` cleared, and its recipients `cancelled`, before any mail. A page with no `links.next` ends the resolve (core may shrink a page below `s` without saying so, so a short page does not): `resolvedAt` now, `status` `sending`. | yes | R1, R2. A filter that fails never mails the whole collection, as the reference's did (`CRS:283-285`). Pages sort by `id` (the reference did not sort, `CRS:141-183`); records created during the resolve have later UUIDv7 ids and land on later pages. Core's keyset filter cannot be used (spec p1/08 R14a refuses ordering operators on `id`), so a record deleted while resolving can shift one record past a page boundary; §4 records the residual. A collection the admin sees but the principal does not (a system collection) fails the check: `VIEW_ALL_DATA` covers data collections only (spec p2/04 C7). Only the fields the mail needs are read |
| C12 | **Send.** For each `sending` send whose `waitUntil` is empty or past, oldest `startedAt` first:<br>1. **Re-read the send.** Not `sending` any more (cancelled, deleted) → stop; a `cancelled` send's `pending` recipients become `cancelled`, `send.batch-size` at a time.<br>2. **Claim a batch**: `pending` recipients with `nextAttemptAt` empty or past and `claimedUntil` empty or past, oldest first, `send.batch-size` at a time; each `PATCH`ed with `If-Match` to `claimedUntil` now + `send.claim-seconds` and `attempts` + 1. A `409` skips that recipient.<br>3. **Suppression first**: one read of `email-suppressions` with `filter[address][in]=` the batch's addresses. A listed address becomes `suppressed` (`reason` the entry's reason, lower case), unsent and uncounted against the quota. kn-notify still checks at send (spec p5/13 C3): this read only saves the quota and the hourly cap.<br>4. **The quota**: recipients whose `quotaDay` is not today are counted, and one consume (C16) asks for that many. On `409 QUOTA_EXCEEDED`, a consume of `meta.limit − meta.used` (if above 0) takes what is left; the recipients it does not cover are released (`claimedUntil` cleared, `attempts` − 1) and the send gets `waitUntil` the next UTC midnight, `waitReason` `daily-quota`. Covered recipients get `quotaDay` today.<br>5. **Mail** each covered recipient (C13), paced to at most `send.per-second` calls a second for the install.<br>6. **Record** each outcome in one `PATCH` (C13's mapping), `claimedUntil` cleared.<br>7. **Count and finish**: after each batch the send's counts are written from what changed. A send with no `pending` recipient left and none claimed becomes `sent`, `completedAt` now, `activeKey` cleared.<br><br>A transient outcome keeps the recipient `pending` with `nextAttemptAt` from `send.backoff-seconds` by attempt; after `send.max-attempts` it is `failed` with the last reason. A crash leaves recipients claimed; the claim expires and the next run takes them again, and the idempotency key (C13) makes that repeat one mail. | yes | R6–R9. Over the cap, the reference marked the rest `SKIPPED` and ended the send `SENT` with no way to finish it (`CRS:136`, `:157-176`); here the send waits for the next day and continues, and the admin may cancel it. Re-reading the send before each batch is how cancel stops a running send. The cap is consumed before mail goes, per recipient and day, so a retried recipient is not counted twice in one day |
| C13 | **The mail is `kn-notify.send`.** Through the broker as the principal: `port: kn-notify.send`, `version: 3`, `op: send`, `idempotencyKey` the recipient's id (a test send: the call's `callId`), `timeoutMs` the least of 10000 and the run's time left, and `input`:<br>- `to`: the address;<br>- `templateKey`: the copy's;<br>- `locale`: the record's `localeField` value when it matches spec p2/07's tag grammar, else absent (kn-notify then picks the tenant's default);<br>- `variables`: for each variable any variant of the template declares, the record's field of that name, omitted when the field is empty;<br>- `record`: `{type: <collection>, id: <record id>}`, so the mail shows on the record's timeline (spec p2/30);<br>- `fromName`, `fromAddress`, `replyTo`: the copy's, when set.<br><br>**The answer**, per recipient: `output` with `QUEUED`, `SENDING` or `SENT` → `queued` (`SENT` → `sent`), `emailMessage` the output's `id`, `queuedAt` now; `SUPPRESSED` → `suppressed` (`reason` `suppressed`); error `Notify.UnknownTemplate` → `failed`, `template-missing`, and the send `failed` with the same code, its remaining recipients `cancelled`; `Notify.Invalid` → `failed`, `invalid` (`cause` code kept, never a value); `Notify.LimitExceeded` → the recipient released (as C12 step 4) and the send `waitUntil` now + `cause` seconds, `waitReason` `send-limit`; `429`, `503`, `504` from the broker → transient, `unavailable`. Two `unavailable` batches in a row set `waitUntil` now + 60 s, `waitReason` `unavailable`. | yes | R3, R9, R10 and README design call 6. kn-notify renders with HTML escaping and refuses an undeclared or missing variable (spec p2/07 C4): the reference injected values raw and left `${missing}` in sent mail (`MFR:13-38`). A required variable whose field is empty fails that recipient, `invalid`, rather than sending a broken mail. Bulk templates get one-click `List-Unsubscribe` (spec p5/13 C6), which the reference never sent on campaign mail (`DES:108-117`). The from fields reach the mail (the reference's were dead); kn-notify allows `fromAddress` only on the tenant's own relay (spec p6/06 C13) |
| C14 | **Delivery states: `kn-notify.send` version 3** (kn-protocol `schemas/ports/kn-notify.send.v3.schema.json`; kn-notify's manifest `provides` `{port: "kn-notify.send", version: 3}`, serving versions 1 and 2 unchanged, spec p4/07 C1). Version 3 is version 2 plus one operation, **`statuses`**: input `{ids}` (1–200 distinct UUIDs), output `{messages: [{id, status, error}]}` with `status` one of the log's (`QUEUED`, `SENDING`, `SENT`, `FAILED`, `SUPPRESSED`) and `error` the log's `last_error` code (spec p2/07, a code, never text) or `null`. kn-notify answers only messages of the call's tenant whose `source` is `module` and whose `module` is the calling module (spec p4/07 C22); any other id is absent from the output, so a module learns nothing about another sender's mail. One indexed read; no cap is consumed. **In the job**, step (4): recipients `queued` with `queuedAt` more than 60 s ago, oldest first, 200 per call, at most `reconcile.max-per-run` a run: `SENT` → `sent` with `sentAt`; `FAILED` → `failed` with `reason` the error code, or `delivery-failed` when there is none; `SUPPRESSED` → `suppressed`; absent → `failed`, `message-missing`. | yes | R11. "Sent" in the reference meant "handed to the mail service" (`CRS:190-211`); an SMTP failure showed only in the email log. A module-scoped read is narrower than granting the module `VIEW_EMAIL_LOG`, which would show it every mail of the tenant, password resets included (§5 Q3) |
| C15 | **Feedback.** Step (5), for each send that is `sent` or `sending` and whose `startedAt` is within `stats.feedback-days` (C17): read `email-suppressions` created after the send's `feedbackCheckedAt` (or its `startedAt`), oldest first, up to `reconcile.max-per-run` rows. An `UNSUBSCRIBE` entry whose `message` is a recipient's `emailMessage` marks that recipient `feedback: unsubscribed`; a `BOUNCE` or `COMPLAINT` entry marks the send's recipient of that address whose `sentAt` (or, before delivery is read, `queuedAt`) is before the entry's `createdAt`, `bounced` or `complained`. A recipient's `feedback` is set once (the first wins). Then `feedbackCheckedAt` is the newest entry's `createdAt`, and the counts are written. | yes | R10, R11. kn-notify writes every unsubscribe, bounce and complaint (spec p5/13 C5, C9, C19), so the module reads them and keeps none of its own. An unsubscribe names the message it came from, so its match is exact; a bounce or complaint names an address, so it is matched to the send that mailed it before the entry |
| C16 | **Module quotas** (kn-core's module host; kn-protocol `manifest.v2`, `openapi/core/module-quota-consumptions.yaml`; amends spec p4/01 C8 and spec p2/06 → Not ported "Module quotas").<br><br>- **Declared in the manifest**, not in platform content (a tenant package holds none, spec p4/01 C8): `quotas[]`, 0–10 entries, closed: `key` (`^[a-z][a-z0-9-]{0,56}$`, unique: the derived setting key stays within a definition key's 128 characters, and the key must pass the setting key checks, so a key ending in a unit word such as `retry-timeout` is `422 INVALID_MANIFEST` at `/quotas/<n>/key` when the version is registered), `period` (`day` or `month`), `default` (integer ≥ 0, or `null` for no limit), `title` (≤ 100), `description` (≤ 500). A version that does not come through the operator's registration (a tenant admin's fetch, spec p4/01, or the distribution seed) and declares any is `422 INVALID_MANIFEST` at `/quotas` (`meta.constraint` `"quotasNeedRegistry"`, kn-protocol `errors.yaml`): only the operator may add a platform limit. `kn-module-pack` cannot know where a version goes and leaves this rule to the registration.<br>- **Derived definitions.** Registering a version (spec p4/01 C16's registry path, a `PlatformTx`) upserts, per entry, the platform setting definition `<moduleId>.quota.<key>` (`kn-campaigns.quota.emails-per-day`): owner `module:<moduleId>`, category `quota`, `quota` `{counter: period, period: <period>}` (spec p2/06's quota member), schema `{"type": ["integer", "null"], "minimum": 0}`, default the entry's, `allowedScopes` platform, tier, tenant, `protected: true`, `exposure: admin`, with its `ConfigChanged` through core's outbox (rule 3); an upsert that changes nothing emits nothing. A key already defined by another owner is `409 CONFLICT` (`meta.setting`) and registers nothing. The install plan's consent lists each quota (`consent.quotas[]`: `key`, `setting`, `period`, `title`, `default`; the declared default, not the tier's value). A definition is never deleted while a registered version declares it; a withdrawn module's stays, unused. The operator sets tier values as for any quota (spec p2/06 → Seed content).<br>- **Consumed by the principal**: `POST /{slug}/api/module-quota-consumptions` (JSON:API, `crates/core-modules/src/quotas.rs`, edge route `core.module-quota-consumptions`, rule 7). Attributes `quota` (the entry's `key`) and `amount` (1–100000). Checks, in order: the caller is the `SERVICE` principal of an `active` install, else `403 FORBIDDEN`; the body (`400`); its installed version declares `quota`, else `404 NOT_FOUND`; then `QuotaMeter::consume` (spec p2/06) in the tenant's `TenantTx`. Answer `201` (not stored, `Cache-Control: no-store`) `{quota, amount, used, limit, periodStart, periodEnd}`; over the limit, `409 QUOTA_EXCEEDED` with `meta.quota`, `meta.limit`, `meta.used`, `meta.kind: tenant` (spec p2/06 C6), nothing consumed; before this process's quota catalog holds the definition, `503 SERVICE_UNAVAILABLE` with `Retry-After: 1`. Usage shows as any quota's `meta.usage` on the settings read (spec p2/06 → Reads with usage).<br>- **kn-sdk-rust**: `kn-module`'s client gains `consume_quota(key, amount)` (`QuotaUsage`; `QuotaRefusal::of` reads a `409`'s `limit` and `used`), and the `testing` stand-in's `set_quota`, `quota_used`. | yes | R7; README design call 8 (`campaignEmailsPerDay`); spec p2/06 promised module quotas "in the module's own namespace" with a consume route for Phase 4–6. A daily cap the tenant's admin could raise is no cap (§5 Q1). Declaring in the manifest keeps tenant packages free of platform content, and limiting it to registry versions keeps the platform's limits the operator's |
| C17 | **Settings** (`module-settings.json`, spec p4/04 C19; per install; each with its range):<br>- `send.per-second` (1–10, default 5);<br>- `send.batch-size` (1–200, default 50);<br>- `send.claim-seconds` (30–600, default 120);<br>- `send.backoff-seconds` (1–10 integers of 1–86400, default `[60, 300, 1800, 7200]`); `send.max-attempts` (1–10, default 5);<br>- `send.max-recipients` (1–1000000, default 100000);<br>- `send.max-schedule-days` (1–366, default 90);<br>- `resolve.page-size` (10–1000, default 500); `resolve.max-pages-per-run` (1–100, default 20);<br>- `reconcile.max-per-run` (1–5000, default 1000);<br>- `stats.feedback-days` (1–90, default 14).<br><br>The defaults stay inside the platform's caps: 5 calls a second is 300 a minute, under `modules.ports.max-calls-per-minute` (600, spec p4/07 C13), and kn-notify's `notify.modules.max-sends-per-hour` (1000 per tenant by default) is met as `Notify.LimitExceeded` and waited out (C13). A tenant that sends large campaigns needs the operator to raise that cap; kn-campaigns' `README.md` says so. | yes (admins) | R8; rule 1. The reference slept on the poller thread at 20 a second (`CRS:297-306`); here the rate is a setting bounded by the platform's own port and mail caps, and a run's work is bounded by its deadline |

### Pages, errors and the rest

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C18 | **The pages**, seeded views of area `setup`, each route needing `VIEW_SETUP` (`ui-routes` `permission`; a setup route lists only setup-grade permissions, so the actions' own `KN_CAMPAIGNS__SEND` check is the boundary), with a setup-hub entry **Campaigns** under `extensions`:<br>- **`kn-campaigns.campaigns`** (`/m/kn-campaigns/campaigns`): `kn.page-header` with **New campaign**, and a `kn.record-list` of campaigns (`name`, `collection`, `templateKey`, `updatedAt`), row detail `kn-campaigns.campaign`.<br>- **`kn-campaigns.campaign`** (`/m/kn-campaigns/campaigns/:id`): `kn.record-detail` of the campaign (editable fields of C2); buttons **Send now**, **Schedule** (a dialog with a `kn.text-input` for the time: the catalog has no date-time block) and **Send test** (a dialog with an address input), each a `kn.button` invoking its action through the view runtime's `module` adapter (spec p6/06 C15); a `kn.record-list` of its sends filtered to the campaign, newest first (`status`, `scheduledAt`, `startedAt`, `completedAt`, `recipients`, `sent`, `failed`), row detail `kn-campaigns.send`.<br>- **`kn-campaigns.send`** (`/m/kn-campaigns/sends/:id`): `kn.record-detail` of the send (status, times, `waitReason`, `waitUntil`, `reason`, every count); buttons **Cancel** (always shown; a finished send answers `NotActive`) and **Refresh**; a `kn.record-list` of its recipients filtered to the send (`address`, `status`, `reason`, `feedback`, `queuedAt`, `sentAt`) with a status filter.<br>- **Suppressions**: a button on the campaigns page to core's generated `email-suppressions` list (`core.email-suppressions`, spec p5/13 C1); no page of its own.<br><br>Every action error has a `ui-messages` row `module.kn-campaigns.errors.<name>`. | yes | README design calls 4, 9; memory "admin UI is metadata": every page is a view the tenant can change in the builder, and no custom component is needed. Suppression admin is kn-notify's list (README → Cut or merged) |
| C19 | **Codes.** Action errors (each listed in its `flow-tools` row, spec p5/16 C5): `Campaigns.Invalid` (a call without a record of the right collection), `Campaigns.ScheduleInvalid`, `Campaigns.SendActive`, `Campaigns.NotActive`, `Campaigns.CollectionInvalid`, `Campaigns.FieldInvalid`, `Campaigns.TemplateMissing`, `Campaigns.TemplateTransactional`, `Campaigns.TemplateVariableUnknown` (`cause` the variable name), `Campaigns.FilterInvalid` (`cause` core's error code and pointer), `Campaigns.NoRecipient`, `Campaigns.Suppressed`, `Campaigns.QuotaExceeded`, `Campaigns.SendLimited` (`cause` seconds), `Campaigns.SendRefused` (`Notify.Invalid`; `cause` the code), `Campaigns.Unavailable` (a platform or port call failed or timed out; nothing was sent, a repeat is safe). A send's or recipient's `reason` is one of: `collection-invalid`, `field-invalid`, `template-missing`, `template-transactional`, `template-variable-unknown`, `filter-invalid`, `too-many-recipients`, `invalid`, `unavailable`, `limit-exceeded`, `message-missing`, `suppressed`, the lower-cased suppression reasons, or kn-notify's `last_error` code. Logs and metrics carry the send id, the counts and the code, never an address, a field value or a template variable. | yes | R13; rule 5's spirit for personal data. A closed set the pages and flows can act on |
| C20 | **Deadlines** (rule 8): records, port and quota calls through `kn-module`'s client, each the least of its own deadline (records 5000 ms, the port 10000 ms, the quota 5000 ms) and the run's or action's time left. No retry inside a call: the next batch or run is the retry. | no | Rule 8 |
| C21 | **Tenant isolation.** Everything the module writes is a record through the public API as the install's principal, in the install's tenant; the quota is consumed in that tenant's `TenantTx`; `statuses` answers that tenant's messages only (C14). | yes | R14; README → Definition of done ("no tenant module reaches core except through the protocol") |
| C22 | **Events.** None. A tenant flow can start on `record.updated` of `kn_campaigns_sends` (a send reaching `sent`) like on any record. | no | Nothing needs a module event type |
| C23 | **Repo and release.** `kelta-io/kn-campaigns`, created by Craig (memory: module repo setup), on released SDK tags (CLAUDE.md → Releases): the kn-dev part (C14, C16) ships first, then `sdk-release.yml` releases `kn-module`'s quota client, then kn-campaigns pins it. Its CI runs `rust-ci.yml` and `module-conformance.yml`. `distribution.yaml` pins its image; `compose/modules.yaml` and the Phase 6 test overlay add it as `kn-campaigns` (`KN_DEV_CAMPAIGNS_PORT`, default 8096: 8095 is kn-alerting-previous's, spec p6/11 D5), as kn-support is added (spec p6/05 C27). | no | README → Each module |
| C24 | **Security paths.** kn-dev's `.github/security-paths.yaml` needs no new entry: kn-notify is listed whole, and so are kn-core's module host (`crates/core-modules/`) and kn-sdk-rust's `kn-module`. kn-campaigns' own list (spec p4/12 C30's pattern) holds the send path (`src/send/`), the resolver (`src/resolve/`), the test send, `src/api.rs`, the permission records and `module/kn-module.src.json`. | no | CLAUDE.md rule 10 |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Open and click tracking (`/api/track/open`, `/api/track/click`), the tracking pixel and link rewriting | `campaigns.tracking` stays `later`: 0 requests in 30 days. The reference's click redirect was open (any http(s) URL, even with a bad token, `CTC:75-86`) and its tokens never expired (`TTS:54-68`). When a tenant needs it, it is one slice: a kn-notify feature for every bulk mail, not a campaign one | inventory `campaigns.tracking`; README → Cut or merged |
| Campaign unsubscribe link, footer and `/api/track/unsubscribe` | kn-notify's one-click unsubscribe (spec p5/13 C6–C9) on every bulk mail; the reference's GET wrote (`CTC:88-116`) | README → Cut or merged |
| Campaign suppression routes (`/api/admin/campaigns/suppressions`) | kn-notify's `email-suppressions` collection and its generated list (spec p5/13 C1), linked from the menu (C18) | README → Cut or merged |
| A campaign `body_html` and `subject` of its own | The content is a `message-templates` row (README row 08): the tenant's editor, locale variants, the save validator and escaping. Phase 7's converter turns a reference campaign's subject and body into a bulk template | `V152:24-55`; spec p2/07 |
| `list_view_id` | Stored, never read | `V152`; `CRS` |
| `QUEUED` and `SCHEDULED` as campaign states, `PATCH`/`DELETE` status guards | The campaign has no state; the send does (C2, C3) | `CR:50-57`, `:78-81` |
| `GET /api/admin/campaigns/{id}/stats` as a separate endpoint | The counts are attributes of the send record (C3) | `CAC:186-201` |
| Records deleted during a resolve | A record deleted between two page reads can move one later record onto an earlier page, unread. Accepted: a resolve takes seconds, and the filter usually selects stable rows. A keyset over `id` would need spec p1/08 R14a changed for one consumer | C11 |
| The reference's `daily-send-limit` fallback when the quota read fails | A consume that fails is `unavailable` and retried; nothing is sent without the quota's answer | `CRS:251-258` |

Reference bugs fixed (each a behavior change, in §3): status writable on create (C6); a sending
campaign not cancellable (C8); a crash leaving a campaign `SENDING` forever (C10, C12); a bad
filter mailing the whole collection (C11); over-cap recipients skipped and the campaign marked
`SENT` (C12); unescaped merge values and raw `${missing}` placeholders (C13); no
`List-Unsubscribe` on campaign mail (C13); "sent" meaning queued (C14); case-sensitive address
dedupe (C11); `total_recipients` counting duplicates (C11); unsorted paging (C11).

## 5. Questions (decided)

Craig, 2026-11-23: "Yes, as recommended".

| # | Question | Decision |
|---|---|---|
| Q1 | **The daily cap: the operator's limit per tier, or the tenant's own setting?** Today it is a tier quota (FREE 500, PROFESSIONAL 50,000, ENTERPRISE 500,000). The alternative was an install setting the tenant's admin sets, with no kn-core change; then only kn-notify's hourly module cap (`notify.modules.max-sends-per-hour`, operator-set, default 1000) would limit a tenant. | **The operator's quota** (decided): module quotas in kn-core's module host (C16), `kn-campaigns.quota.emails-per-day` default 50,000 a day, tier values as today. It is the module-quota seam spec p2/06 already promised, and any later module with a metered limit reuses it. A daily cap the tenant's admin could raise is no cap. |
| Q2 | **Who may send?** The module must read whatever collection the admin picks, so it holds `VIEW_ALL_DATA` (C1), and a sender can mail any record's fields to any address, a test send included. | **`KN_CAMPAIGNS__SEND`, System Administrator only** (decided): one permission, granted by the package to the System Administrator profile only (not to the built-in Marketing User, as today), documented as all-data grade (C5). The alternative, checking that the sender may read the chosen collection, needs a delegated read core does not have for jobs that run later (spec p5/01 tokens live minutes). |
| Q3 | **Delivery results: read them back from kn-notify?** It changes kn-notify, a security path. Without it, a recipient stays `queued`, and SMTP failures are visible only in the email log. | **Yes** (decided): `kn-notify.send` v3's `statuses` operation, which answers only the calling module's own messages (C14), so a send's page shows sent and failed, not only "accepted". |

### Hand-offs

- **Slice 11 (the gate):** a `campaigns` group, `slices: [p6/08]`, the `kn-campaigns` entry with
  grep `@p6-08`, and `kn-conformance` against kn-campaigns' twin, when it is built. Done on
  2026-12-08 (spec p6/11 C9).
- **Phase 7:** the converter turns each reference campaign into a campaign plus a bulk template
  (`transactional: false`), and maps its filter's `op` names (any case) to spec p1/08 R13's.

## 6. Test map

Black-box cases are in `acceptance/tenant-modules/kn-campaigns/campaigns.spec.ts`
(`forSlice('p6/08')`, prefix `kn-campaigns ›` omitted). Unit and integration tests are in
kn-campaigns unless a repo is named.

| Rule | Test | Where |
|---|---|---|
| C1 | `› the install's consent lists VIEW_ALL_DATA, the four direct actions, kn-notify.send v3 and the emails-per-day quota` | black-box |
| C2 | `› a campaign with a malformed filter is refused on save (filter-shape)` | black-box |
| C5, R13 | `› a user without KN_CAMPAIGNS__SEND cannot call send`; `› the System Administrator holds KN_CAMPAIGNS__SEND after install` | black-box |
| R1, R2, R3, C11, C13 | `› send now mails every selected record once, with its fields in the template` | black-box |
| R2, C11 | `› duplicate addresses (any case) get one mail, and records without a valid address are counted, not mailed` | black-box |
| C11 | `› a filter on an unknown field fails the send as filter-invalid and mails nothing`; `resolve::tests::pages_sort_by_id_and_resume_from_resolve_page`, `::address_rules`, `::too_many_recipients_cancels_before_mail` | black-box; unit |
| C11 | `› a transactional template is refused as TemplateTransactional`; `› a template variable that is no field of the collection is refused` | black-box |
| R4, C7 | `› a test send mails the given address with the first selected record's values and starts no send` | black-box |
| C7 | `› a test send to a suppressed address answers Suppressed` | black-box |
| R5, C6 | `› a scheduled send starts on its own after its time`; `› a schedule in the past is ScheduleInvalid` | black-box |
| C3, C6 | `› a second send while one is active answers SendActive`; `› the same idempotency key twice creates one send` | black-box |
| R6, C8, C12 | `› cancelling a scheduled send mails nothing`; `› cancelling a sending send stops it within one batch and cancels the rest` | black-box |
| C8 | `› cancel of a finished send answers NotActive` | black-box |
| R7, C12, C16 | `› over the daily quota the send waits for the next UTC day and mails only what the quota allowed` | black-box |
| C16 | `› the quota's usage shows on the settings read`; kn-core `kn_core::authz_it::module_quotas::registering_a_version_derives_the_definition`, `::a_tenant_fetched_version_with_quotas_is_refused`, `::consume_refuses_another_install_and_an_undeclared_quota`, `::consume_over_the_limit_is_409_and_consumes_nothing` | black-box; kn-core integration |
| R9, C12 | `› a suppressed address is recorded suppressed, unsent and not counted against the quota` | black-box |
| R10, C13 | `› campaign mail carries one-click List-Unsubscribe`; `› a one-click unsubscribe from campaign mail shows as unsubscribed on the recipient after refresh` | black-box |
| C14 | `› after delivery the recipients are sent and the send counts them`; kn-notify `kn_notify::ports::tests::statuses_answer_only_the_calling_modules_messages`, `::statuses_of_another_tenant_are_absent`, `::v1_and_v2_calls_unchanged` | black-box; kn-notify |
| C15 | `feedback::tests::unsubscribe_matches_by_message`, `::bounce_matches_by_address_before_the_entry`, `::first_feedback_wins` | unit |
| C12 | `send::tests::claim_conflict_skips`, `::backoff_by_attempt`, `::quota_partial_consume_then_wait`, `::limit_exceeded_waits_cause_seconds`, `::crash_repeat_is_one_mail` (the idempotency key), `::cancel_is_seen_before_each_batch` | unit |
| C13 | `send::notify::tests::answer_mapping` (every output status and error), `::variables_from_declared_names_only`, `::locale_from_the_field_when_valid` | unit |
| C10, C17 | `job::tests::stops_before_the_deadline`, `::one_writer_per_tenant`; `settings::tests::defaults_stay_under_platform_caps` | unit |
| C18 | `tests/view_catalog.rs` (catalog blocks only, every message key exists, every invoked action is declared); `› the campaign page shows Send now, Schedule and Send test to a sender` | unit; black-box |
| C19, C20 | `actions::tests::error_names_match_flow_tools_rows`; `::every_call_has_a_deadline`; `::never_logs_address_or_values` | unit |
| R14, C21 | `› tenant B cannot read tenant A's sends or cancel them` | black-box |

## 7. Contracts touched

- kn-protocol `schemas/module/manifest.v2.schema.json`: `quotas[]` (C16).
- kn-protocol `openapi/core/module-quota-consumptions.yaml` and its route in the edge's route list
  (C16); `errors.yaml` uses existing codes only, plus the `INVALID_MANIFEST` constraint `quotasNeedRegistry`.
- kn-protocol `schemas/ports/kn-notify.send.v3.schema.json` and kn-notify's `kn-module.json`
  `provides` version 3 (C14).
- kn-campaigns' own package (its repo): the collections, permissions, profile grants, job type,
  schedule, settings, views, routes and `ui-messages` of C2–C5, C10, C17, C18.

## 8. Docs to update

- kn-campaigns `README.md` (new): install, the permission's meaning (C5), the template rules
  (bulk only, variables named after fields), the caps (C17).
- kn-core `CLAUDE.md` / `.claude/docs/` module-host notes: module quotas (C16). kn-notify
  `CLAUDE.md`: the `statuses` operation (C14).
- `.claude/docs/stacks.md` and `.claude/docs/acceptance.md`: kn-campaigns in the Phase 6 overlays
  and the `tenant-modules` suite.
- `acceptance/tenant-modules/README.md` inventory table: the kn-campaigns file's rows.
- Inventory: `campaigns.campaigns` and `campaigns.suppressions` green when the gate group passes.
- This status line; `README.md` row 08.
