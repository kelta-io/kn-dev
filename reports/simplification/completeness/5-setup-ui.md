# 5. The Setup area as a product

Read at `origin/main` 5700f045f (2027-01-01). Read only: nothing was built, run or clicked. Counts come from scripts over the seeded rows in
`kn-core/metadata/system/records/` (`ui-routes.json`, `ui-views.json`, `ui-setup-categories.json`) and `metadata/system/collections/`.
"REC" below is that `records/` directory; "SETUP" is `kn-shell/mfe/setup/src/`. Screen and hop counts in §2 are read from the seeds, not observed.

> **Added by the lead reviewer, seen on a local stack.** D1 and D2 are confirmed on screen: a new lifecycle, approval process and connector
> ask for names and structured values in text boxes, with labels such as `displayName`; New on Calendars links to the same page. Also seen:
> "Request" and "Endpoint requests" on the Setup page are dead links.

## (a) Answer in short

1. **The owner is right, and the numbers say so.** Of 50 core menu entries, 29 (58%) are organized by table: 15 are one collection, 7 are tabs of 2–4
   collections, 7 are one collection with a good purpose-built editor. 12 are tools over a service. Only 9 are shaped around a job.
2. **The worst part is the generated form, not the menu.** It draws a choice ("confidential / public"), a reference ("which credential") and most
   structured values as an empty text box or raw JSON. The admin must know the words. 37 of the 42 JSON fields on the 17 generated editors are raw JSON.
3. **22 configurable things have no menu entry at all**, among them mail wording, shared picklists, decision tables, metrics, record buttons,
   notification categories, org node types and custom domains. They are reachable only through "Data dictionary" or "Resource browser".
4. **Yes, redesign, but as seeded views, not new code.** The org node page and the collection page already prove the workspace pattern with existing
   blocks. The "where used" answer already exists as an API. Most of the work is data that reaches every unedited tenant on upgrade.
5. **Order: repair the generated form and the dead buttons first** (small, helps every screen), then prove workspaces on two areas: Objects and Integrations.

## (b) Inventory: every menu entry, in order

Shape: **T1** one collection = one list + one form · **T2** tabs of such lists · **T3** one collection, purpose-built editor · **W** a workspace or job that
joins several things · **S** a tool over a service, not a collection. "gen" = `kn.config-editor` or `kn.record-form`. Menu order is category `sortOrder`, then entry `sortOrder`.

| # | Category | Entry | Route | Built from | Behind it | Shape |
|---|---|---|---|---|---|---|
| 1 | Data model | Collections | `/collections` | list → `kn.collection-header` + `kn.field-list-editor`; create is a 4-step wizard | collections, fields, validation-rules, ui-slot-assignments | W (partly) |
| 2 | | Resource browser | `/resources` | `kn.collection-cards` → generic list/form of any collection | all | S |
| 3 | | Data dictionary | `/config-dictionary` | `kn.config-dictionary` → `/config/:collection` | all config types | S |
| 4 | | Search | `/setup/search` | `kn.search-settings` | index coverage | S |
| 5 | | Analytics extraction | `/analytics` | 3 tabs; gen | analytics-schemas, -columns, -schema-changes | T2 |
| 6 | | Packages | `/setup/packages` | `kn.packages` | config plan, apply, export | W |
| 7 | | Git | `/config-git` | `kn.config-git` | settings, credentials, pushes, drift job | W |
| 8 | | Seal rules | `/seal-rules` | gen | seal-rules | T1 |
| 9 | | Lifecycles | `/lifecycles` | gen | lifecycles | T1 |
| 10 | | Snapshot specs | `/snapshot-specs` | gen | snapshot-specs | T1 |
| 11 | Administration | Users | `/users` | list, form, detail with 8 actions | users | T1 |
| 12 | | Password policy | `/password-policy` | `kn.settings` | one settings category | S |
| 13 | | Profiles | `/profiles` | list → 3 permission matrices | profiles + 3 permission collections | W |
| 14 | | Sign-in methods | `/auth-methods` | gen | auth-methods | T1 |
| 15 | | Connected apps | `/connected-apps` | gen + secrets, grants | connected-apps | T1 |
| 16 | | OIDC providers | `/oidc-providers` | gen | oidc-providers | T1 |
| 17 | | Email domains | `/email-domains` | gen | org-node-email-domains | T1 |
| 18 | | Erasure and retention | `/erasure` | 4 tabs; gen | erasure-requests, legal-holds, retention-policies, erasure-rules | T2 |
| 19 | | Credentials | `/credentials` | `kn.credential-editor` | credentials | T3 |
| 20 | | Setup audit trail | `/setup-audit` | `kn.config-audit` | record versions | S |
| 21 | | Security audit log | `/security-audit` | list | audit-events | T1 |
| 22 | | Settings | `/settings` | `kn.settings` | 722 definitions, 349 allow a tenant value | S |
| 23 | | Reporting | `/reporting` | `kn.reporting-setup` | permissions + settings | W |
| 24 | | Quotas | `/quotas` | `kn.quotas` | usage and limits | S |
| 25 | | Sign-in history | `/login-history` | list | audit-events (again) | T1 |
| 26 | | Email suppressions | `/email-suppressions` | list | email-suppressions | T1 |
| 27 | | Tenants | `/tenants` | `kn.tenants` | platform operator | S |
| 28 | | Platform credentials | `/platform-credentials` | `kn.platform-credentials` | platform operator | S |
| 29 | | Analytics grants | `/analytics/grants` | `kn.analytics-grants` | platform operator | S |
| 30 | Your organization | People | `/org/people` | list → person + assignments; invite form | users, org-assignments | W |
| 31 | | Nodes | `/org/nodes` | tree → node page with tabs Usage, Below, People, Add below | org-nodes, usage, assignments | W |
| 32 | User interface | Views | `/views` | `kn.view-builder` | ui-views | T3 |
| 33 | | Routes & Navigation | `/routes` | 2 tabs; gen, `kn.menu-tree` | ui-routes, ui-menus | T2 |
| 34 | | Themes | `/themes` | `kn.theme-editor` | ui-themes | T3 |
| 35 | | Document templates | `/document-templates` | designer | document-templates | T3 |
| 36 | | Form templates | `/form-templates` | designer | form-templates | T3 |
| 37 | | Components | `/components` | list → spec + used by | components | T1 (read only) |
| 38 | | View templates | `/view-templates` | list → resource form (JSON definition) | ui-view-templates | T1 |
| 39 | | Recovery | `/recovery` | `kn.admin-changes` | packaged UI rows | S |
| 40 | Automation | Flows | `/flows` | `kn.flow-designer` | flows | T3 |
| 41 | | Flow runs | `/flow-runs` | `kn.flow-run` | flow-runs, steps | T3 |
| 42 | | APIs | `/apis` | 2 tabs; gen | apis, egress-hosts | T2 |
| 43 | | Scheduled jobs | `/scheduled-jobs` | gen + `kn.job-runs` | scheduled-jobs | T1 |
| 44 | | Connectors | `/connectors` | 3 tabs; gen + test | connectors, connector-requests, connector-events | T2 |
| 45 | | LLM | `/llm` | 3 tabs; gen | llm-models, llm-prompts, llm-calls | T2 |
| 46 | | Calendars | `/calendars` | 4 tabs, **no editor** | calendars, -rules, -days, period-schedules | T2 |
| 47 | | Approval processes | `/approvals` | gen | approval-processes | T1 |
| 48 | Environments | Sandboxes | `/sandboxes` | `kn.sandboxes` | sandboxes, plans | W |
| 49 | Extensions | Modules | `/setup/modules` | tabs; module page with overview, settings, package, activity | tenant-modules, applies, tasks, dead letters | W |
| 50 | | Module registry | `/module-registry` | `kn.module-versions` | platform operator | S |

Counts: T1 15, T2 7, T3 7, W 9, S 12. **T1+T2+T3 = 29.** Modules add 8 more: Email relay, Public media review (Administration) and 6 Monitoring pages
(Overview, Performance, Errors, Logs, Requests, Platform analytics health). So a full install shows **58 entries in 8 categories, 21 of them under Administration.**

More evidence: 142 setup routes; **41 open the generated editor**. Of 53 record lists in setup views, 6 use a fixed filter, so almost none shows "the X of this Y".
This was partly a decision, not neglect: p2/19 D2 chose one parameterized editor and "per-type setup-hub entries are not generated"; p2/41 D2 chose one view per route.
Both are sound plumbing. Nobody then designed the front of the house. p8/36 (Workbench) calmed the frame, the hub and the field list, and did not regroup.

## (c) Fifteen tasks on main

"Screens" counts distinct pages, a list and its form as two. "Saves" counts separate records the person must create or change. Setup home is not counted.

| # | Task | Path today | Screens | Saves | Must know | Verdict |
|---|---|---|---|---|---|---|
| 1 | New object with fields, form, list, menu, permissions | Collections → wizard (basics, fields, profile access, review) → object page. Default form and list are generated and the app menu lists it by itself (menu item `source: collections`). Custom page or form: Record page → builder → publish → assign. Shared list view: in the app list | 3 basic; about 8 with custom page, form, list | 1 basic; 6 full | API name | **WORKS**, the best journey in Setup |
| 2 | Build an approval on it | Object page (add status and approver fields) → Approval processes → New | 3–4 | 2–3 | collection's API name typed; `LOCKED`/`ADMIN_ONLY` typed; approver's email; no link from the object; no test | PARTLY |
| 3 | Single sign-on | Credentials → New (type OIDC client) · OIDC providers → New · Sign-in methods → New · (Email domains → New → verify) | 6–9 | 3–4 | issuer and client id typed twice, byte for byte; credential and provider names retyped; `verified-email`, `claim`, `oidc` typed; `userTypes` and `scopes` as JSON arrays; no field shows the redirect address to register at the provider | PARTLY |
| 4 | Connect an API, use it in a flow | APIs → Approved hosts → New · Credentials → New → Test · APIs → New · Flows → design → test | 8 | 4 | operations are one JSON document; credential name; order of the four steps (host first) | PARTLY |
| 5 | Change a mail's wording and test it | Data dictionary → find "message-templates" → list → form with HTML source and a JSON `variables` schema. Test: there is none for this template; Email relay's test sends `notify.relay_test` | 3 + 1 | 1 per language | that mails live in the Data dictionary; the template key; HTML | BY HAND |
| 6 | Give a team access to one object | Profiles → profile → Object permissions → tick → Save, once per profile | 2 per profile | 1 per profile | which profile the team has. The object page does not show who has access after the wizard | PARTLY |
| 7 | Put a page on Home or in the menu | Views → New → builder → publish → Add a route → route form → Routes & Navigation → Menus tab → menu editor. Home: also show system views → edit `core.home`, or Settings → `ui.home.route` | 6–7 | 3 | route name must start `tenant.`; path; `app`/`setup` typed; permissions as JSON; route name for Home | PARTLY |
| 8 | Import a file | App → Data → Bulk jobs → New, with a dry run → results | 3 | 1 | operation, match field, API field names as the header row. Not mentioned on the object page or the list | WORKS, hard to find |
| 9 | Portal for customers | Profile "Portal User" → access · Sign-in methods → New (`magic-link`) · Views + Routes (area `portal`) · Theme · Users → New portal user → invite | about 10 | 5+ | that these five belong together; `["PORTAL"]` as JSON; that `userType` decides | BY HAND |
| 10 | Schedule a report | App → Reports → report → Schedule | 3 | 1 | nothing | WORKS |
| 11 | Picklist value used in three places | If the list is shared: Data dictionary → Global picklists → item. If each field has its own values: three objects, three field panels | 3, or 6 | 1, or 3 | that shared lists exist. Attaching one means **typing its name** (`core/PicklistEditor.tsx:41-46`) | PARTLY |
| 12 | Promote config to production | Git: connect once, save, merge, then apply outside the UI. Or Packages: export here, sign in there, pick file, plan, apply | 2 per environment | 1 per environment | which items belong to the change: nothing lists "what I changed since the last release" | PARTLY |
| 13 | Find why a flow failed | Flow runs → filter Failed → run → step input, output, error | 2 | 0 | If a connector or a model call is the cause: another menu, filter by hand, and **the request rows do not open** | WORKS for the flow, PARTLY beyond |
| 14 | Onboard an employee | Users → New → detail → Invite; with an org tree: People → Invite (one request), or person → New assignment | 3–5, or 2 | 1–3 | which of two menus: "Users" and "People" are the same collection with different pages | PARTLY |
| 15 | Rotate a credential | Credentials → item → new secret → Save → Test | 2 | 1 | nothing. What uses it is not shown; there is no age or expiry | WORKS |

Score: 5 WORKS, 8 PARTLY, 2 BY HAND. **The five that work are the ones someone designed** (wizard, credential editor, run viewer, report schedule, bulk job).

## (d) Defects found on the way (fix whatever is decided)

| # | Defect | Evidence | Confidence |
|---|---|---|---|
| D1 | **The generated editor draws an enum and a by-name reference as a text box.** p8/22 fixed this in the shared core's form, but `kn.config-editor` still uses the older React `RecordForm`, whose `STRING` renderer is always text. At least 12 choices and 10 references on the 17 generated editors (connected-app type, provider link rule, connector kind, approval locking, credential, connector API, prompt model, scheduled job type) | `SETUP/blocks/config/ConfigEditor.tsx` imports `RecordForm`; `kn-sdk-web/packages/blocks/src/hooks.ts:62-68`, `FieldControl.tsx` has no `enum` case; spec p8/22 §1 | VERIFIED by reading; not clicked |
| D2 | **Calendars cannot be edited from its screen.** New and every row of all four tabs (and the cutoffs page) link to the page itself. The cutoffs page is in no menu | `REC/ui-views.json` `core.calendars`, `core.calendar-cutoffs`: `detail`, `new` and `edit` are the list's own route; `RecordList.tsx:313-437` still draws New. The only editor is Resource browser | VERIFIED by reading |
| D3 | Connector request log, orphan events and LLM calls: a row opens its own list, so request, response and error are not visible here | same file, `core.connectors`, `core.llm-models` | VERIFIED by reading |
| D4 | **Help text is written for us, not for admins.** 778 of 810 fields on writable system collections have a description (good), and it is served as the form's help. 187 cite a spec or rule ("kn-dev spec p3/11 C5, D4") | `core-metadata/src/loader.rs:364`, `collection_schema.rs:867`, `FieldControl.tsx:143` | VERIFIED |
| D5 | Setup tabs are not in the address: a refresh or a shared link loses the tab; at most 4 tabs | `SETUP/blocks/routes/SetupTabs.tsx` | VERIFIED |
| D6 | No system collection uses conditional fields, so the sign-in method form shows `provider` for a password method, and the connector form shows 18 fields of two kinds at once | no `applicableWhen` in `metadata/system/collections/` | VERIFIED |

## (e) Features Setup cannot reach, or reaches only as JSON

**No menu entry, and no screen of their own** (only Data dictionary for config types, only Resource browser for data):

| Thing | What it stops | Importance |
|---|---|---|
| `message-templates`, `notification-categories`, `channel-providers` | wording, languages and channels of every mail | SERIOUS |
| `global-picklists` | shared values; has a good value editor nobody finds | SERIOUS |
| `ui-record-actions` | buttons on a record page | SERIOUS |
| `decision-tables` | rules as a table: inputs, outputs and tests are raw JSON. p10/05 R36's grid and Run button (`decision-rows`) are not built | SERIOUS |
| `metrics` | one definition of a number; the report builder can save one, Setup cannot list them | ROUGH |
| `org-node-types`, `org-node-templates`, `org-node-domains`, `node-quotas`, `member-quotas` | the org tree's own rules, custom domains, limits per customer | SERIOUS for a provider |
| `field-definitions`, `field-definition-sets`, `reach-relations` | fields added per customer; reach through a relationship | SERIOUS where used |
| `currencies`, `fx-rates`, `erasure-reasons`, `flow-tools`, `ui-hierarchies`, `ui-messages`, `ui-setup-categories` | reference data, wording of the UI | ROUGH |
| Logs without a screen: `data-snapshots`, `calculation-runs`, `record-transitions`, `org-node-offboardings`, `llm-recordings` | seeing what ran | ROUGH |

Searched: routes, views, menus, `SETUP`, `kn-shell/src`, `@kn/blocks`, and the package rows of kn-notify, kn-files and kn-observability.

**Only raw JSON where a screen exists:** `apis.operations`; seven parts of a connector; `connected-apps` grant types, redirect URIs, scopes, permissions; provider `scopes` and
`provisioning`; sign-in method `userTypes`, `profiles`; lifecycle `states` and `createStates`; analytics `views` and `policy`; job `parameters`; model and prompt parameters; all four
parts of a snapshot spec. **Twelve of the 37 already have a published JSON Schema**, and `JsonSchemaForm` can draw lists and choices. The editor uses it only when a value names a field or holds
a formula (`SETUP/core/schemaFields.tsx:84-117`). Widening that one test is the cheapest large win here. The other 25 first need a schema in `kn-protocol`.

**Shared UI features and whether Setup uses them** (138 setup views, by component key):

| Feature | In Setup? |
|---|---|
| Workbench sidebar and plain hub (p8/36) | yes |
| Record page slots (header, body, tabs) | **one page**: the org node. It is the best-organized page in Setup |
| Field binder (p8/40) | yes, inside builders and schema-drawn fields |
| Split list, drawer, pager, record peek, related list, nested create | no |
| Page templates (p8/33) | offered to builders for app views; no setup view starts from one |
| Saved views, board modes | no: no setup list sets `views` |
| Selection and mass edit | no; config lists are kept plain on purpose (p8/26 §4) |
| Charts, stats, Home, recents as views | no. Only Monitoring uses charts. `kn.setup-stats` was dropped from the hub |
| Notices (`kn.alert`), empty state with a next step, conditional blocks, `visibleWhen` | no: 0 views |
| Reactive forms (live derived values), side summary | no |
| `kn.wizard` (generic) | no; the collection wizard is its own block |

## (f) Proposed structure

Eight areas named for what people do, then Advanced. Categories and `setupCategory` are rows, so the menu itself is data.

| Area | Landing page shows | Workspace |
|---|---|---|
| **Objects** | your objects with record count, last change, "no one has access", "no list" | **Object** |
| **People & access** | people, pending invitations, profiles, sign-in state | **Person**, **Profile**, **Sign-in** |
| **Automation** | flows with last result and failures this week; approvals waiting; next jobs | **Flow** |
| **Pages & look** | pages by where they appear (Home, menu, portal), menu, theme | **Page** (the builder) |
| **Messages & documents** | mails by event, notification categories, PDF and form templates, relay health, suppressions | **Message** |
| **Integrations & apps** | each connection with health and last call; connected apps; modules with updates | **Integration**, **App** |
| **Environments & releases** | this environment's version, drift, changes not in git, sandboxes, past applies | **Release** |
| **Health & compliance** | failures, quotas near the limit, audit, erasure and retention, monitoring | — |
| **Advanced** | every plain list, dictionary, settings by key | generated lists |

For node admins "Your organization" stays as it is (nine routes carry `nodeAdmin`). Operator pages move to a **Platform** area shown only with `MANAGE_TENANTS`.

**Workspaces**

| Workspace | Tabs (source) | Exists / needs |
|---|---|---|
| **Object** | Overview · Fields & rules (`kn.field-list-editor`) · Pages & forms (`kn.collection-pages`) · Lists (`list-views`) · Process (`lifecycles`, `approval-processes`) · Automation (flows that name it, `ui-record-actions`) · Access (who may do what) · Protection (seal, retention, erasure) · Used by · History | Blocks for tabs 2, 3 and Used by exist. Thirteen system collections already refer to a collection, so filtered lists are data. **Needs:** the access matrix by object (`kn.grant-matrix` is by profile), history of one item |
| **Person** | Profile and status · Places they work · Sign-in and devices · Activity | All blocks exist on two pages (`core.users.detail`, `core.org.people.detail`); merge. Needs "what can this person do, and why" |
| **Sign-in** | How people sign in (ordered methods) · Providers · Domains · Password and MFA · History | All exist as five menus. Needs one guided "Add a provider" that saves credential, provider and method |
| **Flow** | Design · Runs · Schedule · Used by · History | Designer exists and already knows `runsRoute`; runs as a fixed-filter list |
| **Integration** | Overview and health · Address and host approval · Secret · Operations · Calls · Inbound · Used by flows | Parts exist in 4 menus (APIs, hosts, credentials, connectors). Needs an operations editor in place of JSON |
| **App (module)** | as `core.modules.detail` today | **Keep.** Already a workspace |
| **Release** | Changes since last release · Plan · Applies · Drift · Sandboxes | Git, Packages, Sandboxes exist apart. Needs "changed since" and a release record (other reviewers cover the process) |

**Where every screen goes**

| Fate | Screens |
|---|---|
| Kept as they are | Modules; Nodes, People (node admins); Views, Themes, Document and Form templates, Flow designer and run viewer (the editors); Packages and Git (inside Releases); Reporting; Quotas; Setup audit; Monitoring pages |
| Merged as tabs | Lifecycles, Approval processes, Seal rules, validation rules, record pages, list views → **Object** · Users + People → **Person** · Sign-in methods, OIDC providers, Email domains, Password policy, Sign-in history → **Sign-in** · APIs, hosts, Connectors, Credentials → **Integration** · Flow runs, Scheduled jobs → **Flow** and the Automation landing page · Email relay, Email suppressions, mail templates → **Messages** · Routes & Navigation → **Pages** · Sandboxes → **Releases** · Erasure and retention → **Health & compliance**, its rules also on **Object** |
| Given a place for the first time | mail templates, notification categories, shared picklists (Objects), decision tables (Automation), metrics (Messages & documents, beside reports), record buttons (Object), node types, domains and quotas (Nodes) |
| To Advanced | Resource browser, Data dictionary, Search index, Analytics extraction, Snapshot specs, Components, View templates, LLM models and prompts, Calendars, Settings by key, Recovery |
| To Platform | Tenants, Platform credentials, Analytics grants, Module registry |
| Removed | the redirect `core.slot-assignments`. Nothing else: the list routes stay, so links, experts and existing acceptance cases keep working |

### Wireframes

Object workspace (`/collections/:id`):

```
Objects > Invoice                         [Open in app] [Edit] [More v]
invoice  ·  Active  ·  12,410 records  ·  changed 2 days ago by A. Admin
----------------------------------------------------------------------
Overview | Fields & rules | Pages | Lists | Process | Automation | Access | Used by | History
----------------------------------------------------------------------
NEEDS ATTENTION                        WHAT HAPPENS TO AN INVOICE
! Portal profile can edit,             draft -> submitted -> approved -> paid
  but sees no form  [Fix]              Approval: Over 5,000 (2 steps) [Open]
                                       On submit: flow "Notify finance" [ok]
WHO CAN USE IT                         WHERE IT APPEARS
  Accounting   read create edit        Menu: Data > Invoices
  Manager      read                    Page: Invoice detail (everyone)
  Portal       read edit               Report: Open invoices (2 schedules)
[+ Add field] [+ Add approval] [+ Add automation] [Import records]
```

Setup home (`/setup`):

```
Setup                    [ Search settings, objects, flows, mails, people...  ]
NEEDS ATTENTION                          RECENTLY CHANGED
! 3 flow runs failed today   [See]       Invoice / field "dueDate"   you, 10:42
! Payroll API: secret refused [Fix]      Flow "Notify finance"       B, yesterday
! 7 changes are not in git   [Review]    Theme "Main"                B, Monday
I WANT TO...
  Add an object          Connect a system       Add people
  Add an approval        Change a mail          Publish a page
  Set up single sign-on  Open a customer portal Release to production
AREAS
  Objects 24 | People & access | Automation 11 | Pages & look | Messages
  Integrations & apps 5 | Environments & releases | Health | Advanced
```

Integration workspace (`/integrations/:name`):

```
Integrations > Payroll API                 [Test connection] [Turn off]
https://api.example.com   ·  Host approved  ·  Last call 4 min ago: OK
----------------------------------------------------------------------
Overview | Operations | Secret | Calls | Inbound | Used by | History
----------------------------------------------------------------------
SET UP                                  LAST 7 DAYS
[x] Address and approved host           1,204 calls   12 failed   0.4 s
[x] Secret (changed 90 days ago)
[x] 3 operations                        USED BY
[ ] Inbound address (optional) [Add]    Flow "Run payroll"  step 3
Operations                              Flow "Sync people"  step 1
  getEmployee  GET /employees/{id}  [Try]
  createRun    POST /runs           [Try]      [+ Add operation]
```

### Mechanisms: what is ready, what is new

| Ready today | Evidence |
|---|---|
| Workspace page as a seeded row: `kn.record-detail` with header, body and tabs | `core.org.nodes.detail` |
| Filtered lists in a tab | `kn.record-list` `fixedFilters` with `{"$route": "id"}` |
| "Used by" for any config item | `GET /api/admin/config/types/{type}/items/{key}/dependants` (`openapi/core/config.yaml:106`), drawn today only on the component page and in the dictionary |
| A landing page with stats and charts | `kn.stat`, `kn.chart`, aggregate sources, as Monitoring does |
| Modules adding a tab to a setup page | slot assignments take `area: setup`, `detail.tab` (p2/34 R14, R15) |
| Delivery to tenants | unedited rows update on upgrade; an edited row stays and is marked (p2/41) |

| New or changed | Size | Security path |
|---|---|---|
| N1 Generated editor on the core form; draw every JSON field that has a schema | M | no |
| N2 `kn.dependants-list`: any natural key (it reads only the attribute `key`, and collections use `name`), grouped by type | S | no |
| N3 `kn.config-audit` filtered to one item and its children | S | no (reads an existing filter) |
| N4 Search over config items, as a provider of the existing palette | M | maybe: a new core read across types |
| N5 Access matrix by object | M | no: same permission rows and routes |
| N6 Filter by the record's name, not its id. Lifecycles, approvals and six others refer to a collection by name; the route carries the id. A record source bound into the filter may do it: I did not prove it | S | no |
| N7 Mail preview and "send me a test" for any template | M | **yes** (kn-notify) |
| N8 Operations editor for APIs (list of method, path, inputs) | M | no for the screen |

## (g) What would make it better, and what already exists

| Idea | Exists today | Missing | Size | Importance |
|---|---|---|---|---|
| Search in Setup | Palette (Ctrl K) and hub box find **pages** by title and description; record search covers user collections only (p2/32) | finding a flow, field, mail or credential by name | M | SERIOUS |
| Where used | the graph API, complete; deletes refused when in use | showing it on every item; a link from the refusal | S | SERIOUS |
| Explanations | a description on 96% of fields | admin wording (D4); a sentence on top of each page | M, mostly writing | SERIOUS |
| Health and usage badges | provider discovery status, job `lastStatus`, flow runs, connector log, monitoring, quotas | one place that adds them up | M | SERIOUS |
| Guided set-up | collection wizard; generic `kn.wizard` | sign-in provider, integration, portal, approval. Start with the first two | M each | SERIOUS |
| Test buttons | credential, connector, flow, formula, email relay | API operation, sign-in provider, mail template, approval ("who would approve this record?"), decision table | S–M each | SERIOUS |
| Previews | views, documents, forms, reports | mails; menu as a given profile (impersonation is the workaround) | M | ROUGH |
| Undo | version history and revert on generated editors, flows, templates, views | fields and validation rules on the object page; "undo" after a save. Revert is enough: do not build a second undo | S | ROUGH |
| Recently changed | setup audit trail, with filters | on the home page and per item (N3) | S | ROUGH |
| Empty state with next step | `kn.empty-state` | no setup view uses it | S | ROUGH |
| First-run checklist | none (searched "onboarding", "getting started") | derive ticks from data, store nothing new | S | ROUGH |

Nothing here is a BLOCKER: every job can be done through the API, a config tree or the dictionary. It is the difference between a product a customer's admin runs and one a consultant must run.

## (h) Cost, risk and a first step

**Honest cost.** This is a large redesign if done at once: about 8 landing pages, 6 workspaces and N1–N8. My estimate (a judgement, not a measurement): 6 to 8 PRs of ordinary slice size,
half of it seeded views and wording. What makes it dearer than it looks:

- Acceptance suites open setup paths in roughly 85 places. Keeping the list routes avoids most rewrites.
- Landing pages need honest numbers. Counting records of every object on each visit is a load question; use stored counts or load on demand.
- `kn.reporting-setup` is the pattern to avoid repeating: a good page, in 457 lines of its own code. Six of those would undo the simplification. Rule for this work: **a workspace is a view; a new block needs a reason.**
- An editor inside a tab keeps its unsaved-work guard only if the tab change asks; today the guard watches the path.
- A tenant that edited a setup view keeps its old version and sees "update available".

**What not to do:** do not generate one menu entry per config type (that would make 64 entries and the same problem); do not remove the plain lists; do not redesign the flow, view or document designers here.

**First step, two PRs.**

1. **Repair** (helps all 41 generated-editor routes): N1, D2, D3, hide fields of another kind (D6), admin wording for the 17 generated editors (D4), and menu entries for mail templates, shared picklists, record buttons and decision tables.
2. **Prove it on Objects and Integrations.** Objects, because its parts are the most complete. Integrations, because it is the most scattered (four menus, one JSON document).
   Contents: N2, N3, N6, N8, the two workspaces as seeded views, the home page's "recently changed". Keep every old route.

**How to judge it:** walk tasks 2, 4, 6, 11 and 13 again. Targets: task 4 from 8 screens to 3, task 2 from a separate menu to one button on the object, no typed name or JSON in either.
If a person who has not seen the platform cannot do both without help, change the design before touching the other six areas.

## (i) Ranked gaps

| # | Gap | Importance | Smallest fix | Size | Security path | Confidence |
|---|---|---|---|---|---|---|
| 1 | Generated forms ask for words and JSON (D1, 37 of 42 JSON fields) | SERIOUS | N1, then schemas for the other 25 | M | no | VERIFIED |
| 2 | 22 types with no entry, mail wording first | SERIOUS | route rows now; workspace tabs later | S | no | VERIFIED |
| 3 | Nothing is joined around an object | SERIOUS | Object workspace | M | no | VERIFIED |
| 4 | Sign-in and integration need 3–4 records in the right order | SERIOUS | one guided page each | M | sign-in: LIKELY | VERIFIED |
| 5 | No search or "where used" for config items | SERIOUS | N2, N4 | S + M | maybe | VERIFIED |
| 6 | Mail cannot be previewed or tested | SERIOUS | N7 | M | yes | VERIFIED |
| 7 | Calendars and three logs have dead links (D2, D3) | SERIOUS for calendars | seed rows | S | no | VERIFIED |
| 8 | Help text cites internal specs (D4) | ROUGH | separate admin text from the developer note | M | no | VERIFIED |
| 9 | Users and People are two menus over one collection | ROUGH | one Person workspace | S | LIKELY no | VERIFIED |
| 10 | Administration holds 21 unrelated entries | ROUGH | change `setupCategory` rows | S | no | VERIFIED |

## (j) Good already: do not touch

The collection wizard, field panel and record-page assignment; the view builder with its live stage; the flow designer, test run and run viewer; the credential editor (a secret is never shown back); profile matrices;
the module install plan and module page; the sandbox and package plans that show destructive steps first; the setup audit trail; Recovery and safe mode; the org node page; the Reporting page's content; the sidebar, hub search, pins and recents.
Above all the decision that **Setup itself is data**: it is what makes this redesign affordable.

## (k) Not looked at

No screen was opened, so layout, speed and wording on screen are unjudged, and D1–D3 need one click each to confirm. Apple has no Setup (by decision). I did not read kn-billing's pages, translations other than English,
accessibility, how the server authorizes each merged tab, or the config promotion process itself. Task 9 was traced from seeds and specs only.
