# P11.02 — Reports: save, share, open, explore

> **Status:** 🟡 Approved by Craig for building, 2026-12-30. Built (§9 says what ran where); it waits for Craig's review. An independent review and its answers are §9. §5 Q1 and Q2 are built as recommended unless Craig says otherwise. Amended the same day, after the approval, to keep the MCP tools small (R43, R44), and for p11/04: how a block reads a data set (R41), the block list (R24) and the UI core's size (R46).
> **Plan:** [`README.md`](README.md), slice R2. **Design:** [Kelta reporting designs](https://claude.ai/artifact/6kL65YJSDet6kLQEgrT44U), screens Library, Report, Drill through, Share, On a phone and Report (dark). Where this spec and the plan disagree, this spec wins (§3 "Differences from the plan").
> **Depends on:** [`01-report-engine.md`](01-report-engine.md) (must be merged), p2/22 and p2/28 (personal rows), p2/29 and p2/46 (views and the shared UI core), p3/01 (jobs), p8/22 (pickers), p8/28 (drawer), p9/03, p9/05 and p9/07 (org tree).
> **Security slice:** it adds a new way for one person to open another person's row, a people lookup, and a job that runs as a person. The build touches `core-authz/`, `core-query/src/{scope,grammar,sql,eval}.rs`, `core-model/src/prefixes.rs` and `kn-apple/`. Craig reviews this spec and the PR; neither merges on its own (root `CLAUDE.md` rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/`, `kn-core/`, `kn-ui-core/`, `kn-sdk-web/`, `kn-shell/`, `kn-apple/` (drawing the new block), `kn-mcp/`, `acceptance/`, `inventory/` · **Extractor session:** the session that adds this file · **Implementer session:** a different session.
> **Reference:** `kelta-io/kelta`'s report list and folders, for the job only. Its `accessLevel` and folder sharing were never enforced (`inventory/features.yaml` `analytics.reports`).
> **Source checked:** kn-dev `main` at `e49a5b55f`, by reading. Nothing was run.

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. "The engine" is p11/01.

## 0. Why

The engine answers a definition and forgets it. People keep a report, open it again next month, change the dates, look behind a
number and send a colleague to the same page. This slice saves reports, lets an owner choose who opens them, and draws them.

### What exists, and why it is not enough

| Exists | Used for | Why not simply reuse it |
|---|---|---|
| `personalField` (p2/22): a row with it set is one user's | `list-views`, `ui-menus` | It has two states, mine and everyone's. Nobody else can ever be let in, and anonymizing the user deletes the row (`core-identity-data/src/users.rs` `PersonalRows`) |
| Rows with an owner stay out of the config tree (`CollectionSpec::row_owner_fields`) | the config tree, export, plan and reset | Exactly right, and reused (R3) |
| Access-stage conditions with an `EXISTS` (`Condition::{Assigned, PendingApprover, Directory}`) | approvals, the org directory | The pattern for "shared with me" (R8) |
| A write judged by its own rule (`core-authz/src/record_entries.rs` `judge`) | notes and tasks | The pattern for "may edit" (R10) |
| `root-write` collections (p9/05 R25, R26) | `list-views` | Workspace rows are written at the root and read everywhere; owned rows are written at any node |

### Terms

- **Owned report**: `ownerId` names a user. It is **private** with no share and **shared** with one or more.
- **Workspace report**: `ownerId` is empty. It belongs to the workspace, like a shared list view.
- **Reader**: anyone who may open the report. **Editor**: its owner, or a person with an `edit` share.

## 1. Scope

Inventory rows: `analytics.reports` (turns green for saving, sharing and reading; export stays open for R5). New rows
`core.reports.sharing` and `ui.blocks.pivot`.

This slice delivers four collections, the sharing rule, three permissions, runs (live and in the background), drill through, the
`report` view source, the block `kn.pivot`, and the pages Reports, Report and Share on the web, with reading on a phone and on
Apple.

Black-box suites: `acceptance/api/tests/reports/{reports,sharing,runs,drill}.spec.ts`,
`acceptance/ui-runtime/tests/{reports-library,report-page,report-share}.spec.ts` (`forSlice('p11/02')`), and new cases in
`mcp-operations.spec.ts`. No earlier suite moves.

Out of scope: building a report by hand and its versions (R3), asking for one in words (R4), files (R5), schedules, copies and
messages (R6), reports on record pages and Home, from lists, in flows and in packages (R7).

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | A person can save a report, find it by name, put it in a folder, open it and run it with other values. | `kelta-io/kelta` reports pages (the job only) |
| K2 | A report runs as the person reading it. Being allowed to open a report gives no access to a record or a field. | plan §1; p11/01 K2 |
| K3 | A row a caller may not open is `404` by id and absent from lists, counts, `include`, search and realtime. | p2/03; p2/22 P1 |
| K4 | Workspace configuration is written at the root binding only, and moves between workspaces without user ids in it. | p9/05 R25; p2/20 |

## 3. Deliberate changes

### A. The collections

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **`reports`** (prefix `rpt`, table `report`, `kind: config`): `name` (`^[a-z][a-z0-9_-]*$`, at most 100; made from the title when left out, `report` when the title gives none; a number is added when it is taken), `displayName` (at most 255), `description` (at most 2,000), `folder` (`report-folders`), `definition` (`report.v1`), `ownerId`. `(ownerId, name)` is unique, empty owner included; the natural key is `name`. | yes | |
| R2 | **`ownerId`** is set to the caller on create and changes only through a transfer (R14). A body that names it is `400 immutable`. A request never makes a workspace report: one is published (R14), applied with the configuration, or comes in a package. | yes | |
| R3 | **A workspace report has no owner.** Its `ownerId` is empty, so it is in the config tree, export, plans, the dependency graph and sandboxes as any config row is. An owned report is in none of them: it writes no version and no `ConfigChanged`, emits no `record.*` event, never appears in the setup audit trail, and its name never meets a workspace report's. What decides is one question, asked of the row before and after a write: *is it owned?* So a publish is `Created` in the config stream and a take-back `Deleted`. The setup audit and the collection's `_history` keep leaving `reports` out, since its read scope is never every row; R20's events are the trail of a publish. The page still says who made it, from `createdBy`. | yes | A user id means nothing in another workspace. One stored fact decides both ownership and travel, so the two cannot disagree |
| R4 | **`visibility`** is served, never stored: `private`, `shared` or `workspace`, from the owner and the shares. It can be filtered only as `filter[ownerId]` allows (R19). | yes | |
| R5 | **`report-folders`** (prefix `rpf`, `kind: config`): `name`, `displayName`, `parent`, `sortOrder`; three levels. `PUBLISH_REPORTS` writes them at the root; every member reads them. A folder sorts, and never grants or removes access. Deleting one empties `folder` on its reports, owned ones too: the reference declares `onDelete: clear`, a new choice for a system collection's reference. | yes | The reference's folder sharing looked like security and was not |
| R6 | **`report-shares`** (prefix `rps`, `kind: data`): `report`; exactly one of `user`, `profile`, `orgNode` (else `400 reportShareGrantee`); `includeBelow` (org node only); `access`, `open` or `edit`; and `ownerId`, copied from the report by the platform and changed with it. One row per report and grantee. Deleting a report deletes them, its runs and their results. A row is readable by the report's owner only; an `edit` person does not see who else is in. | yes | |
| R7 | **`report-runs`** (prefix `rpr`, `kind: log`, written by the platform): `report`, `user`, `parameters`, `mode` (`live` or `background`), `status` (`queued`, `running`, `completed`, `timedOut`, `failed`, `cancelled`), `startedAt`, `durationMs`, `datasets` (each key and its status, no figures), and a hash of the definition. A person reads their own runs only. Rows are kept `reports.runs.retention-days` by the job `core.reports.retention` (schedule `reports-retention`), which also deletes results past their time. | yes | Parameters and timings of another person's run can be private |

### B. Who may open, edit and share

| # | Rule | Visible? | Why |
|---|---|---|---|
| R8 | **The sharing attribute.** A system collection may declare `sharing: {"owner": <field>, "shares": <collection>, "createPermission": <name>, "sharePermission": <name>, "editable": [<field>…]}`; `reports` does. The access stage then serves a row when it has no owner (internal members only: never a portal user, a guest or a service principal), when the caller owns it, or when a share names the caller: their user, the profile of the assignment they are working in, or the org node they are bound to (with `includeBelow`, also a node below the named one). It is one new condition, `Condition::Shared`, an `EXISTS` built only by core-authz. The owner is its own kind of owner field, never a `personalField`: it takes from personal rows only what R3 says, and not their read narrowing, their `/api/me` routes or their delete with the user. The attribute also names `createPermission` (`CREATE_REPORTS`), which an owner and an editor hold; the collection's `writePermission` (`PUBLISH_REPORTS`) governs rows with no owner, a config apply included. No code names `reports` to decide access. | no | One rule for lists, reads, includes, counts and search (K3). The next thing people want to share reuses it |
| R9 | **Everyone gets the same answer from the ordinary routes**, administrators and holders of `VIEW_ALL_DATA` included. Reaching other people's private reports is a separate, logged route (R17). | yes | "Private" must mean it |
| R10 | **Writes.** Create: `CREATE_REPORTS`. Update of an owned report: its owner or an `edit` person, who both still hold `CREATE_REPORTS`. Delete: its owner. Create, update or delete of a workspace report: `PUBLISH_REPORTS` at the root binding. A caller who cannot open the row gets `404`; one who can but may not do this gets `403`. An editor changes `displayName`, `description` and `definition`; not `name` (a clash would tell them the owner's other names), `folder`, the shares or the owner, and cannot delete. Below the root, the two checks that refuse every write of a `root-write` collection let one through when the collection declares `sharing`, or holds the shares of one; the write judge then refuses a workspace row there, `403 ORG_NODE_READ_ONLY`. | yes | |
| R11 | **Saving is checked** by the engine's checker as the caller. An error is `422 REPORT_INVALID` with its problems; a warning is `meta.warnings`. An editor who cannot see a field the stored definition uses gets `409 REPORT_USES_HIDDEN_FIELDS` and no detail for any save that carries `definition`; the title and the description still save. | yes | An editor must not break, or learn about, what they cannot see |
| R12 | **Shares are written** by the report's owner, who must hold `SHARE_REPORTS` then. Losing the permission later stops new shares; the present ones stay until removed. A workspace report has no shares (`409 REPORT_IS_WORKSPACE`). | yes | |
| R13 | **What may be named.** A user: active, internal or portal, and one the caller could find through R18. A profile: from a root binding only. An org node: one in the caller's reach. The root node is refused, with `includeBelow` or without, `400 reportShareEveryone`: everyone in a workspace without an org tree works there, so that is publishing, and needs its permission. An org node share never reaches a portal user; they must be named, or their profile must be. | yes | A wide share would otherwise go around `PUBLISH_REPORTS`, and customers must not see internal titles by sitting at a node |
| R14 | **`POST /api/report-transfers`** `{report, to}` is the one way an owner changes. `to: workspace` (publish) needs the owner and `PUBLISH_REPORTS`, at the root binding; the shares are deleted and the page says so first. `to: self` on a workspace report (take it back out) needs `PUBLISH_REPORTS`; it becomes the caller's, private; a packaged row is refused. `to: <user>` or `to: self` on someone's owned report needs `MANAGE_REPORTS` at the root binding, and the new owner must be active, internal and hold `CREATE_REPORTS` (`400 reportShareGrantee`). The shares stay on a hand-over, less one that names the new owner. A packaged report never leaves the workspace (`409 REPORT_IS_PACKAGED`). `dryRun` answers the warnings and the shares that would go, and changes nothing: the page asks it first. A name already taken there is `409 REPORT_NAME_TAKEN` with a free one in `meta.suggestion`; sent again with that `name`, the report takes it as it moves. | yes | |
| R15 | **Publishing does not reveal.** A definition with a `reference` parameter whose default is a record, or a filter with a record id, gives the publish a warning that names the parameter or label. | yes | An id does not travel, and a default can name a customer |
| R16 | **When an owner leaves.** Deactivated: nothing changes; private reports stay, shared ones keep working, because they run as the reader. Anonymized: their unshared reports are deleted, as their other personal rows are; shared ones stay with their shares, under "Former member", until transferred. In the same transaction the shares that name that person, their runs and their stored results are deleted. | yes | A title or filter can hold personal data, but colleagues' working reports must not vanish |
| R17 | **`GET /api/admin/report-registrations`** needs `MANAGE_REPORTS` at the root: every report's name, owner, folder, visibility, size and last run, never its definition or parameters. To open one, the admin transfers it (R14), which is audited (R20). | yes | Plan §6.2: "which is logged" |
| R18 | **`GET /api/report-grantees?filter[q]=…`** needs `SHARE_REPORTS`. It finds people, profiles and org nodes by name, from two characters, at most 20, active only. A person is `{id, name, email}` (§5 Q1). Below the root it finds only people in the directory of the caller's node (p9/07 R16), nodes in reach, and no profile. It is rate limited per person: `reports.grantees.max-per-minute`, 60. | yes | Members cannot read `users`, `profiles` or `org-nodes`, and should not have to |
| R19 | **Lists.** `GET /api/reports` takes the list grammar; `filter[ownerId]` with `eq` the caller is "Mine", `isnull` is "Everyone", and `neq` the caller is "Shared with me". Naming any other user in `filter[ownerId]` works only over rows the caller can already open. | yes | The library is then an ordinary list (R33) |
| R20 | **Audit and events**, through the outbox: `report.shared`, `report.unshared`, `report.published`, `report.transferred`, `report.deleted` (when not by its owner). Each has the report, the actor and the grantee's kind and id; none has the definition, the title of a private report or a figure. | yes | |
| R21 | **Permissions**, all "Data & Reporting", not setup grade: `SHARE_REPORTS` on the six internal profiles that hold `CREATE_REPORTS`; `PUBLISH_REPORTS` on System Administrator, Contract Manager and Solution Manager; `MANAGE_REPORTS` on System Administrator. `SHARE_REPORTS` and `PUBLISH_REPORTS` are delegation grantable, `MANAGE_REPORTS` is not. `EXPORT_REPORTS` and `SEND_REPORT_COPIES` come with R5 and R6, which give them something to do. | yes | Plan §6.3 |
| R22 | **The converter keeps leaving today's `MANAGE_REPORTS` out.** p7/01 refuses a same-name grant without an audited crosswalk. This slice adds the name, not a crosswalk, and the converter's test says so. | no | The old permission meant something else |
| R23 | **Closed side doors.** An owned report is absent from: the config items, graph, export, plan, reset and drift; `_history`, `_diff` and `_revert` (an owned row writes no version; R3 designs report versions); the config audit; bulk jobs, `_export` and seeds; search; and realtime, which serves no `reports` event for a row its caller does not own. One test walks every route that can name a collection, and reads the outbox after each write. `flowAccess` stays `none`, so no flow and no module subscription reads a report. | yes | `VIEW_SETUP` opens the history of every config type today, so a private report would be readable there |

### C. Opening and running

| # | Rule | Visible? | Why |
|---|---|---|---|
| R24 | **`report.v1` gains `layout`**: `{nodes}` of `view.v1`, at most 60, whose sources are `{kind: "report", dataset}` only. Blocks are those that draw data or text: `kn.stat`, `kn.chart`, `kn.data-table`, `kn.pivot`, `kn.card`, `kn.grid`, `kn.section`, `kn.tabs` with `kn.tab`, and, from p11/04, `kn.text` (the runtime has no text block today). No input, form, action or module block. With no layout, the core makes one: a stat for a dataset with no keys, a chart for one time bucket, a pivot for the rest. | yes | A shared page must not be able to do anything. An assistant's first draft needs no layout to be useful |
| R25 | **What a reader gets.** `GET /api/reports/{id}` serves `page` for everyone who may open it: title, parameters, layout and dataset titles, made for this caller, without the parts R30 and R31 of the engine remove. It serves `definition` when nothing in it is hidden from the caller; else `definition` is `null` and `meta.definitionWithheld` is `true`, for an editor too. Its owner always gets it, and so does a holder of `PUBLISH_REPORTS` at the root for a workspace report: they must be able to repair it when a field goes. Lists and includes serve neither, and `definition` cannot be named in a filter, a sort, a grouping or a fieldset of a list: a filter would tell it guess by guess. | yes | A definition names fields and filter values ("salary over 200,000") its reader may not see |
| R26 | **`POST /api/report-runs`** `{report, parameters?, timeZone?, datasets?, mode?}` runs the saved definition as the caller through the engine. `mode: live` (default) answers `201` with the run and, included, its `report-results` document; the figures are not kept. No permission is needed beyond opening the report. | yes | |
| R27 | **Background.** `mode: background` answers `202` and queues `core.report.run`. The job runs with the caller's own identity and binding (`RecordGate::bound_run_identity`), read again when it starts, and never as an owner or an administrator. It asks again whether that person may open the report; if not, the run is `failed`. A delegated caller (an assistant or an app acting for a person) runs live only: `background` is `403` for it, since it stores something. It may take `reports.max-background-seconds`. A caller may have `reports.background.max-per-user` waiting or running (`429 REPORT_BUSY`). `PATCH {status: cancelled}` stops their own. | yes | A long question should not need the page to stay open |
| R28 | **A background result** is kept `reports.results.retention-hours`, encrypted under the documents' data key purpose, and served by `GET /api/report-runs/{id}/result` to its runner alone, and only while they may still open the report (`404` if not) and an access fingerprint of the caller who fetches still matches: a hash of their binding, each used collection's row scope and readable fields, the org tree's revision, and the definition. Otherwise `409 REPORT_RESULT_OUTDATED`: run it again. An executed erasure (p10/08) deletes every stored result of the workspace. | yes | A stored answer must not outlive the access it was built with |
| R29 | **Parameters in the address.** The page keeps chosen values in its query as `p.<key>`, so a link carries them and Back works. A value the parameter does not accept is dropped with a notice. A `reference` value whose record the caller cannot open shows as unavailable, never its name. | yes | |
| R30 | **Drill through.** `POST /api/report-drills` takes `{report or definition, parameters, dataset, row, column?, value?}` (a `definition` needs `CREATE_REPORTS`; both take a place among the runs allowed at once), where `row` and `column` are keys from the result, and answers a `records` dataset: the dataset's filter, the cell's keys and the value's own filter, as the caller, at most `reports.max-records`. "Other", "No access" and empty groups work; totals drop the matching keys. A definition may name `drill: {fields}` per dataset; the default is the collection's display field and key fields and the measured fields. Every rule of the engine on hidden fields holds. | yes | Plan §5. The list can never show more than the total counted |
| R31 | **"Open as a list"** is offered when the drill is expressible in the list grammar (the root's own fields, no OR); the answer then carries `list: {collection, query}`. | yes | |
| R32 | **Settings** (platform, tier, tenant; a tenant's value only lowers a limit): `reports.max-background-seconds` 300; `reports.background.max-per-user` 2; `reports.results.retention-hours` 24; `reports.runs.retention-days` 90; `reports.max-per-user` 200; `reports.max-shares` 50; `reports.grantees.max-per-minute` 60; and the quota `quota.reports` for workspace reports. | no | Rule 1 |

### D. Screens

Copy is message keys with the words below. Layout, spacing and states follow the canvas.

| # | Rule | Visible? | Why |
|---|---|---|---|
| R33 | **Reports** (`/app/reports`, route `core.app.reports`, view `core.reports.library`, an item in the default menu): tabs All, Mine, Shared with me, Everyone; a search field on the name; a folder filter; columns Report, Owner, Who can open it, Last run (the reader's own). It is a seeded view over `kn.record-list`, with `visibility` (R4) in words, "Only you", "People chosen by the owner" or "Everyone", and `lastRunAt` served per caller on `reports`. Empty: "No reports yet" with, for a holder of `CREATE_REPORTS`, "Build one with New report on a wide screen, or ask a connected assistant for one". | yes | Data, not a new screen in code. A button that leads nowhere is worse than none |
| R34 | **A report** (`/app/reports/:id`, route `core.app.report`) is a new open target of the shared UI core, `{reportPage: {id}}`. The core reads `page`, makes the parameter controls from the existing inputs, sends **one** run for the whole page and gives each block its dataset. Changing a parameter runs again after 300 ms and drops the older answer. The web, Apple and phone renderers draw the same tree. | yes | One run, one snapshot: figures on a page agree |
| R35 | **The header** says who can open it, when it was built and from what: "Built just now from the records you can open." Actions, each only when allowed: Refresh, Share, Save a copy, and in a menu Rename, Move to folder, Make a workspace report, Delete. Save a copy needs `CREATE_REPORTS` and a served `definition`. | yes | The first question of anyone who sees a different number is "whose data is this?" |
| R36 | **What was hidden is said** once per block, in plain words: "1 column is hidden from you", "You don't have access to this data", "This part needs a field you can't see, so it isn't shown", "Too many groups. Choose a shorter period or a larger step.", "This took too long." with **Run in the background**. A finished background run opens from a notice on the page. Notes of p11/01 R29 are a line under the block. | yes | Errors say what to do next and never apologize or name a field |
| R37 | **`kn.pivot` 1.0.0** draws a `groups` dataset: up to four row keys, two column keys, subtotals, totals, "Other", an optional previous value with its change, and optional shading (one hue by size; two hues for a signed change). Row headers and the header row stay in view. It is an ARIA grid: arrows, Home, End, Page keys; Enter opens the drill. It draws only the rows in view past 200. Numbers are right-aligned and tabular. Shading never carries meaning alone, since the number is always there. | yes | |
| R38 | **On a phone** (compact size class) a pivot becomes a list of its outer rows with **every value**, each under its own name when there are several, opening one level at a time. Where the table has column keys, a row shows its total and a last row opens its columns; a table whose total would be wrong shows no figure on the row, and says each column's under it. A subtotal row's split by column is not shown; parameters collapse into one row of chips that opens a sheet; stats go two across. | yes | A sideways-scrolling table is not reading |
| R39 | **Drilling** opens a `kn.drawer` with the cell's name, its figure, its comparison and the records, then Open as a list. The figure in the drawer is the cell's, from the same definition; if the data moved in between, the drawer shows both and says it was updated. | yes | |
| R40 | **Share** is a dialog: "Only me", "People I choose", "Everyone in <workspace>" (only with `PUBLISH_REPORTS`; it states that the report will belong to the workspace and that the present list of people is removed). Under "People I choose": one search field over people, profiles and org nodes (R18), the list with Can open, Can edit and Remove, and a line that is always there: "Sharing gives away the report, not your data. Each person sees it built from the records and fields they can already open." Each change saves at once. Copy link copies the address with no parameters. | yes | |
| R41 | **`view.v1` gains the source `{kind: "report", dataset}`**, valid only in a report's layout; the core reads nothing for it, since the page's one run fills it. **What a block's paths point into** is the data set in block form, made by the core: `{rows, total}`. `rows` has one entry per group (row keys with column keys; no totals or subtotals), `{<key>: {value, label, state?}, <value>: number, previous: {<value>: number}}`, where a period's label is its unit's, as p2/43 R12 writes it (a week by its first day, a month or quarter as "January 2026", a year as "2026") and by the date its key is written with, since the run's zone may not be the page's; `total` has the same values for the whole. So a chart takes `rows: "rows"`, `x: "month.value"`, `seriesBy: "region.value"` and a measure `bookings`, and a stat takes `total.bookings`. A `records` data set gives one entry per record. `kn.pivot` takes the result itself. A saved report on another page (`kn.report`) is R7. The corpus gains accepted and refused cases. | yes | |
| R42 | **Accessible and themed.** Every chart in a report has its legend or direct labels and a data table (`kn.chart` has it). The pages pass axe in light and dark, work by keyboard alone, and at 200% zoom. | yes | Plan §9 "Color" |

### E. Agents

| # | Rule | Visible? | Why |
|---|---|---|---|
| R43 | **Collections**: `reports` is `agent {read: true, write: direct}`, and kn-mcp's manifest lists it in `permissions.delegated.objects` with read, create and edit, never delete, as `record-entries` is (`catalog::agent_writes`). `reports` is the first config type granted that way, so that function's comment changes with it, and so does the one rule of core-modules that lets a module's grant write a system collection directly: `kind: data` with `agent.write: direct`, or a collection that declares `sharing`. So an assistant saves and changes its person's own report with `create_record` and `update_record`. A delegated write of a workspace report is refused there (`403`); that goes through the config tools. `report-folders` and `report-shares` are `write: plan`; `report-runs` is `write: never` (`platform`). | yes | `describe_report_format` (p11/01 R47) tells the model what goes in `definition`, so no typed tool is needed beside these two |
| R44 | **Operations** in the toolset `reports`: `runReport` and `drillReport` are tier `read`; `shareReport` is tier `plan`: the assistant drafts, the person approves in Kelta. `listReportGrantees` is tier `read`. `transferReport` is tier `plan` without a toolset, so it gets no tool: giving a report away is rare, and is done in Kelta. A `definition` in a request is a plain object and each tool fits the size of p11/01 R47a. `listReportRegistrations` is `never` (`refused`: its permission is not delegation grantable). `report-runs` and `report-drills` join `COMPUTE_ONLY`; a live run's log row is not a change to anyone's data, and a background run is refused to a delegated caller (R27). | yes | No assistant shares or publishes by itself (plan §7.1) |
| R45 | **Tree tags.** `reports`, `report-shares` and `report-runs` are `root-write` with their owner column as the personal column, so kn-db's three `org_root_write_*` policies let a node write only owned rows. `report-shares.ownerId` and `report-runs.user` are never empty. Runs, drills and results are `scope: reach`; folders are `root-write`; registrations are `root-only`. | no | p9/05 R26 |
| R46 | **Room in the UI core.** `kn_ui_core_wasm_bg.wasm` is 4,174,310 bytes against p2/46 R56's 4 MiB (4,194,304), so the report page and `kn.pivot` do not fit. This slice's PR raises the raw limit to 4.5 MiB, in R56, the `UI core WASM` check and its sibling in kn-shell. The brotli limit, which is what people download (1,045,559 of 1.2 MiB), stays. | no | The same step p8 took when it passed 3.5 MiB. R3 and R4 stay inside it |

### Differences from the plan

| Plan | Here | Why |
|---|---|---|
| `visibility` is a stored field | It is derived (R4) | It could disagree with the shares |
| A workspace report keeps its owner | It belongs to the workspace; the page shows who made it (R3) | User ids cannot be in the config tree |
| `reports/{id}/transfer`, `reports/{id}/runs` | `report-transfers`, `report-runs` | The repo's commands are resources (`record-transitions`, `document-previews`) |
| Private reports stay when an owner leaves | Yes when deactivated; an anonymized user's unshared ones are deleted (R16) | Erasure promises it |
| `EXPORT_REPORTS`, `SEND_REPORT_COPIES` seeded with the rest | Seeded in R5 and R6 (R21) | A permission with nothing behind it misleads an admin |
| Versions in the definition's design | R3; an owned report writes no generic history (R23) | The generic history is open to `VIEW_SETUP` |

### Settled in the build

What the rules above leave open, as built.

| Rule | As built |
|---|---|
| R1, R5 | A `name` that is taken is `409 UNIQUE_VIOLATION`, as every other unique key's. A folder's `name` is required, as every config type's but a report's |
| R6 | A share serves `granteeName` and `granteeEmail` to the report's owner, the one person who can read it: they chose it by name, and may not be able to read `users`, `profiles` or `org-nodes` |
| R7 | `report-runs` lists `API_ACCESS` as its read permission, so a portal user reads the runs they started of a report shared with them |
| R10, R43 | A delegated caller deletes no report, its person's included: core refuses it (`403`), beside kn-mcp offering no such tool |
| R11 | Saving a hidden or a missing field is a warning, the same one for both (p11/01 R21). A config apply and a package check the definition's schema and size only: they have no reader to check it for |
| R14 | Someone who can neither open a report nor manage reports gets `404` for a transfer, not `403`. Handing a report to its present owner is `400 reportShareGrantee`. Taking a workspace report out also needs `CREATE_REPORTS`. The warnings of R15 come with `to: workspace` only |
| R17 | `size` is the definition's bytes |
| R23 | A by-id read of a report's history needs `VIEW_SETUP`, as every config type's does; it holds the versions written while the report was the workspace's, without the definition. While a person owns the report, `_history`, `_diff` and `_revert` answer `404` for it, to them too |
| R24 | A layout is refused with `REPORT_BLOCK_NOT_ALLOWED`, `REPORT_BLOCK_PLACEMENT`, `REPORT_BLOCK_BINDING`, `REPORT_BLOCK_DATA` or `REPORT_BLOCK_INVALID` |
| R25 | A stored definition that no longer passes the check opens: its page marks every data set refused. Running it answers a reader `422 REPORT_INVALID` with no detail, and `definition` goes only to those who can repair it, since a check that stops early judged no field. A parameter used only by conditions on fields the caller cannot see is on no page and in no result: its label and default say what the condition asks |
| R28 | "The org tree's revision" is a hash of the tree at and below the caller's node. An executed erasure also ends the background runs that wait or run, as `failed` |
| R30 | The records behind a gap or a formula over a blend are those of its first data set the caller may open; behind a ratio, those of either side |
| R33 | The library is also a page of the portal, and `core.portal.report` (`/portal/reports/:id`) opens a report there, since a portal user may be named in a share. `kn.record-list` 1.16.0 gains `servedColumns`, a `reference` filter, `emptyState` and bindable labels; none of them names reports |
| R34 | A run answered `429 REPORT_BUSY` is asked for again after 2, 4 and 8 seconds, then the page says so |
| R36 | A background result is offered each time the report opens, until it expires |
| R38 | A phone first drew the first value of a row alone, and nothing said that there were others. It draws them all |
| R38 | On the web the size class is the viewport's (`CoreView`): the web told the shared core none before |
| R39 | A pivot's cells open the drill. A stat and a chart do not: their figures are in the pivot or the data table |
| R40 | The third choice reads "Everyone in this workspace": the UI manifest has no workspace name. The dialog shares an org node with the nodes below it; the API takes either. When a name is taken on publishing, the page takes the free one and asks again |
| R41 | `kn.pivot` and `kn.report-page` outside a report are `VIEW_COMPONENT_PLACEMENT`, and kn-mcp's view app offers neither |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| The reference's `accessLevel` and folder sharing | Never enforced; R8 replaces both | `analytics.reports` note |
| Its rows | Reports had 0 requests in 30 days. A tenant that wants one rebuilds it | p8/09 §4 |
| Share with a group | Kelta has no groups | plan Q4 |
| Public links | Not in this phase | plan §1 |

## 5. Open questions

The spec was approved with both recommendations, and Craig gave no separate answers.

- **Q1. May any member who can share look people up by name?** Members cannot read the user list today. Sharing with people needs
  a lookup. *Recommendation:* yes, as R18 has it: name and email of active people, by typing at least two letters, limited to the
  person's part of the organization when they work below the root. The email is there because two people can have the same name.
  The alternative is to type a full email address and get no confirmation, which is private but easy to get wrong.
- **Q2. May a portal user open a report shared with them?** They cannot create one (plan Q3). *Recommendation:* yes, when they or
  their profile are named, and never through an org node or a workspace report. It shows them only their own records. The
  alternative is to keep reports internal until someone asks.

## 6. Test map

"DB" is kn-core's `authz_it::reports`. Suites are named in §1. The matrix of R8 is written before the condition. Built names that differ
are given in the row.

| Rule | Test | Where |
|---|---|---|
| K1, R1, R2 | `reports.spec.ts › create, rename, folder, delete`; `names are unique per owner` | black-box |
| K2 | `sharing.spec.ts › two readers get their own totals` | black-box |
| K3, R8 | DB `sharing_matrix`: owner, user, profile, node, node below, sibling node, other profile, portal, guest × list, get, include, aggregate, search, realtime | DB |
| K4, R3 | DB `owned_reports_have_no_side_door` (the config items and an export); `sharing.spec.ts › a workspace report exports with no user id` | DB, black-box |
| R4 | `sharing.spec.ts › visibility follows owner and shares` | black-box |
| R5 | `reports.spec.ts › a folder grants nothing` | black-box |
| R6, R12 | `sharing.spec.ts › only the owner shares and sees shares`; DB `share_grantee_shape` | black-box, DB |
| R7 | `runs.spec.ts › my runs only`; DB `retention_deletes_old_runs` | black-box, DB |
| R9, R17 | `sharing.spec.ts › an admin does not see private reports`, `registrations have no definition` | black-box |
| R10 | DB `write_matrix`: owner, editor, opener, stranger, publisher at the root and below × create, update, delete; `core_authz::sharing::tests::write_table` (a delegated caller too) | DB, unit |
| R11 | `reports.spec.ts › an invalid definition is refused`; `sharing.spec.ts › an editor cannot touch what they cannot see` | black-box |
| R13 | `sharing.spec.ts › the root node is refused` (both forms); `org-tree` `reports.spec.ts › a node share reaches who works there`; DB `sharing_matrix` (a portal user must be named) | black-box, DB |
| R14, R15 | `sharing.spec.ts › publish, take back, hand over`; DB `transfer_matrix` (each row of R14, the warnings, the events) | black-box, DB |
| R16 | DB `an_owner_leaves` (deactivated, then anonymized; a colleague still opens the shared report) | DB |
| R18 | `sharing.spec.ts › find people`; DB `grantees_stay_in_the_directory` | black-box, DB |
| R19 | `reports.spec.ts › mine, shared, everyone` | black-box |
| R20 | DB `transfer_matrix` (every event, and that none holds content) | DB |
| R21 | DB `seeded_profiles`; the count tests in `authz_it.rs`, `tenancy/it.rs`, `package/tests.rs`, `registry/tests.rs`, `grants.rs` | DB, unit |
| R22 | the converter's permission test | unit |
| R23 | DB `owned_reports_have_no_side_door` (walks the route table), `transfer_matrix` (the versions of a report taken back) | DB |
| R24 | `core_reporting::layout::tests::{allowed_blocks, default_layout}` | unit |
| R25 | `sharing.spec.ts › a hidden field withholds the definition`; DB `page_is_projected`, `a_definition_has_no_side_door` (filter, sort, group, include, fieldset); `core_reporting::page::tests::a_hidden_conditions_parameter_is_withheld` | black-box, DB, unit |
| R26 | `runs.spec.ts › run with parameters` | black-box |
| R27 | `runs.spec.ts › background and cancel`; DB `background_runs_as_the_caller_now` (the profile changes while queued); the `run_identity` scan | black-box, DB, unit |
| R28 | DB `a_result_dies_with_its_access` (profile, field, node, node moved, share removed, definition, an erasure); `protection::it` | DB |
| R29 | `report-page.spec.ts › the address keeps parameters` | browser |
| R30, R31 | `drill.spec.ts › every kind of cell matches its figure`, `open as a list`; `core_reporting::drill::tests`; DB `records_it::reports::drills_equal_the_evaluator` | black-box, unit, DB |
| R32 | `core_settings::seed::tests::report_settings` | unit |
| R33 | `reports-library.spec.ts › tabs, search, folders, empty` | browser |
| R34 | `report-page.spec.ts › one run per page, the last change wins`; kn-ui-core `models::report_page::tests`; render fixtures | browser, unit |
| R35, R36 | `report-page.spec.ts › header and actions by role`, `every message`; fixtures `report-page.*` | browser, unit |
| R37 | `@kn/blocks` `Pivot.test.tsx`, stories in both themes; kn-ui-core `models::pivot::tests`; fixtures `kn.pivot.*` | unit, browser |
| R38 | `report-page.spec.ts › compact`; fixtures with `sizeClass: compact`; `pivot::tests::{an_outline_shows_every_value, an_outlines_last_rows_open_their_columns, an_outline_without_a_total_hides_no_column}` | browser, unit |
| R39 | `report-page.spec.ts › drill in a drawer` | browser |
| R40 | `report-share.spec.ts › the three choices`, `each change saves` | browser |
| R41 | `view-corpus.v1.json` cases `report source *`; kn-ui-core `report::tests::{block_form, a_period_reads_by_its_unit, a_month_in_the_block_form}` | shared, unit |
| R42 | the story harness (axe, keyboard, light, dark); `report-page.spec.ts › 200% zoom` | browser |
| R43, R44 | `mcp-operations.spec.ts › P11.02 reports` (saves its own, cannot delete, cannot write a workspace one, no transfer tool); kn-mcp `operations_tests::report_tools_are_small`; kn-protocol `jsonapi-lint`; `delegated::tests::compute_only_paths` | black-box, unit |
| R45 | kn-db `check_catalog`; DB `a_node_writes_only_owned_rows` (through the routes at a node; another person's row and a workspace row are refused) | DB |
| R46 | `UI core WASM` (the size check) | CI |

## 7. Contracts touched

- Changed: `schemas/reporting/report.v1` (`layout`, `drill`); `openapi/core/reports.yaml` (runs, results, drills, shares,
  transfers, grantees, registrations); `schemas/ui/view.v1` (source `report`), `core-input.v1` (`reportPage`), the view corpus;
  the metadata package schema (`sharing`).
- New: the four collections' schemas; `schemas/ui/render-models/kn.pivot.v1`; event types of R20; the error codes named above.
- Migration: one, `0449_reports.sql`, for four tables, their policies and the result store.
- A tenant that already has a user collection named `reports`, `report-folders`, `report-shares` or `report-runs` is stopped by
  the migrate step `check-system-name-collisions` (p8/09 R1a).

## 8. Docs to update

- `kn-core/CLAUDE.md`, `docs/authorization.md` (Sharing), `docs/system-collections.md`, `docs/errors.md`, a runbook
  `docs/runbooks/reports.md` (background runs, stored results, retention).
- `kn-ui-core/CLAUDE.md`, `kn-sdk-web/CLAUDE.md` (`kn.pivot`), `kn-mcp/docs/agents/reports.md`.
- `.github/security-paths.yaml`: core-authz is whole already; add the transfer, grantee and result files under
  `kn-core/src/reports/` if p11/01 R46's entry does not cover them.
- `inventory/features.yaml`, this status line, and the plan's slice table.

## 9. The review and its answers

An independent session read this spec at `bfcae300f` before it was built and found 5 blockers, 14 things to fix and 7 nits. The
rules above are as amended by the answers.

| Finding | Answer |
|---|---|
| B1. `row_owner_fields` alone gives only part of R3 | Accepted: "is it owned?" is one helper, used wherever a personal row was asked about (R3, R8) |
| B2. Two checks refuse every write below the root before the judge | Accepted (R10) |
| B3. Anonymizing deletes the shares | Accepted: its own step, in one transaction (R16) |
| B4. The root node without `includeBelow` goes around `PUBLISH_REPORTS` | Accepted: refused in both forms (R13) |
| B5. A filter reads a withheld definition | Accepted: `definition` is reduced for every generic read (R25) |
| S1. An owner can lose their own report | Accepted: the owner, and a publisher at the root, always get the definition (R25) |
| S2. The editor's "byte for byte" rule cannot be met | Accepted: no `definition` from an editor it is withheld from (R11) |
| S3. An editor's rename tells the owner's names | Accepted (R10) |
| S4. How a workspace report is made | Accepted (R2, R8) |
| S5. Publish and take-back send the wrong config event | Accepted: both images are judged (R3). The versions written while it was a workspace report stay in its history, which nobody can list |
| S6. No setup audit of workspace reports | Accepted as it is; R20's events are the trail (R3) |
| S7. The record event carries the definition | Accepted: an owned row emits none (R3, R23) |
| S8. The fingerprint misses the report, the tree and the caller | Accepted (R28) |
| S9. Background runs: open it again, `via`, the writer | Accepted. No delegated caller runs in the background, so there is no `via` to keep (R27) |
| S10. A read-only grant can queue work | Accepted: refused with S9 (R27, R44) |
| S11. A raw definition in a drill needs no permission | Accepted: `CREATE_REPORTS` (R30) |
| S12. A portal user cannot open a shared report | Q2 stands: `sharing` admits a portal caller to rows a share names them in, and the report has a portal route (R8, R34) |
| S13. The manifest grant is refused earlier | Accepted (R43) |
| S14. Transfers and names on screen | Accepted (R14). A report serves `ownerName` and `madeByName` to everyone who may open it; the claim that the old owner is told is dropped |
| N1. The run's log row needs a second transaction | It is written after the read snapshot closes; if that write fails, the run answers that failure |
| N2 to N7 | Accepted: writes are the judge's and never `Condition::Shared`'s, the sentence of R8, the fallback name, what a delete takes with it, the migration's number, the two tests |

### What ran

| What | Where | Result |
|---|---|---|
| Unit, DB and fixture tests of §6 | the implementer's laptop, PostgreSQL 15 | pass |
| The 38 `@p11-02` cases (`acceptance/gate/p11.yaml`: api 24, org-tree 2, platform-modules 1, ui-runtime 11) | a native stack (all services in one host `kn`, the shell's image), 2026-12-30 | pass. org-tree and platform-modules ran without the fixtures of phases 5 and 9, which these three cases do not read |
| The same cases in a gate run, both topologies | | not run: `p11.yaml` joins the gate when `distribution.yaml` reaches Phase 11 |
| The Apple app | built for iOS, macOS and watchOS; its unit tests | pass. Never opened by hand or in a simulator; the UI test targets did not run |
