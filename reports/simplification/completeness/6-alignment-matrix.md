# Review 6: the alignment matrix

Does every feature take part in every cross-cutting capability it should? Read on main at `5700f045f`. Nothing was
built or run. Columns a, b, e, f, g and h were read by script from `kn-core/metadata/system/collections/*.json` (120),
the 68 published config schemas and the generated agent tools. The other columns are from code and `ui-views.json`.
A "no such thing" claim rests on a search, which is named. Paths are relative to the repo root.

## (a) The answer

1. **The engine is aligned; the edges are not.** Any type declared as configuration gets export, plan, apply, history,
   audit, CLI and agent tools with no extra work. Everything that must be built per feature (a screen for the job, a
   preview, an alert on failure, a guide) is patchy: 18 of 49 features have a purpose-built Setup screen, 2 a full failure
   signal, and none a guide for an administrator.
2. **The newest features stop short of the person.** A lifecycle blocks edits of its field, and no screen has the button that
   moves the record. Decision tables, metrics, message templates, exchange rates and custom domains have no Setup entry.
3. **Environments are the weakest joint.** One setting in the whole product is marked environment-specific. URLs, issuers
   and approver emails travel from dev to production unchanged. Calendars and rates do not travel in git at all.
4. **Nobody is told when something fails.** Good run logs exist; a failed flow, job or connector call alerts no one.
5. **Three promises are not kept today:** nothing stops a sandbox from mailing real people, erased data stays in snapshots, and the erasure
   report names retention limits that are off by default.

## (b) The matrix

Columns: **a** config tree (export, plan, apply) · **b** environment values kept apart · **c** a Setup screen made for the
job · **d** CLI · **e** agent tool · **f** own permission (`+n` = also scoped to an org node) · **g** change history and
audit · **h** a module can ship it · **i** try before live · **j** failure is visible · **k** clean-up of what it stores
· **l** usable by other features · **m** documentation.

`Y` yes · `P` partly · `N` no · `–` not applicable.
In **c**: `Y` purpose-built, `P` generic list and schema form with a Setup entry, `N` no Setup entry (reached only
through Data dictionary or Resource browser).
In **f**: `Y` its own permission, `P` shares `CUSTOMIZE_APPLICATION`.
In **m**: `A` a guide for agents (`kn-mcp/docs/agents`), `D` developer reference or operator runbook only. No row has a guide
for a tenant administrator or builder.

| Feature | a | b | c | d | e | f | g | h | i | j | k | l | m |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| **Data model** | | | | | | | | | | | | | |
| Collections and fields | Y | – | Y | Y | Y | P | Y | Y | Y | – | – | Y | A |
| Validation rules | Y | – | P | Y | Y | P | Y | P | P | – | – | Y | D |
| Shared picklists | Y | – | N | Y | Y | P | Y | N | P | – | – | Y | D |
| Lifecycles | Y | – | P | Y | Y | P | Y | Y | N | – | P | P | D |
| Seal rules | Y | – | P | Y | Y | P | Y | P | N | – | – | Y | D |
| Ledgers (record entries) | Y | – | P | P | P | P | Y | Y | N | – | – | Y | D |
| Decision tables | Y | – | N | Y | Y | P | Y | Y | Y | – | – | Y | D |
| Defined fields (field sets) | N | N | N | P | P | P+n | N | N | N | – | – | P | D |
| Calendars, periods, cutoffs | N | – | P | P | P | Y | N | Y | Y | – | – | P | D |
| Currencies | Y | – | N | Y | Y | P | Y | N | P | – | – | P | D |
| Exchange rates | N | – | N | P | P | Y | N | N | N | – | – | P | D |
| Snapshots | Y | – | P | Y | N | Y+n | Y | Y | N | – | P | P | D |
| Calculations | – | – | N | P | N | Y+n | P | P | N | P | P | P | D |
| **Automation** | | | | | | | | | | | | | |
| Flows | Y | N | Y | Y | Y | Y+n | Y | Y | Y | P | P | Y | A |
| Scheduled jobs | Y | N | P | Y | Y | Y+n | Y | Y | N | P | P | – | A |
| Approval processes | Y | N | P | Y | Y | Y | Y | N | N | N | N | P | A |
| Outside APIs, egress hosts | Y | N | P | Y | Y | Y | Y | N | P | P | – | Y | D |
| Connectors | Y | N | P | Y | Y | Y | Y | N | Y | P | P | Y | D |
| LLM models and prompts | Y | N | P | Y | Y | Y+n | Y | Y | Y | P | Y | Y | D |
| Bulk jobs | – | – | Y | N | N | Y+n | P | – | Y | P | P | N | D |
| **Documents and messages** | | | | | | | | | | | | | |
| Document templates | Y | – | Y | Y | Y | P+n | Y | Y | Y | P | P | Y | D |
| Form templates, signing | Y | N | Y | Y | Y | P+n | Y | Y | Y | N | P | P | D |
| Message templates | Y | – | N | Y | Y | P | Y | Y | P | P | – | Y | D |
| Channels, categories | Y | N | N | Y | Y | P | Y | Y | P | P | P | P | D |
| Mail relay and sender | P | N | Y | P | P | Y+n | Y | – | Y | P | P | Y | D |
| **Reporting** | | | | | | | | | | | | | |
| Reports | Y | P | Y | Y | Y | Y+n | Y | Y | Y | Y | Y | Y | A |
| Metrics | Y | – | N | Y | Y | P | Y | N | P | – | – | Y | A |
| Analytics extraction | Y | N | P | Y | Y | Y | Y | Y | P | P | P | N | D |
| **Screens** | | | | | | | | | | | | | |
| Views, view templates | Y | – | Y | Y | Y | P | Y | Y | Y | – | – | Y | A |
| List views | Y | P | N | Y | Y | Y | Y | N | Y | – | – | Y | A |
| Routes and menus | Y | – | Y | Y | Y | P | Y | P | P | – | – | Y | A |
| Record actions | Y | – | N | Y | Y | P | Y | Y | N | – | – | P | D |
| Themes | Y | – | Y | Y | Y | P | Y | N | Y | – | – | Y | A |
| UI texts (messages) | Y | – | N | Y | Y | P | Y | Y | N | – | – | Y | D |
| **People and organization** | | | | | | | | | | | | | |
| Profiles and grants | Y | – | Y | Y | Y | Y | Y | N | N | – | – | Y | A |
| Users, assignments | N | – | Y | Y | P | Y+n | P | N | – | – | – | P | A |
| Org nodes | N | – | Y | N | P | Y+n | P | N | N | P | Y | P | D |
| Org node types, templates | Y | – | P | Y | Y | Y | Y | N | N | – | – | Y | D |
| Sign-in methods, providers | Y | N | P | Y | Y | Y | Y | N | P | N | – | – | D |
| Connected apps | Y | N | P | Y | Y | Y | Y | N | N | – | P | – | D |
| Custom domains, email domains | N | Y | P | N | Y | Y+n | P | N | Y | P | – | – | D |
| Credentials | P | Y | Y | Y | P | Y | Y | N | Y | P | – | Y | D |
| **Governance and operations** | | | | | | | | | | | | | |
| Erasure rules and requests | Y | – | P | P | P | P | Y | Y | N | P | P | P | D |
| Retention policies | Y | – | P | Y | Y | P | Y | Y | P | N | – | – | D |
| Legal holds | N | – | P | P | N | Y | P | N | – | – | – | Y | D |
| Quotas and entitlements | P | P | Y | Y | Y | P+n | Y | N | – | P | P | P | D |
| Settings | Y | P | Y | Y | Y | Y+n | Y | P | N | – | – | Y | D |
| Module installs | N | N | Y | N | Y | Y | P | – | Y | Y | P | Y | D |
| Sandboxes | – | N | Y | Y | Y | Y | P | – | Y | P | Y | – | A |

Notes on cells that could mislead:

- **a, calendars / rates / defined fields:** a deliberate decision for calendars (p10/20 C1: "records, not config"). They travel
  only as bundle seed records, which are insert-only, so a later correction does not travel.
- **b, credentials:** good. A tree carries the credential's name and type, never the secret.
- **c, org node types and templates:** used by the org screens, but have no editor of their own (script over `ui-views.json`).
- **c, domains:** email domains have an entry. Custom domains (`org-node-domains`) have none.
- **g, `P` and `N` on records:** rows of `kind: data` write no version. `tracked()` in
  `kn-core/crates/core-metadata/src/history/data.rs` answers only for user collections, and `history.rs:115` only for config. Record events exist;
  "what was this rate or holiday before the edit" cannot be read back. Spec p10/20 R1, R29 says calendars have history.
- **h, rules:** a module's validation and seal rules bind only its own collections (by design, `kn-core/docs/modules.md:216`).
- **i, every config type** has the plan as a dry run. The column asks for more: a try-out of what the item *does*.
- **k, `P`** mostly means "the clean-up job exists and is in dry run until someone arms it" (gap 6).

## (c) Patterns

### Capabilities many features miss

| Column | Who misses it | What it means |
|---|---|---|
| **b** environment values | Every type that holds a URL, host, issuer, redirect or person: APIs, egress hosts, connectors, LLM models, sign-in providers, connected apps, channel targets, `flows.runAs`, `scheduled-jobs.runAs`, form `runAs`, approver emails | `FieldSpec.environment` exists (`core-model/src/spec.rs:845`, emitted at `core-metadata/src/schema.rs:349`) and **no collection sets it**. The only `x-kn-env` on real data is the setting `edge.cors.allowed-origin-patterns`. The overlay is built and nearly unused |
| **m** guide for a person | All | `docs/` holds four files about the repository. The setup code has no help link (grep `helpText`, `helpUrl`, `docsUrl`). Agent guides do not mention lifecycles, approval processes, decision tables, seal rules, connectors, prompts, form templates, record actions or erasure |
| **c** a screen for the job | 19 rows `P`, 12 rows `N` | `kn.config-editor` draws them from the schema. Lifecycle states, approval steps and decision rows are JSON members inside a form |
| **j** failure told to someone | Flows, jobs, approvals, connectors, bulk, retention, sign-in providers | There is no `flow-run.failed` or `job-run.failed` event type at all (281 event types read) |
| **l** as a trigger | Lifecycles, calculations, bulk jobs, erasure, snapshots, approvals, org nodes | 26 of 281 event types can start a flow, and 16 of them are security and account events |
| **h** in a module package | Approval processes, connectors, APIs, metrics, shared picklists, list views, menus, themes, org node types | A solution shipped as a module has to add these by hand or by a second artifact, a bundle |
| **g** history | Calendars, rates, field sets, legal holds | The values that decide money and deadlines are the ones without versions |

### Features that miss many capabilities

1. **Defined fields:** not in the tree, no history, no screen, no preview, not in a module. Only the engine is there.
2. **Exchange rates:** no screen, no history, not in the tree. Reports cannot use them.
3. **Calculations:** no list, no screen, no agent tool, no event that can start a flow.
4. **Approval processes:** the daily inbox is good. No deadline, no reminder, no group approver, no preview, not in a module.
5. **Lifecycles:** complete on the server; no member screen, no trigger, no state picture.
6. **Metrics, decision tables, message templates:** strong engines (tests, drivers, locales) that Setup does not list.

## (d) The joints

| Joint | Verdict | Evidence and the exact break |
|---|---|---|
| Lifecycle → person moves a record | **MISSING** on screen | `@kn/blocks/src/transitions.ts` is used only by its test and the index export. No shell, ui-core or Apple code posts to `/record-transitions`. Spec p10/01 status says so. Direct writes of the field are refused meanwhile |
| Lifecycle → approval | WORKS | `approvalOnly` transitions; a process names `outcomeTransitions` (p10/01 R13, R22–R23) |
| Approval → document | PARTLY | Through the record change that the approval makes, then a record-triggered flow with `document.generate` |
| Document → signature | MISSING for generated documents | Only official PDF forms (`form-templates`) are signed. Signing a generated document and several signers are `later` rows |
| Document → mail | MISSING in flows | The notify port takes `attachments` (`kn-notify/CLAUDE.md:495`), used for reports. The `kn-notify.email` flow tool has no such input. `documents.mailing` is `later` |
| Lifecycle → flow | PARTLY | A record trigger on the field works. "When transition X happens" does not: `record.transitioned` is not triggerable |
| Flow waits for an approval | **UNBUILT SPEC** | p3/11 §4 and p3/08 D3 say `approval.submit` waits. The tool's inputs are `collection, id, process, comment` and it returns at once. Only `llm.complete` with `review` waits (`kn-core/src/llm/review.rs`) |
| Approval on a report or config change | MISSING / other way | A process binds to user collections (`core-approvals/src/process.rs:128`). Config changes have their own approval: a pull request, `kn config approve`, `kelta approve`. Accept and document |
| Decision table in formula, validation rule, approval condition, flow | WORKS | `DECIDE` and the tool `decision.evaluate` |
| Decision table in a live form | PARTLY | The browser engine answers `DECIDE_UNAVAILABLE` (`@kn/formula/src/engine.ts:85`); the value appears after save |
| Money in documents | WORKS | Formatted money values |
| Money across currencies in reports | BY HAND | Sums stay per currency (correct). No "show in currency X". Workaround: a `CONVERT` formula field |
| Calendar in schedules, flows, formulas, seals | WORKS | `scheduled-jobs.calendar`, `calendar.*` tools, `ISWORKINGDAY` and siblings |
| Calendar in approval deadlines | MISSING | No deadline exists; nothing in `core-approvals` reads a calendar |
| Job config naming a calendar → other environment | PARTLY | The value is checked on write (`reference`), but the published schema of `scheduled-jobs.calendar` has no `x-kn-ref`, though p10/20 R21 asks for one. So the plan cannot warn and the apply fails |
| Org node in flows, reports, documents, bulk, LLM calls | WORKS | `treeScope: node` on their runs; `fanOut` by node type on schedules |
| Org node in mail sender | WORKS | `notify.from.name` and the relay's from address are node-scoped |
| A node admin owns a flow, template or report definition | MISSING | Config types have no node scope. Sensible default; accept and document |
| Portal user in documents and forms | WORKS | `GENERATE_DOCUMENTS` is grantable; a signer may be an active user or an app with `signsDocuments` |
| Portal user starts a flow | PARTLY | Launchers name profiles (p8/19), so the portal profile looks possible; not confirmed by a test |
| Connector event → flow → record → notification | WORKS | `connector-request.*` events trigger flows; a task may `await` the callback |
| Vendor message that matches no request → flow | MISSING | Stored as an orphan (`matched: false`), no event (p10/16 R23). An inbound webhook flow does this job: document which to use |
| LLM step → human review | WORKS | The strongest human gate in the product |
| Erasure → record, history, search, files | WORKS | `core-metadata/src/erasure.rs:158` |
| Erasure → snapshots | **MISSING** | `data_snapshots::redact` has one caller, a test (`authz_it/data_snapshots.rs:338`) |
| Erasure → documents, flow runs, mail log | PARTLY | Reported as "retained by" a setting. Documents: 0 = forever. Flow and mail logs: the clean-up is in dry run by default |
| Erasure → connector and LLM logs, inbox, approval comments, analytics | PARTLY | The report's list does not name them. Analytics does get a tombstone; connector and LLM rows go by age only |
| Erasure → outside systems | BY HAND | Modules get `records.erased`; no flow can start on an erasure |
| Seal rules ↔ bulk jobs, imports, module writes, flows, cascades | WORKS | One write pipeline; p2/47 R11 and its tests |
| Defined fields in forms, search, reports | WORKS | Reports p11/01 R44; search indexes them |
| Defined fields in bulk import | LIKELY WORKS | p10/11 R22 names a bulk test; not read further |
| Defined fields in documents | LIKELY MISSING | No handling found in `core-documents` (grep `defined`) |
| Sandbox ↔ connectors, LLM | PARTLY | Secrets are not copied, so calls that need one fail. Safe modes exist (`mode: double`, `llm.replay.mode`), but replay defaults to `off`, and no sandbox default was found for either |
| Sandbox ↔ mail | **MISSING** | Gap 3 |
| Sandbox ↔ payments | WORKS if the payment vendor is a connector or credential; a module's own behaviour was not checked | Secrets are not copied |

## (e) Overlaps: which one do I choose?

No screen or guide states any of these rules (searched the setup route descriptions, `ui-messages.json` and the agent guides).

| A builder hesitates between | The rule in one sentence |
|---|---|
| **Lifecycle / approval / flow** | A lifecycle says *which states exist and who may move a record*; an approval says *who must say yes first*; a flow says *what then happens by itself* |
| **Validation rule / lifecycle guard / seal rule** | A validation rule says *this value is wrong*; a guard says *this step is not allowed yet*; a seal says *this record may no longer change* |
| **Formula / decision table / lookup / flow** | One expression: formula. Many cases in rows that business people maintain: decision table. A value from another record: lookup. Several writes: flow |
| **Metric / report / rollup** | A rollup is a stored number on a parent record; a metric is one agreed number with a name that screens reuse; a report is a question with a layout, sharing and a schedule |
| **Report / list view / analytics extraction** | A list view is for working on records, a report for reading them, extraction for a warehouse outside |
| **Message / document / form template** | A message is text sent to a person; a document is a PDF *we* design; a form is an official PDF *someone else* designed that a person fills in and signs |
| **Credential / API / connector / module** | A credential is a secret; an API is a list of HTTP operations; a connector is an API plus retries, a log, inbound messages and a test double; a module is code, for when none of these is enough |
| **Inbound webhook flow / connector inbound** | The vendor starts the conversation: webhook flow. The vendor answers our request: connector |
| **Notification category / channel / provider** | A category is *what it is about* (people subscribe to it); a channel is *how it arrives*; a provider is *who carries it* |
| **Snapshot / history / document** | History is every change of one record; a snapshot is many records at one moment; a document is what a person received |
| **Retention policy / log retention setting / erasure** | A policy deletes *your* records by age; a log setting deletes *our* logs by age; an erasure deletes one person on request |
| **Quota / node quota / member quota / entitlement** | Quotas are limits an admin sets for the workspace, a node or a person; an entitlement is a limit a module (for example billing) writes |
| **Bundle / module / sandbox / git** | A bundle is configuration to hand over once; a module is a product with versions; git is how one workspace's configuration moves between environments; a sandbox is a copy to try it in |

Recommendation: keep all of them. They do differ. Merge nothing; state the rule at the moment of choice (gap 8).

## (f) Ranked gaps

| # | Gap | Importance | Evidence | Smallest fix | Size | Security path | Confidence |
|---|---|---|---|---|---|---|---|
| 1 | **No button to move a record through its lifecycle** | BLOCKER for using lifecycles | joint 1 above | Draw buttons from `meta.transitions` in the record header, with a dialog for reason, date and inputs; add a `transition` kind to `ui-record-actions` | M | no | VERIFIED |
| 2 | **Erased personal data stays in snapshots, and the erasure report does not say so** | SERIOUS | `data_snapshots.rs:174`; `erasure.rs:158-179` | Call `redact` in the erasure step. Add snapshots, connector requests, LLM calls, inbox, approval comments and analytics to `surfaces()` | S | yes | VERIFIED |
| 3 | **Nothing stops a sandbox from mailing real people.** Flows and schedules are copied active. kn-notify has no notion of a sandbox tenant. Without a relay of its own the workspace uses the platform's. With a copied relay the secret is missing, so all its mail fails instead. The switch `notify.channels.email.enabled` is read in one place, `notifications/mod.rs:607`, so direct mail (the `kn-notify.email` flow tool) ignores it, and a refresh resets it | SERIOUS. A new sandbox holds no records and no users (p6/03 line 38), so today the risk is addresses written in flows, and any test data loaded with real addresses. BLOCKER if sandboxes ever get production-like data | `kn-notify/crates/kn-notify/src/settings.rs:571-600`; `specs/p6/03` mentions only the invitation mail | One setting `notify.delivery.mode` (`live`, `members-only`, `capture`) read by every delivery. The sandbox default is `members-only`. Show captured mail in the existing mail log. Same idea as a connector's `double` | M | yes | VERIFIED by reading, not run |
| 4 | **Environment values are not marked** | SERIOUS | one `x-kn-env` in the product | Set `environment: true` on the members listed under pattern b. Test: every URL, host or `x-kn-principal-email` member is marked or on an explained list. Re-export is a one-time diff | M | partly (sign-in, egress) | VERIFIED |
| 5 | **Nobody is told when a flow, job or connector fails** | SERIOUS | no failure event types; reports are the exception (`report.delivery-failed` and the "Report schedule problem" template) | Two events, `flow-run.failed` and `job-run.failed`; one seeded category "Something failed" for admins, grouped per item per hour; an "Attention" list on the Setup home | M | no | VERIFIED |
| 6 | **Clean-up is off by default and nothing says so.** 13 of 16 `*dry-run` settings are `true`; connectors and analytics have the same rule. The window design is right (p3/04 R5); the missing part is the reminder. It also makes the erasure report's limits untrue | SERIOUS | setting definitions; `runbooks/connectors.md:18-22` | One "Data clean-up" page: per log, what would be deleted, and a button to arm it. In the erasure report, say "not armed" | S | no | VERIFIED (that no screen prompts: LIKELY) |
| 7 | **A flow cannot wait for an approval**, although two specs say it can | SERIOUS | tool inputs; `llm/review.rs` shows the working mechanism | `wait: true` on `approval.submit`, reusing the review's durable wait | M | yes (run identity) | VERIFIED |
| 8 | **No guide for an administrator or builder, and no help in Setup** | SERIOUS | `docs/` listing | The rules of section (e) as one page "Which feature do I use?", shown as in-product help on each Setup page and as `kn://docs/choosing`. Then one short page per feature, from the same source | M | no | VERIFIED |
| 9 | **Approvals lack what an office needs:** approver by profile, group or org role; deadline in working days; reminder; stand-in | SERIOUS | approver kinds: a user's email, a lookup field, the submitter's manager, a reach relation; p3/11 line 130 | First: approver = profile at the record's org node (this also removes emails from config). Then `dueIn` with a calendar, a reminder and a `reassign` action | L | yes | VERIFIED |
| 10 | **12 rows have no Setup entry** (`N` in column c), plus custom domains, org node types and erasure reasons | SERIOUS | script over `ui-views.json` and the setup code | Seed routes with a Setup category on the generic editor now (data only). Purpose-built editors for decision tables (a grid), lifecycles (states and arrows) and approval steps later | S, then L | no | VERIFIED |
| 11 | **Calendars, rates and field sets: no history, no repeatable transport** | SERIOUS | note g; bundle seed is insert-only | Write versions for these `kind: data` collections; let a seed update by natural key with a plan. Keep them out of git | M | no | VERIFIED (history: from code, not run) |
| 12 | **Most events cannot start a flow** | ROUGH | 26 of 281 | Mark `record.transitioned`, `calculation-run.closed` and `.failed`, `bulk-job.finished`, `erasure-request.*`, `org-node.provisioned`, `data-snapshot.captured`, `connector.disabled` as triggerable. Each needs an input schema and a read permission | M | partly | VERIFIED |
| 13 | **A module cannot ship approval processes, metrics, picklists, list views or connectors** | ROUGH | no `moduleWrite` in those collections | Add `moduleWrite: user` to approval processes, metrics, global picklists and list views. Leave connectors, APIs and profiles to the admin: that refusal is a safety choice | M | yes | VERIFIED |
| 14 | **A plan does not see a missing calendar** | ROUGH | `scheduled-jobs.v1.schema.json`, `calendar` | Add the promised `x-kn-ref`, and report it as "needs this record first" | S | no | VERIFIED |
| 15 | **Flows cannot mail a document they made** | ROUGH | flow tool inputs | Add `attachments` (documents of the same run's record) to the mail step; the port already has it | S–M | yes | VERIFIED |
| 16 | **Reports in one currency** | ROUGH | no conversion in `core-reporting` | A report option "show in currency, at rate date", using `CONVERT`'s rules | M | no | VERIFIED |
| 17 | **Few CLI commands for operations** (modules, domains, erasure, connectors, org nodes) | ROUGH | `kn-cli/src/commands/` | Accept for now: `kelta api` reaches them. Add modules first, because installs are also outside git (review 3) | M | no | VERIFIED |

**If only three things are done:** 1 so that lifecycles can be used at all, 2 before the first real erasure, 3 before test data with real addresses is loaded.

## (g) What is complete and should stay as it is

- **The config pipeline.** One declaration gives schema, graph, plan, apply, history, audit, CLI and agent tools. This is why
  columns a, d, e and g are nearly all `Y`, and why most fixes above are small.
- **Reports:** the only feature with a yes in nearly every column, including a told failure. Use it as the model.
- **Connectors** (test double, request log, callback wait) and **LLM prompts** (replay, human review, cost).
- **Seal rules:** they bind every writer. **Decision tables:** tests inside the item, run by a CLI gate.
- **Secrets:** never in a tree. **Org nodes:** runs, documents and mail sender already follow the node.
- **Flows, views, themes, documents, forms, profiles and credentials** have real editors with a try-out.

## (h) Good decisions to accept and only document

Calendars as records; no sums across currencies; config types not owned by a node admin; config approval apart from record
approval; a module's rules limited to its own collections; snapshots refused to agents; clean-up starting as a dry run.

## (i) Not looked at

- Nothing was run: no screen, flow, sandbox or mail was tried. `WORKS` means the code path and its test were found.
- Portal users starting flows, defined fields in documents and bulk import, and modules inside a sandbox were not settled.
- Single cells `P`/`N` in columns i, j and k for ledgers, calculations, bulk jobs and analytics rest on metadata and runbooks,
  not on a full reading of the code.
- Specs for `later` inventory rows (60) were counted, not read. Performance, accessibility and the Apple app's own gaps were out of scope
  (the Apple app was searched only for lifecycle moves).
