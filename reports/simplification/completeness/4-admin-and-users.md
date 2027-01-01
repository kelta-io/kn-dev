# 4. The tenant administrator and the people they look after

Read at `origin/main` 5700f045f. Nothing was built or run: "WORKS" means the code path or seeded data was read.
"Resource browser" is the generic `/resources` screen, which lists every readable collection, system ones included.

## (a) The answer in five lines

1. The engines are mostly there and sound: sign-in, org tree, bulk jobs, flow retry, erasure, audit chain, impersonation. The **joints between them** are not.
2. Nobody is told when something breaks or waits. Failed flows, jobs, imports and mail raise no notice to an administrator, and **an approver is not told that an approval waits**.
3. Common administrator jobs are many steps across many screens: a leaver, "why can't they see this", a first import with related records. None has a screen shaped like the job.
4. Several finished engines have **no screen**: audit export and verification, custom domains, mail log, node offboarding, erasure outcomes, mail wording. A few seeded screens are broken, calendars above all.
5. Yes, regroup Setup around jobs, with a home that shows what needs attention. Most of it is re-placing blocks and views that exist. Three things need new engine work: restore, explaining access, and references in imports.

## (b) The journeys

### 1. Onboarding a customer

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Create the tenant | `/tenants` screen: slug, name, administrator email, edition. Mails the first invitation | WORKS | `kn-shell/mfe/setup/.../Tenants.tsx`; spec p2/17 R8 |
| First sign-in | Lands on Home: reports, waiting, inbox, recents, all empty. No guide or checklist | MISSING | searched "getting started", "onboarding", "first run", "checklist" in kn-shell, specs, seeded views |
| Setup start page | A searchable directory of links by category. A counts block exists but is not placed | PARTLY | `ui-views.json` `core.setup`; `blocks/pages/hub/SetupStats.tsx` |
| Single sign-on, MFA, password rules | Screens for OIDC providers, sign-in methods with MFA rules, password policy, email domains | WORKS | `/oidc-providers`, `/auth-methods`, `mfaRule.tsx` |
| Create people from the identity provider | Created at first sign-in, profile from claims, may re-apply at each sign-in | WORKS | spec p5/07 |
| Directory sync (SCIM), SAML | Not built, inventory `later`. A leaver in the directory stays active here until someone acts, though they can no longer sign in through it | MISSING | inventory `scim.*`, `identity.saml-sso`; no SCIM route in kn-identity or kn-core |
| Custom domain | API and runbook; no screen of its own | BY HAND | `org-node-domains`; `kn-core/docs/runbooks/custom-domains.md` |
| Email sender | Screen with credentials link and test send | WORKS | `/m/kn-notify/email-relay` |
| Branding | Theme screen and editor; brand name is a setting | WORKS | `/themes`; setting `ui.brand.name` |
| Languages | Formats follow the locale. All packaged text and mail is English; other languages are typed row by row | PARTLY | 2,287 `ui-messages` rows, all `en`; inventory `core.ui-meta.translations` `later` |
| Time zone, currency | Found among about 720 settings, whose categories are technical | PARTLY | `setting-definitions.json`; `/settings` |
| Exchange rates | No own screen; the permission is on no seeded profile | BY HAND | `MANAGE_FX_RATES`; `fx-rates` |
| Working calendar and holidays | **The list screen cannot create, open or edit**: new, edit and detail all point back to the list | PARTLY (defect) | `core.calendars`, `core.calendar-cutoffs` in `ui-views.json`; spec p10/20 status |
| Org structure | Tree, node page, add below from a template | WORKS | `/org/nodes`; spec p9/07 |
| Profiles | Grant matrix and Copy. Built-in profiles cannot change, so adding one permission means copy, then move people | PARTLY | `core-authz/src/profiles.rs`; `/profiles` |
| Invite people | One at a time, 100 an hour by default | WORKS | `/users/new`, `/org/people/invite` |
| Invite or import people in bulk | None: bulk jobs refuse system collections | MISSING | spec p6/09 C6, `bulkCollectionNotAllowed` |

### 2. Bringing in real data

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Load a file | Setup screen: CSV, JSON, XLSX; insert, update, upsert, delete | WORKS | `/bulk-jobs/new`; spec p6/09 |
| Dry run, errors by row | Dry run is rolled back; each row has a result and code; filter and CSV download | WORKS | `/bulk-jobs/:id` |
| External ids, re-running | Upsert on any unique field | WORKS | spec p6/09 C7 |
| Map columns to fields | Header must equal the field's API name; an unknown column refuses the file | MISSING | C8 |
| References between records | The cell must hold the target's **internal id**. Load parents, export their ids, join them into the child file by hand | BY HAND | C8 |
| Keep original dates and authors | System-maintained columns are refused; only the old-product migration keeps them | MISSING | C8; spec p7/03 R11 |
| Attachments | Not in bulk jobs | MISSING | spec p6/09 |
| Load quietly | Every row fires record flows, subscriptions and so their mail. No switch on the job | PARTLY | C20 |
| Large volumes | 10,000 rows by default (limit 100,000), about 100 rows a second, two active jobs | PARTLY: split files | `bulk.max-rows` |
| Undo an import | History rows name the job, but nothing reverses it. Inserted rows can be deleted by a second file | MISSING | C19 |
| Start from a list | No Import button on a list | MISSING | spec p8/26 §4 |
| Move from the old product | Operator CLI. Target must be empty and suspended. Data import built for synthetic sources; converter and files unfinished | UNBUILT SPEC (part) | specs p7/01, p7/03, p7/04 |
| Parallel run, later top-up | Not possible with that tool: one freeze and one cutover | MISSING | spec p7/03; p7/01 R20, R21 |

### 3. Joiner, mover, leaver

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Joiner | Create the user (profile on the form), invitation goes out by itself; add a node assignment if needed | WORKS | spec p2/17 R7; `/org/people` |
| Mover | Change the root profile on the user, or the node assignment. Applies at the next request | WORKS, in two places | spec p9/02 R31 |
| Leaver: shut the door | Set status Inactive: sessions, grants and tokens end, sockets close | WORKS | spec p10/14 R32 |
| Leaver: flows that run as them | **Fail at the next event** with `Flow.RunAsInactive`. Nothing warns before, nobody is told after | MISSING (joint) | `core-flow-runs/src/events.rs:28`; no run-as check in `core-authz/src/users.rs` |
| Leaver: scheduled jobs | A job with a user run-as needs an active user | MISSING (joint) | same |
| Leaver: approvals waiting for them | No reassign or delegate. An admin may only recall or cancel | MISSING | spec p3/11 §4, D3 |
| Leaver: next approver in a chain | The previous approver's decision is refused, `409 APPROVER_UNAVAILABLE` | MISSING (joint) | `core-approvals/src/steps.rs:23` |
| Leaver: owned records | Edit an owner field one by one, or with an admin-defined selection action | BY HAND | spec p8/26 |
| Leaver: reports | Transfer through an API; their schedules pause | PARTLY | `/api/report-transfers`; spec p11/06 R16 |

One action or ten? **One to lock the account; five or six more to keep the business running**, and no list of what those are.

### 4. "Why can't this person see or do X?"

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Explain a denial | None. An administrator reads profile, assignment, node, field grants and record rules separately | MISSING | inventory permission-tester `later` |
| Preview as a profile | Planned for Phase 8; no phase 8 slice specifies it | UNBUILT SPEC | `ROADMAP.md:296`, `:1042`; `specs/p2/README.md:288` |
| Act as the person | Built: read-only by default, reason, banner, audit, mail to the person. **Off by default, on no seeded profile, and not on the user's page** (user menu, typed email) | PARTLY | spec p10/14 R38 on; `StartImpersonationDialog.tsx`; `identity.impersonation.enabled` |
| Share one record | Not built. `MANAGE_SHARING` and `MANAGE_GROUPS` are on System Administrator but gate nothing I found | MISSING | inventory record-shares, groups; only tests and seeds name them |

### 5. Daily operations

| What to look at | Where | Told about it? | Fix on screen? |
|---|---|---|---|
| Failed flows | `/flow-runs` | No | Yes: retry whole or from failure, cancel (`FlowRun.tsx:217`) |
| Failed scheduled jobs | `/scheduled-jobs`, last status | No | Runs on the job's page |
| Imports | `/bulk-jobs` | No | Results only |
| Bounced addresses | `/email-suppressions` | No | Yes |
| Mail that failed | API only (`/api/notify/email-messages`, `/deliveries`) | No | No screen |
| Connector failures | `/connectors`, Request log | No | No: a row opens the same list |
| Module trouble | `/setup/modules` | An event can start a flow | Yes: dead-letter replay |
| Quota use | `/quotas` | No warning found | Limits only |
| AI spend | `/llm` Calls, cost per call | No total on screen | No: a row opens the same list |
| Expiring credentials | No expiry field on a credential | No | No |
| Certificates, signing keys | Renewed by seeded jobs | Operator only | Not needed |
| Scheduled reports | `/app/reports/schedules` | **Yes: the owner is told** | Yes |
| Slow requests, errors | `/m/kn-observability/*` | No | Not applicable |

Verdict: **MISSING** as one place. An administrator cannot build it either: 26 of 281 event types can start a flow, and flow-run, job-run
and bulk-job failures are not among them; `flow-runs`, `job-runs`, `bulk-jobs` have no `flowAccess`, so a record trigger is refused too.
(`connector-request.updated` and `.completed`, `tenant-module.degraded` and `report.delivery-failed` can.)

### 6. Data stewardship

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Find and fix | Lists, filters, saved views, inline edit, export to CSV or JSON | WORKS | RecordList, RecordDetail |
| Change many | An action an administrator defined first, or a file | WORKS | spec p8/26 |
| Delete many | By file only (a decision) | WORKS | spec p8/26 Q5 |
| History of a record | Tab on the record, but tracking is **off by default** per collection | PARTLY | spec p2/30 R1; `RecordHistory.tsx` |
| Put back an old version | Ordinary data records answer `404`. Open only to collections with defined values | MISSING | `core-api/src/records.rs:3328` |
| Restore a deleted record | None. With history on, the last version is kept and readable by API | MISSING | `/api/{collection}/_history`; no screen calls it |
| Undo a mass change | None | MISSING | as above |
| Duplicates | Unique constraints prevent; no find or merge | MISSING | inventory dedup-merge `later` |
| Erasure request | Plan, grace period, hold checks, report. No Confirm button on the page: set status and the count as fields | PARTLY | spec p10/08 R23; view `core.erasure-requests.detail` |
| Why an erasure is partial | Per-record outcomes by API only | PARTLY | `/api/erasure-requests/{id}/items` |
| Retention and erasure rules | Screens exist; list rows link to **routes that do not exist** | PARTLY (defect) | `core.retention-policies.detail`, `core.erasure-rules.detail` |
| Legal hold | Place, release, block deletes | WORKS | spec p10/08 R28 to R32 |
| Retention really deletes | Most retention jobs ship in **count-only mode** until someone turns each on | PARTLY | `*.retention.dry-run` default true, `retention.policies.dry-run` included |
| Export everything | Per list, 50,000 rows by default. No whole-tenant export found | MISSING | `data-export.max-rows`; inventory data-export |

### 7. Compliance

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Search the audit | Filters by category, severity, event, person; the seeded screen has no date filter | PARTLY | `/security-audit` |
| Setup changes, sign-ins | Own screens | WORKS | `/setup-audit`, `/login-history` |
| Prove the log was not altered; give it to an auditor | Built with offline check in the CLI. No screen, and `VIEW_AUDIT` is on no seeded profile | BY HAND | spec p10/19 R34, R36; `kn-core/docs/audit.md` |
| Who holds permission X? | Open each profile, then list people by profile, then assignments node by node | BY HAND | no endpoint found ("access review", "effective permission") |
| Periodic access review | None | MISSING | same |

### 8. Delegated administration

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| A manager runs their node | People, invite, nodes below, assignments, with a ceiling on profiles they may give | WORKS | spec p9/07 |
| Node branding | The spec names a page; it is not seeded | UNBUILT SPEC | p9/07 R34 `core.org.branding` |
| Suspend or offboard a node | Status by field; offboarding by API only | PARTLY | `org-node-offboardings`; no view |
| A partner | The same as a manager: a node with its own people | WORKS | spec p9/07 |
| A customer portal administrator | A node administrator; no portal-side page for it | PARTLY | specs p5/10, p9/07 |
| Portal start page | A heading and nothing else; its profile may read nothing until granted | PARTLY | view `core.portal.home`; `Portal User` profile |

### 9. Notifications and templates

| Step | How today | Verdict | Evidence |
|---|---|---|---|
| Change a mail's wording | Generic config editor. No menu entry of its own | BY HAND | `/config/message-templates`; 26 packaged templates, `en` only |
| Preview, test send | No rendered preview found; test send exists only for the relay's own test mail | MISSING | `kn.email-test-send` |
| Who gets what | Categories, preferences and quiet hours exist as data and API. No preferences screen | PARTLY | spec p8/27 §4 |
| Tell a person a task is theirs | Packaged flow and notice | WORKS | flow `core-record-entry-assigned` |
| Tell an approver | **Nothing is sent.** A flow cannot fill the gap: `approval-assignments` has no `flowAccess`, and `approval-requests` does not hold the approver | MISSING (joint) | no approval template in kn-notify; specs p3/11, p3/12 |

### 10. The end user's day

| Need | How today | Verdict |
|---|---|---|
| Home, search, lists, saved views, boards, calendars, notes, files, documents | Present on web and the Apple app | WORKS |
| Approvals | `/app/approvals`, a menu count, Home "Waiting on me" | WORKS, if they look |
| My tasks | `/app/tasks` exists, in **no seeded menu** and not on Home | PARTLY |
| Bell and inbox | Present; only what something chose to send | WORKS |
| Out of office, pass an approval on | None | MISSING |
| Due reminders, mentions, comment threads | None; spec p8/25 left them out | MISSING |
| Follow a record | None (searched "follow", "watch", "subscribe") | MISSING |
| Help or guidance | No help route, content type or component found | MISSING |
| Export or act on many | System Administrator only by default, and built-in profiles cannot change | PARTLY |
| Own language | Formats only | PARTLY |
| Push in the browser, offline | None; offline is `later`, spec p8/27 R17 rules out web push | MISSING, accepted |

## (c) Ranked gaps

No gap is a certain BLOCKER for every customer. Gap 1 is one for any customer that runs approvals, gap 3 for any whose data has related records and no old-product source.

| # | Gap | Importance | Smallest fix | Size | Security path | Confidence |
|---|---|---|---|---|---|---|
| 1 | **Approvals stall in silence.** Approver not told; no reassign, delegate or escalation; an unavailable next approver blocks the one before | SERIOUS | Package an `approval` notice the way task assignment has one. Let an approvals administrator reassign a pending assignment, audited. Delegation later | M | LIKELY yes | VERIFIED |
| 2 | **No one is told that something failed**, and there is no single place to look | SERIOUS | One notice category `operations`, sent for failed flow run, job run, import, connector and quota near its limit, grouped so one fault is one notice. Make those events usable by flows. A "Needs attention" section on Setup home from the existing lists with status filters | M | LIKELY yes (kn-notify) | VERIFIED |
| 3 | **Imports cannot link records, map columns or load people** | SERIOUS | Accept a `reference.uniqueField` header, resolved in the importer's own scope. A mapping step on the form, saved with the job. A bulk invite that uses the normal invite path per row | M | LIKELY yes | VERIFIED |
| 4 | **A leaver breaks automation quietly** | SERIOUS | A "Before you deactivate" panel on the user page: flows, jobs, approvals, reports and nodes that depend on them, each with a link or reassign. Mostly existing reads | M | yes | VERIFIED |
| 5 | **No restore of a deleted or wrongly changed record** | SERIOUS | Open the existing revert to data collections with history, through the normal write path; add restore from the last kept version. Offer history as on in the collection wizard. Undo of an import can reuse the job's history rows | M to L | LIKELY yes | VERIFIED |
| 6 | **No answer to "why can't they?"** | SERIOUS | Add "Open as this person" to the user page and a clear switch for the feature. Then an Access panel: profile, node, and which rule refuses a chosen collection or record. The planned tester needs a spec or a decision to drop it | S, then M | yes | VERIFIED |
| 7 | **Finished engines with no screen**: audit export and verify, custom domains, mail log, node offboarding, erasure outcomes and Confirm, mail wording with preview, notification preferences | SERIOUS for audit, mail log and wording; ROUGH for the rest | Seeded views over existing APIs; a preview call for templates | S each, M for preview | some | VERIFIED |
| 8 | **Powerful permissions nobody holds and nobody can list.** `VIEW_AUDIT`, impersonation and others are on no seeded profile; no "who holds this" | SERIOUS for an audited customer | One read, "people who hold permission X", shown on Profiles and exportable. Seed an "Auditor" profile with `VIEW_AUDIT` | M | yes | VERIFIED |
| 9 | **Broken seeded screens.** Calendars cannot create or edit; connector request and AI call rows open their own list; two erasure lists link to missing routes | SERIOUS for calendars, else ROUGH | Seed the missing views, and a test that each route a seeded view names exists and a detail route is not the list | S | no | VERIFIED from data, not in a browser |
| 10 | **Retention counts but does not delete** until each switch is turned on, and no screen says so | SERIOUS for privacy promises | Keep the safe default. Show "counting only" on the Erasure and retention page with one action to arm | S | LIKELY yes | VERIFIED (defaults), LIKELY (no screen says so) |
| 11 | **Quiet load.** An import fires flows and mail for every row | ROUGH; SERIOUS for a first load | Document pausing flows first; then a job option, held by its own permission, that skips record-triggered flows only | S | yes | VERIFIED |
| 12 | **No first-run guide** | ROUGH | A checklist block on Setup home whose ticks come from real state (sender set, sign-in chosen, people invited) | S | no | VERIFIED |
| 13 | **Settings list is for engineers**: about 720 entries by technical category | ROUGH | Put the 20 or so business settings on the page of their job; leave the full list under Developer | S | no | VERIFIED |
| 14 | My tasks in no menu; two people screens; empty portal home; export only for administrators | ROUGH | Seed the menu item; merge the two people lists; seed a starter portal home; a seeded "Power user" profile | S each | no, except the profile | VERIFIED |
| 15 | Packaged text and mail are English only | ROUGH, or SERIOUS by customer | Import and export of messages and templates as one file per language | M | no | VERIFIED |
| 16 | Credentials carry no expiry date | ROUGH | An optional date, and a notice through gap 2 | S | yes (vault) | VERIFIED |

### Accept and only document

- **SCIM and SAML** until a customer needs them. Say plainly that creation at first sign-in covers joiners and not leavers.
- **Parallel run** from the old product: one rehearsed cutover is simpler than two-way sync.
- **Free-form mass edit**, **bulk delete from a list**: decided; the defined actions are safer.
- **Merge of duplicates**, **mentions**, **follow a record**, **offline**, **web push**: leave out until asked for.
- **Original dates and authors** on ordinary imports: use ordinary fields for them.
- **Inert permissions** `MANAGE_GROUPS`, `MANAGE_SHARING`, `MANAGE_DELEGATED_ADMINS`: remove from the seeds rather than build for them.

### Should the screens be redesigned around use cases?

Yes in layout, no in machinery. Keep generated lists and forms; change what is grouped and what the first page says.

| Area | What goes there, mostly existing views |
|---|---|
| Setup home | Needs attention (gap 2), the checklist until done (12), search, recent |
| People and access | One people list, profiles, org tree, sign-in, "who holds", a person's page with Access and Before you deactivate |
| Data | Collections, import, export, calendars, currencies, history and restore |
| Automation | Flows and their runs, schedules and their runs, approvals, connectors with their log |
| Messages | Sender, wording with preview, who gets what, mail log, suppressed addresses |
| Look and pages | Themes, menus, views, domains |
| Compliance | Audit and its export, erasure, retention, holds, access review |
| Developer | Environments, modules, resource browser, config dictionary, all settings |

The person's page matters most: five of the ten journeys pass through it.

## (d) Complete: do not touch

- Sign-in methods, MFA rules, password policy, OIDC providers, creation at first sign-in.
- Org tree and node administration with its profile ceiling.
- The bulk job engine: dry run, results by row, upsert on a unique field. Extend its input only.
- Flow run page with retry from the failed step; module page with dead-letter replay.
- Audit chain, its export and the offline check; erasure and legal hold engines; impersonation engine.
- Scheduled reports telling their owner why they stopped: **the pattern to copy for gap 2**. Task assignment notice: **the pattern for gap 1**.
- Home, inbox, search, saved views, list export, defined selection actions.

## (e) Not looked at, or not certain

- Nothing was seen in a browser. Screen defects come from the seeded data and the components that read it.
- Whether inline edit really allows an erasure to be confirmed from its page: LIKELY from the component, not tried.
- The CLI for records: its help and verbs were only skimmed. I saw `users invite`, `reset-password`, `claim-link`, `sign-ins`, and no file import.
- Tenant deletion and a whole-tenant export at the end of a contract: a short search only.
- Whether node offboarding's export could serve as an auditor's export.
- Security paths in the table are my reading of the list in `CLAUDE.md`, not a check of each file; where marked LIKELY the files are not chosen yet.
- The Apple app beyond its existence; Android; accessibility; performance with many records.
- Other reviewers' reports were not read, so overlaps are possible.
