# P3.13 — Flow designer: flows, runs and schedules as setup views

> **Amended by [p8/45](../p8/45-one-authoring-system.md) (2027-01-02):** the designer's undo, drafts, leave question and conflict answer are the shared edit session's.
> **Status:** ✅ Built 2026-11-09: kelta-io/kn-protocol#165; kelta-io/kn-sdk-web#69 (v0.6.0);
> kelta-io/kn-core#179, #181 and #182 (v0.42.0; `kn` is pinned with it and kn-shell v0.8.1 by
> kelta-io/kn-dev#456);
> kelta-io/kn-shell#90, #92 and #93 (v0.8.0, v0.8.1). `acceptance/automation/tests/flow-designer.spec.ts`
> passed 18/18 twice on a local all-in-one test stack at `KN_PHASE=3`, built from those branches.
> Spec reviewed (Craig, 2026-11-09: "auto approve everything"); drafted 2026-11-09. Not a
> security slice: it adds setup blocks behind the setup-grade `MANAGE_WORKFLOWS` (spec p2/41) and
> changes no server authorization. It adds runtime dependencies to kn-shell's setup bundle, and
> kn-shell's dependency manifests are a security path (CLAUDE.md rule 10): that PR names them.
> **Repos:** kn-shell (the blocks `kn.flow-designer`, `kn.flow-run` and `kn.job-runs` in the setup
> bundle, the canvas dependencies, the setup copy), kn-sdk-web (`JsonSchemaForm`'s `field-names` and
> `field-map` widgets), kn-core (the seeded hub category, routes and views, the component catalog
> entries, the `ui-messages` seed, the `layout` check, `trigger-types.inputSchemaAllowed`, the form
> hints on slice 06's and 07's catalog entries), kn-protocol (as spec text until Craig approves),
> kn-dev (`acceptance/automation/`) · **Extractor session:** the Phase 3 planner session, 2026-11-09 ·
> **Implementer session:** the p3/13 implementer session, 2026-11-09
> **Reference:** `kelta-io/kelta` at `f0d4278` — trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths: `UI` = `kelta-ui/app/src`, `FD` = `UI/pages/FlowDesignerPage`, `P` =
`FD/components/properties`, `FEC` =
`kelta-worker/src/main/java/io/kelta/worker/controller/FlowExecutionController.java`, `SJP` =
`UI/pages/ScheduledJobsPage/ScheduledJobsPage.tsx`. Terms of specs p3/01, p3/02, p3/03, p3/07, p3/09
and p3/14 and of spec p2/41 are used as defined there; [`README.md`](README.md)'s design calls 2 and
8 apply.

## 1. Scope

Inventory row: `core.flows.designer`; also the setup page of `core.flows.scheduled-jobs`, whose
route slice 01 left to the generic config editor.

Today an admin draws a flow on a canvas, edits each step in a hand-written panel, sets the trigger in
a side sheet, starts a test run and watches it, and lists a flow's runs. The designer's model drops
data on save, its forms are hard-coded per action, a flow cannot be activated from it, and the run
view draws the current definition instead of the run's (reference findings). Phase 3 rebuilds the
same jobs as data:

- **Seeded setup views** (README design call 8, spec p2/41) in a new hub category, Automation: the
  flow list, the designer, the run monitor, the run screen and the scheduled-jobs page.
- **Three blocks** of the setup bundle: `kn.flow-designer`, `kn.flow-run` and `kn.job-runs`. The
  lists are `kn.record-list` and a scheduled job's form is `kn.config-editor`.
- **Every form from a catalog**: a step's parameters from its tool's `inputSchema` (spec p3/02 C10),
  the trigger from its type's `configSchema` (spec p3/02 C14), test input from the flow's input schema.
- **The document is the model**: the designer edits `definition` in place and keeps every member it
  shows no control for.

Its cases are `acceptance/automation/tests/flow-designer.spec.ts` (`forSlice('p3/13')`), browser
cases in the Phase 3 suite. `acceptance/ui-runtime/` is counted in `acceptance/gate/p2.yaml`, so new
cases there would change a Phase 2 count.

### Terms

| Term | Meaning |
|---|---|
| draft | The designer's working copy of one flow's attributes, unsaved until Save. |
| machine | A state machine (`startAt`, `states`): the definition itself, a parallel's branch or a map's iterator. |
| state pointer | A state's JSON pointer within `definition`: `/states/Check`, `/states/Fan/branches/0/states/A`. |
| path field | A parameter field set to "from the run": its value is a JSONPath, saved as a `.$` key (spec p3/02 C2). |

### Reference findings

1. **Forms are code.** Each task resource has a hand-written panel chosen by a `switch`
   (`P/TaskProperties.tsx:116-201`; `FD/components/PropertiesPanel.tsx:145-182`); only module actions
   are built from a schema, ignoring `required` (`P/ModuleActionParams.tsx:5-16`). A new handler needs
   UI wiring (`.claude/docs/status.md:41`; `playbooks.md:38-41`). Three resources are offered with no
   editor and four handlers are missing from the dropdown (`FD/types.ts:213-249`).
2. **The model loses data.** Property edits never reach the canvas, so the next drag overwrites them
   (`FD/FlowDesignerPage.tsx:138-150`; `FD/components/FlowCanvas.tsx:123-124`). Save drops compound
   choice rules, every `InvokeFlow` field, Map `FailOnPartial` and Pass `Parameters`
   (`FD/definitionConverter.ts:89-98, 286-293, 307-316, 328-329`), and every out-edge after the first
   (`:486-489, 538-540`).
3. **Names break.** Renaming changes a display label only (`P/CommonFields.tsx:39-44`); new ids
   restart at 1 on each load and duplicate existing ones (`FlowCanvas.tsx:56, 219`); there is no way
   to set `StartAt` (`definitionConverter.ts:410-413`); deleting a state leaves dangling transitions
   that the server then refuses.
4. **Parallel and Map are read-only.** Branches and iterators are kept as raw JSON; Map and Parallel
   added from the palette cannot be saved (`FlowCanvas.tsx:220-228`).
5. **Errors are a toast.** Nothing is checked in the browser, and the server's JSON:API errors reach
   the user as a generic toast with no marker on the state (`FlowDesignerPage.tsx:107-109`).
6. **A flow cannot be activated from the UI**: the Activate button is never rendered
   (`FD/components/FlowToolbar.tsx:138-143` vs `FlowDesignerPage.tsx:272-287`), and flows are created
   inactive.
7. **Versions are invisible.** Publish writes a version nothing runs, and no screen lists versions
   (spec p3/02 C4).
8. **Test runs mislead.** Test runs the saved definition while the canvas shows unsaved edits
   (`FlowToolbar.tsx:122-127`); the debug canvas draws the current definition, not the run's
   (`FlowDesignerPage.tsx:404-410`); only a state's last attempt can be opened
   (`FD/components/DebugTab.tsx:117-124`); Retry opens a tab for `undefined`
   (`FD/components/ExecutionsTab.tsx:137-142`).
9. **Runs are per flow and filtered in the browser** over the first 100 (`ExecutionsTab.tsx:41,
   99-105`); there is no monitor across flows. Cancel is offered only while running, though a waiting
   run can be cancelled; Retry offers only `full`.
10. **Dead trigger fields.** The webhook form's path and authentication fields are read by no code
    (spec p3/14 finding 3); a schedule shows "Invalid Date" when the next run is unknown.
11. **No editing aids**: no undo, redo, copy, paste or unsaved-changes guard; steps are added only by
    dragging (native drag and drop, `FD/components/StepsPalette.tsx:93-99`).
12. **Scheduled jobs** are listed with type, cron, active, last run and status, paused, resumed,
    edited and deleted, and their log opens in a modal (`SJP:279-438, 173-210`); the job reference is
    free text and "run now" ran nothing.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| R1 | An admin lists flows with their name and active flag, opens one, creates one and deletes one after a confirmation. | `UI/pages/FlowsPage/FlowsPage.tsx:296-419` |
| R2 | A flow is drawn as a graph of its states and transitions; positions are kept; a flow without positions is laid out automatically. | `definitionConverter.ts:194-221, 391-419`; `FD/autoLayout.ts` |
| R3 | Steps are added from a palette grouped by kind; each state type has a form; a task names what it does and its parameters; data paths, timeout, retry and catch are editable. | `StepsPalette.tsx:21-44`; `P/*` |
| R4 | The trigger is edited per type, with a run-as user, step logging and run-history days. | `FD/components/TriggerEditSheet.tsx:27-42, 84-210` |
| R5 | The definition can be read as JSON. | `FlowDesignerPage.tsx:360-375` |
| R6 | A test run starts with an input and opens a live view: the path taken on the canvas, each step's input, output and error, durations. | `FD/components/TestFlowDialog.tsx`; `DebugTab.tsx`; `FD/components/FlowExecutionViewer.tsx` |
| R7 | A flow's runs are listed with status, test marker, steps, duration and error; a run is cancelled or retried from there. | `ExecutionsTab.tsx:203-275` |
| R8 | A webhook flow shows its URL with a copy button. | `P/TriggerSummaryCard.tsx:40-67` |
| R9 | Only an admin with `MANAGE_WORKFLOWS` opens the flow and scheduled-job screens. | `UI/App.tsx:1006-1050` |
| R10 | Scheduled jobs are listed with type, cron, active flag, last run and status; one is paused, resumed, edited or deleted, and its run log is visible. | `SJP:173-210, 279-438` |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **An Automation hub category with eight setup routes.** kn-core's package seeds the `ui-setup-categories` row `automation` and these `area: setup` routes, each targeting the view of its name, `permissions: ["MANAGE_WORKFLOWS"]`: `core.flows` (`/flows`, hub entry: `kn.page-header`, `kn.record-list` of `flows` with columns `displayName`, `name`, `active`, `updatedAt` and the delete row action), `core.flows.new` (`/flows/new`: `kn.flow-designer` in `mode: new`), `core.flows.detail` (`/flows/:id`: `kn.flow-designer`), `core.flow-runs` (`/flow-runs`, hub entry: C17), `core.flow-runs.detail` (`/flow-runs/:id`: `kn.flow-run`), `core.scheduled-jobs` (`/scheduled-jobs`, hub entry: `kn.record-list` of `scheduled-jobs` with `name`, `jobType`, `cron`, `timeZone`, `active`, `nextRunAt`, `lastStatus`), `core.scheduled-jobs.new` (`kn.config-editor` with `configType: scheduled-jobs`, `mode: new`) and `core.scheduled-jobs.detail` (`/scheduled-jobs/:id`: `kn.config-editor`, then `kn.job-runs`). `/config/flows` and `/config/scheduled-jobs` keep spec p2/19's generic editor. | yes | README design call 8; R1, R9, R10 |
| C2 | **Three blocks of the setup bundle** (`bundle: setup`, `authorPermission: MANAGE_WORKFLOWS`), in kn-shell's `catalog/components.json` and kn-core's `metadata/system/records/components.json`, byte for byte (spec p2/09), each with its props schema, test ids and accessibility notes (§7): `kn.flow-designer` (`flow`, `mode`, and the routes it opens), `kn.flow-run` (`run`, routes, `pollSeconds` 1–60, default 2) and `kn.job-runs` (`scheduledJob`, `runNow` default true, `pageSize` default 10, `pollSeconds`, the flow-run route). Their copy is `ui-messages` keys `core.flows.*` and `core.jobs.*` in both seeds (spec p2/41 C5). | yes | rule 1: the screens are rows, editable in the builder |
| C3 | **Create, copy and delete.** The new-flow form asks for `name`, `displayName` and the trigger (type and config, C10) and posts the flow inactive with the smallest valid definition, `{"startAt": "Done", "states": {"Done": {"type": "succeed"}}}`, then opens it. Copy (the designer's More menu) asks for a name and posts every attribute but `name` and `active`, inactive, then opens the copy; schedules are not copied; the server checks the copy as any create (spec p3/02 C7, D15). Delete confirms with the flow's display name; `409 FLOW_HAS_ACTIVE_RUNS` (spec p3/03 C17) and `409 IN_USE` show the server's detail. | yes | R1; spec p3/02 C5: an inactive copy is how a change is tried |
| C4 | **The document is the model.** The designer loads `definition` and changes it in place, at state pointers. A member it has no control for (`comment`, `resultSelector`, a member a later schema adds) is kept unchanged through load and save; nothing is converted to a node model and back. Every valid document of kn-protocol's `flow-corpus.v1.json` loads and saves unchanged. | yes | finding 2 |
| C5 | **`layout` is a contract.** kn-protocol `flow-layout.v1`: `{"version": 1, "positions": {"<state pointer>": {"x": <number>, "y": <number>}}}`, at most 2000 positions, coordinates finite and within ±1000000; flows.v1's `layout` refers to it, so a layout outside it is refused at `/data/attributes/layout` with the schema's constraint code (spec p2/08). A save writes positions of existing states only; a state without a position is placed by the automatic layout. The engine never reads it (spec p3/02). | yes | rule 9: kn-shell writes what kn-core stores; R2 |
| C6 | **Edits keep the definition well formed by construction.** (a) A new state is named `<Type><n>` (`Task1`, `Choice2`), with the lowest `n` free in the whole definition; renaming a state rewrites every transition to it in its machine (`startAt`, `next`, `default`, a rule's and a catcher's `next`) and its layout key; a name outside the state-name grammar or already taken is refused in the field. (b) A task, pass, wait, parallel or map has `next` or `end: true`, never both: connecting sets `next` and removes `end`; removing the transition sets `end: true`; a second connection from the same handle replaces the first. (c) Each machine marks its start; "Set as start" moves it, and the start cannot be deleted until another state is. (d) Deleting states asks first, naming the states that lead to them; transitions to them are removed (a `next` becomes `end: true`; a catcher, rule or `default` that names them goes). (e) A choice has one out-handle per rule, labelled with the rule, and one for `default`; a task, parallel or map has one per catcher, drawn dashed and labelled with its error names. (f) Pasted states get free names; transitions among them follow, and a transition to a state outside the copy stays only if that state exists where they land. (g) Undo and redo cover every change of the draft, 100 steps deep. | yes | findings 2, 3 |
| C7 | **Parallel branches and map iterators are edited by drilling in.** Opening one shows its machine in the same canvas with a breadcrumb back to its parent; a parallel's panel adds, removes and orders branches; each machine has its own start. The nesting limit is the server's (`flows.definition.max-depth`, spec p3/02 C12). | yes | finding 4 |
| C8 | **Task forms come from the tool's catalog entry.** The palette lists `flow-tools` entries by `category` (those whose `triggerTypes` is empty or names the flow's trigger type), with `displayName` and `description`, and the state types `choice`, `pass`, `wait`, `parallel`, `map`, `succeed` and `fail`. A task's parameters are spec p2/19's generated form (kn-sdk-web `JsonSchemaForm`) over the tool's `inputSchema`; a subflow tool's form is its flow's `inputSchema` (spec p3/02 D7); a tool whose `configEditor` names a component with the placement `flow-parameters` gets that component instead (Phase 3 ships none). Every field has a toggle, value or "from the run": a path field is written as the `.$` key at its depth (spec p3/02 C2, D14) and suggests paths (C9). Retry and catch offer the tool's `errors`, the engine's names (spec p3/03 C6) and `States.ALL`; the tool's `retry`, `timeoutSeconds` and `maxTimeoutSeconds` show as placeholders and limits, and are not written. | yes | finding 1; spec p3/02 C10 |
| C9 | **Path suggestions** list what the run state will hold: `$.input` (the input schema, C10), `$.record` (the fields of the trigger's collection, when the trigger config names one), `$.trigger` (the trigger type's `runState`), `$.run` (`id`, `flow`, `version`, `startedAt`), and each other state's result at its `resultPath`, typed by its tool's `outputSchema`; in a map's iterator also `$.item`, `$.index` and `$.context`. Any path may be typed; the server checks it. | yes | spec p3/02 C13; no variable picker today |
| C10 | **Trigger and settings.** The Settings tab edits `displayName`, `description`, the trigger (type from `trigger-types`; config with `JsonSchemaForm` over its `configSchema`, with `x-kn-ref` pickers and the trigger's collection as the `formula.boolean` context), `runAs` (a picker of the tenant's active users by email, shown when the type `requiresRunAs` or a value is set), `inputSchema` (a table of top-level properties: name, type, required, description and a string enum; deeper schemas as JSON in place), `outputSchema` (JSON), `stepLogging`, `timeoutSeconds`, `retentionDays` (spec p3/04 C17) and the webhook URL (C19). **`trigger-types` gains `inputSchemaAllowed`** (boolean): `manual` and `webhook` true, `record` and `event` false. kn-core's save check reads it: a flow whose trigger type has it false and that sets `inputSchema` is `400 inputSchemaNotAllowed` at `/data/attributes/inputSchema`, so spec p3/07 C2's and spec p3/09 C3's refusals are one check on data with one code (09's `inputSchemaFromEvent` goes). With it false the designer hides the input-schema editor; when the config names a catalog row that has an `inputSchema` (Phase 3: an `event-types` entry, spec p3/09 C2), that schema is shown read-only and types `$.input`. **`JsonSchemaForm` gains two widgets** in spec p2/08's vocabulary: `field-names` (a multi-select of the context collection's fields) and `field-map` (an object keyed by the context collection's fields, one generated field each). Its context collection is the trigger's collection, or in a task form the sibling member named by `x-kn-collection-from`. Catalog hints: spec p3/07's `record` config marks `fields` `field-names` and `condition` `formula.boolean`; spec p3/06's record tools mark `attributes` `field-map` with `x-kn-collection-from: "collection"`. | yes | R4; finding 10; rule 1 |
| C11 | **Save, and errors where they belong.** Save sends one `PATCH /api/flows/{id}` with the changed attributes and `If-Match` (spec p1/03); each save is a version (spec p3/02 C4). The server is the only validator. A `400` at an attribute shows at its field; a `422 FLOW_*` at a pointer in `definition` marks its state (the longest prefix that is a state pointer) on the canvas and in the outline, and the member's field in the inspector. Every error is listed under Problems, where one selects its state and focuses its field; an error without a pointer is a banner. `409 STALE_WRITE` opens a dialog: load the saved version (the draft's definition is offered as JSON to copy) or save the draft over it. Unsaved changes are marked in the header, leaving the route asks first, and the draft is kept among the workspace's drafts of the tab (`BlocksEditing.drafts`, by flow and user) and offered back after a reload; Save, Discard and sign-out clear it. | yes | finding 5; spec p3/02 D1 |
| C12 | **Activation is a switch.** The header's Active switch writes `active` alone with `If-Match`, and is disabled while the draft has unsaved changes ("Save or discard your changes first"). A refusal (spec p3/02 C7: `400` at `/data/attributes/runAs`, `422 FLOW_NOT_RUNNABLE` at a state) shows as C11 shows errors. | yes | finding 6 |
| C13 | **The JSON tab edits.** It shows `definition` as JSON; Apply replaces the draft's definition once the text parses (a parse error shows in place and changes nothing); positions are kept for state pointers that remain. | yes | R5 |
| C14 | **History.** The History tab lists the flow's versions with who and when, a diff with the current version, and revert as a new version under `If-Match`, as spec p2/19's editor does (kn-shell `ConfigHistory`). A revert reloads the draft, asking first when it has unsaved changes. | yes | finding 7; spec p3/02 C4 |
| C15 | **Test runs run the saved version.** Test is disabled while the draft has unsaved changes ("Save to test"). Its dialog builds a launch (spec p3/03 C1, C18): an input form from the input schema (C10), or a JSON editor when there is none or by choice; a record picker when the trigger config names a collection (spec p3/07 C9: the launch names `record`). It posts `flow-runs` with `test: true` and opens the run screen. | yes | finding 8 |
| C16 | **The run screen** (`kn.flow-run`). Header: the flow (link) and version, status, test marker, trigger type, actor and `actorSource`, queued, started and finished times, duration, error name and cause, and links to the parent run, the retried run and the job run. Canvas: the version the run pinned, read from `GET /api/flows/{id}/_history/{flowVersion}` (its definition and layout), read-only; each state shows its latest step's status (succeeded, failed, caught, retrying, running), states not reached are dimmed, and a parallel, map or subflow task links to its child runs (`filter[parentRun]`). When that version cannot be read (the flow was deleted), a notice replaces the canvas. Steps: every attempt in order (`flow-run-steps`, `sort=sequence`) with state, type, tool, status, attempt, caught, retrying and a duration bar; one opens its input, output and error, marked when truncated (spec p3/03 R6). Cancel for `QUEUED`, `RUNNING` and `WAITING` (spec p3/03 C12); Retry for `FAILED` and `CANCELLED`, full or from the failure (C13), opening the new run; `403 RUN_AS_NOT_PERMITTED` and `409` show the server's detail. While the run is not final, the run and its steps are read again every `pollSeconds`. | yes | findings 8, 9; R6, R7 |
| C17 | **The run monitor** is `kn.record-list` over `flow-runs` (spec p3/03 C1): columns `flowName`, `flowVersion`, `status`, `actorSource`, `queuedAt`, `finishedAt`, `stepCount`; filters status (select), runs (select: live, which sends no filter, or test, `test eq true`; spec p3/03 C18) and flow name (text); default sort `-queuedAt`; server-side filtering and paging; a row opens the run screen. The designer's Runs tab is the same list fixed to the flow (`filter[flow]`). | yes | finding 9; R7 |
| C18 | **Schedules.** The designer's Settings tab lists the flow's schedules: `scheduled-jobs` rows of job type `flow.run` whose `parameters.flow` names it (spec p3/03 C16), with cron, time zone, active flag, next run and last status. Add is an inline form (cron, time zone, run-as user, input from the input schema, active) that posts the row with `jobType` and `parameters.flow` set; Edit opens `core.scheduled-jobs.detail`; each row shows `kn.job-runs`. `kn.job-runs` lists one scheduled job's runs (status, trigger, queued, started, finished, error; a `flow.run` run links its flow run), reads them again while one is not final, and offers Run now (`POST /api/job-runs`, spec p3/01 C8; `409 JOB_RUN_IN_PROGRESS` shows its detail). Pausing is the form's `active` (spec p3/01 C9). | yes | README design call 2; R10; finding 12 |
| C19 | **The webhook URL** (spec p3/14 C14) shows in a webhook flow's Settings with a copy button; when it is `null`, the panel says the platform's public base URL (`platform.public-base-url`) is not set. | yes | R8 |
| C20 | **Nothing needs dragging** (WCAG 2.2 SC 2.5.7). An outline lists each machine's states and selects them; Enter on a palette entry adds that state after the selected one, taking over its `next`; the inspector sets every transition with a select; arrow keys move a selected node; Delete deletes; Ctrl/Cmd+C, V, Z, Shift+Z (or Y) and S copy, paste, undo, redo and save. Nodes are focusable and named by state name and type. | yes | finding 11 |
| C21 | **Who sees it.** The routes list only the setup-grade `MANAGE_WORKFLOWS`, so a member's manifest holds none of them and each view answers them `404` (spec p2/41); the data is `MANAGE_WORKFLOWS`-only anyway (spec p3/02 D6, p3/03 C15). There is no read-only mode: whoever reads flows may write them (spec p3/02 D6). | yes | R9; finding: the designer route had a client gate only (`UI/App.tsx:1018-1026`) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| "Generate with AI" (`POST /api/ai/flows/generate`) | not a Phase 3 job; it joins with the AI assistant's slice, writing a draft the designer opens | `FD/components/GenerateFlowDialog.tsx`; `FlowDesignerPage.tsx:216-245` |
| The three-step create wizard | C3: one form | `UI/pages/FlowsPage/CreateFlowWizard.tsx` |
| Publish, version badges | spec p3/02 C4 | `FlowToolbar.tsx:83-88, 122-145` |
| Hand-written resource panels (`P/*Params.tsx`) and the hard-coded resource list | C8: the catalog | `FD/types.ts:213-249` |
| The webhook form's path and authentication fields | dead; the type's `configSchema` is the form (spec p3/14) | `UI/components/flows/AutolaunchedTriggerForm.tsx:52-128` |
| The list page's executions modal and the client-side run filter | C17 | `FlowsPage.tsx:421-432`; `ExecutionsTab.tsx:99-105` |
| The `?executionId=` debug-tab link | the run screen has its own route | `FlowDesignerPage.tsx:38-44` |
| The timeline bar chart | the steps table's duration bars (C16) | `FD/components/ExecutionTimeline.tsx` |
| `validate-cron` on blur | spec p3/01 C9: a save checks the cron | `UI/components/flows/ScheduledTriggerForm.tsx:33-59` |
| Native HTML5 drag and drop | the canvas library's pointer handling, with C20's keyboard paths | `.claude/docs/conventions.md:598` |

## 5. Open questions

None for Craig. Design calls open to review:

- **D1. The canvas is a library.** `@xyflow/react` (MIT: pan, zoom, handles, edges, focusable nodes;
  the reference used it) draws the graph, and `@dagrejs/dagre` (MIT, small) lays out states without
  positions. Both are runtime dependencies of kn-shell's setup bundle only, loaded in a setup block's
  chunk, so no member's browser loads them (spec p2/41 → How admin code stays out). Writing a graph
  canvas would be a project of its own.
- **D2. Drill-in, not nested canvases.** A nested group inside its parent's canvas makes each
  machine's layout and handles interact with the parent's; one machine per canvas keeps one editor
  and simple state pointers.
- **D3. The server is the only validator; a save is the check.** The server never stores an invalid
  flow (spec p3/02 D1), and a second validator in the browser would drift from kn-core's (spec p2/41
  keeps formula checks on the server for the same reason). The designer prevents the mistakes it
  could make itself (C6), so what the server refuses is the author's, shown where it is (C11).
- **D4. Polling, not realtime.** `flow-runs` and `job-runs` are written by the engine and the
  scheduler, not the record pipeline, so they publish no record-change events (spec p2/02). One run
  read every 2 s while it is not final is cheap, and the interval is a prop. Realtime joins if run
  events reach the socket later.
- **D5. Three blocks.** Lists are `kn.record-list` and a scheduled job's form is `kn.config-editor`;
  only the designer, the run screen and a job's runs need code. The designer holds its tabs (Design,
  Settings, JSON, Runs, History) because they edit one draft.
- **D6. `inputSchemaAllowed` is catalog data** (rule 1). The designer must know whether a flow declares
  its input, and specs p3/07 and p3/09 each wrote the refusal in code; one flag serves the server
  and the browser.
- **D7. Only the saved version is tested.** A run pins a version (spec p3/03 C3), and testing unsaved
  edits would need a stored version of an unsaved flow, which spec p3/02 D1 rules out. Disabling Test
  while the draft is dirty says what the reference hid (finding 8).
- **D8. Schedules have an inline form** because the generic editor cannot prefill `jobType` and
  `parameters.flow`; editing an existing row opens the generic editor, so one form owns the rest of
  a row.
- **D9. The draft lives in `sessionStorage`**, under the prefix sign-out clears (a draft can name what
  its author may read): it survives a reload in the tab, ends with the tab or the session and is
  never shared. Saved versions are in the server's history.
- **D10. `flow.invoke`'s `flow` stays a name, not a reference.** Its form is a text field: marking it
  `x-kn-ref` would make every subflow call a dependency edge, and a flow that calls itself (spec
  p3/03's depth test) would be a cycle in the dependency graph.

Implementer's design calls (2026-11-09), each recorded here as the slice built it:

- **D11. The canvas stylesheet is the shell's.** The setup bundle ships no stylesheet of its own, so
  kn-shell's `src/styles.css` imports `@xyflow/react/dist/base.css` (the structural rules only; the
  theme comes from the tokens). The JavaScript stays in the setup bundle (D1).
- **D12. The three blocks are one chunk.** `blocks/flows/index.ts` is their own entry in
  `exposes.json`, so the canvas libraries load only when a flow screen does, never with the other
  setup blocks.
- **D13. The draft key's user is `GET /api/me`'s id.** The block holds no token, and `/api/me` is
  what the shell already reads.
- **D14. Undo covers typing.** Every change is one undo step, but consecutive changes typed in one
  field coalesce into one, so undo restores the field's last value, not one character. The
  shortcuts listen on the window, and are skipped inside a dialog and, for copy and paste, inside
  an editable element (that element's own copy and paste win).
- **D15. A pasted state's name is the lowest free `<Type><n>`** across the whole definition, as a
  palette state's is (C6), so a paste never collides with a nested machine's state.
- **D16. Values or paths at every depth.** The value/path toggle (`flow-param-mode-{pointer}`) sits
  on every scalar field of a tool's form, through `JsonSchemaForm`'s `renderField`, so a nested
  member can read the run as well as a top-level one.
- **D17. The input-schema table's labels name the column** ("Input name", "Input type", "Input
  description", "Allowed values"), so each control's accessible name is unique on the Settings tab.
- **D18. An inline schedule's `name` is generated** (`<flow>-<base36 time>`): the row needs a
  natural key and the author never sees it; the generic editor (Edit) renames it.
- **D19. The run monitor and the Runs tab are `@kn/blocks`' `RecordList`.** The Runs tab is the
  monitor's list with `fixedFilters` `flow eq <id>`; the monitor's "Runs" filter offers "Live" (no
  filter: the route lists live runs alone, spec p3/03 D11) and "Test" (`test eq true`).
- **D20. `kn.flow-designer`'s routes are flat props** (`listRoute`, `flowRoute`, `runRoute`,
  `runsRoute`, `scheduledJobRoute`), like `kn.config-editor`'s, so the builder's route pickers
  edit each one.
- **D21. The flow list is `kn.record-list` alone.** The list block already shows the collection's
  title and the New button (`new-button`), so C1's `kn.page-header` on `core.flows` would repeat
  the heading; `core.flows` is one node, like `core.credentials`.
- **D22. The setup icons are `@kn/ui`'s.** The hub draws only the icon names `@kn/ui` ships:
  the category `automation` is `refresh`, `core.flows` `layers`, `core.flow-runs` `list` and
  `core.scheduled-jobs` `clock`.
- **D23. `layout` is checked by the `flows` save rules.** A JSON field's `schema` documents its shape
  but is not enforced on write by itself, so `core_metadata::flows::Rules` checks `layout` against
  the embedded `flow-layout.v1` and answers its violations at `/data/attributes/layout/…`, with the
  subset validator's codes (`maxValue` for `maximum`).
- **D24. The component catalog and the setup copy are copied from kn-shell into kn-core**, as slice
  p3/05 did: kn-protocol's copy of the catalog is refreshed with its package examples at a kn-core
  release, not per slice.
- **D25. The form hints on the `record` trigger and the `record.*` tools ship with their rows.**
  kn-protocol already marks the tools' `attributes` (`field-map`, `x-kn-collection-from`); kn-core
  seeds neither the `record` trigger type nor the record tools yet, so slices p3/06 and p3/07 add
  the hints with their catalog rows.
- **D26. The setup bundle carries no Node-only code.** A Vite library build leaves
  `process.env.NODE_ENV` as written, and a CommonJS `require` of a shared package (React, which
  the bundle imports from the shell) becomes a `require` that throws in the browser. The canvas
  library's store (zustand's `traditional`, over `use-sync-external-store/shim/with-selector`)
  does both, so the flows chunk threw when it loaded and the designer stayed on "Loading".
  kn-shell's `@kn/mfe-vite` (`knMfe`) defines `process.env.NODE_ENV` from the build mode for every
  bundle, and the setup build aliases the selector shim to a small ES module over React's own
  `useSyncExternalStore`, reading React's default export so the shared React facade needs no new
  name. `check-bundles` gains B13: bundle code that reads `process.env` or holds the bundler's
  `require` shim fails the build.
- **D27. The run screen reads the steps once more when the run turns final.** The steps and child
  runs poll with the run, and a run that finishes between two polls would keep the steps of the
  last poll. Their query keys hold whether the run is final, so the change reads them again; the
  rows on screen stay until the new ones arrive.
- **D28. A canvas node's accessible name contains its visible text** (WCAG 2.5.3, axe
  `label-content-name-mismatch`): the label is the state's name and the same type-and-status text
  the node shows, not a separate wording.
- **D29. A filter with an operator names its field.** RecordList sends every filter with its
  operator (`filter[test][eq]=true`), so `GET /api/flow-runs` treats `filter[test]` and
  `filter[test][<op>]` alike when it decides whether to add its live-only default (spec p3/03 D11),
  and the steps route replaces both forms of `filter[run]`.
- **D30. A catcher's form is the flow language's.** It reads and writes `errorEquals` (spec p3/02
  C16) as comma-separated names, and offers the tool's `errors` and the names kn-core can raise on
  that type of state (spec p3/03 C6). It never offers a name no catcher there can take: the
  run-level ones, a choice's `States.NoChoiceMatched`, a wait's `States.WaitInvalid`. The list is
  `mfe/setup/src/blocks/flows/catchers.ts`; a new engine name is added there too.

## 6. Test map

### Black-box (`acceptance/automation/tests/flow-designer.spec.ts`, `forSlice('p3/13')`)

Browser cases sign in as the tenant admin (`UI_USERNAME`, `UI_PASSWORD`) through the shell
(`support/browser.ts`); fixtures are written through the API as the other automation cases.

| Rule | Test |
|---|---|
| C21 | `flow-designer.spec.ts › a member gets none of the flow screens` |
| C1, C3, R1 | `flow-designer.spec.ts › a new flow from the hub starts inactive with one succeed state` |
| C4, C5, C6, C20 | `flow-designer.spec.ts › a state added from the palette is saved with its transition and position` |
| C8, C9 | `flow-designer.spec.ts › a task's form comes from its tool and a field can read the run` |
| C6, C11, D30 | `flow-designer.spec.ts › a catcher added in the designer is saved and named on the canvas` |
| C6 | `flow-designer.spec.ts › renaming a state rewrites every transition to it` |
| C6 | `flow-designer.spec.ts › deleting a state removes the transitions to it` |
| C6, C20 | `flow-designer.spec.ts › undo restores a deleted state` |
| C11, D3 | `flow-designer.spec.ts › a refused save marks the state and keeps the draft` |
| C11 | `flow-designer.spec.ts › a stale save asks before replacing another version` |
| C12 | `flow-designer.spec.ts › the active switch activates a saved flow` |
| C14 | `flow-designer.spec.ts › history lists each save and reverts one` |
| C15, C16 | `flow-designer.spec.ts › a test run opens the run screen with each step and its snapshots` |
| C16 | `flow-designer.spec.ts › the run screen draws the version the run pinned` |
| C16 | `flow-designer.spec.ts › retry from the run screen opens the new run` |
| C17 | `flow-designer.spec.ts › the run monitor filters by status and keeps test runs apart` |
| C18 | `flow-designer.spec.ts › a schedule added in the designer runs now and shows its run` |
| C1, C18, R10 | `flow-designer.spec.ts › the scheduled jobs page lists every job and runs one now` |
| C20 | `flow-designer.spec.ts › the designer passes an accessibility scan` |

### Internal

| Rule | Test | Where |
|---|---|---|
| C4 | `mfe/setup/src/blocks/flows/document.test.ts › every valid corpus document round-trips unchanged` (kn-protocol `flow-corpus.v1.json`) | kn-shell |
| C6 | `document.test.ts › renaming rewrites every transition and the layout key`, `› next and end stay exclusive`, `› deleting removes transitions and ends predecessors`, `› new names are the lowest free across the definition`, `› pasted states keep only transitions they can`, `› undo and redo restore the draft` | kn-shell |
| C5 | `layout.test.ts › a save keeps positions of existing states only`; `kn_core::authz_it::flows::a_layout_outside_its_schema_is_refused` | kn-shell; kn-core |
| C7 | `document.test.ts › branches and iterators are edited at their pointers` | kn-shell |
| C8 | `parameters.test.ts › a path field writes a .$ key at its depth and back`, `› a subflow tool's form is its flow's input schema`, `› placeholders are not written` | kn-shell |
| C9 | `paths.test.ts › suggestions come from the input, record, trigger, run and earlier results` | kn-shell |
| C10 | `JsonSchemaForm.test.tsx › field-names offers the context collection's fields`, `› field-map keys are the context collection's fields` | kn-sdk-web |
| C10, D6 | `core_metadata::flows::tests::input_schema_allowed_is_read_from_the_trigger_type`; `kn_core::authz_it::flows::input_schema_follows_the_trigger_type`; the catalog drift test for `trigger-types` | kn-core |
| C11 | `problems.test.ts › a pointer marks its state and field`, `› an error without a pointer is a banner`; `draft.test.ts › a refused draft survives a reload in the tab` | kn-shell |
| C6, D30 | `Inspector.test.tsx › an added catcher takes every error and goes where it is sent`, `› a stored catcher shows its errors, and an edit writes errorEquals alone`, `› a change from elsewhere replaces the typed errors`, `› removing the last catcher removes the member`, `› the canvas names the errors a catcher takes`; `catchers.test.ts` | kn-shell |
| C16, D27 | `FlowRun.test.tsx › the steps are read once more when the run turns final` | kn-shell |
| C17, D29 | `kn_core::flow_runs::tests::the_run_list_hides_test_runs_unless_asked`, `…::the_steps_link_filters_on_its_run_alone` | kn-core |
| C16, D4 | `FlowRun.test.tsx › polling stops when the run is final`, `› a deleted flow's run shows its steps without a canvas`, `› cancel and retry follow the status`, `› a failed run offers retry and no cancel` | kn-shell |
| C18 | `JobRuns.test.tsx › run now posts a job run and shows a refusal` | kn-shell |
| C1 | `ui_routes::tests::seeded_hub_entries_match_the_golden` (the three hub entries); spec p2/41's `setup_rows_target_views` | kn-core |
| C2 | `distribution.py check` (the component catalog and the setup copy byte-equal); the catalog's own checks (test ids, accessibility notes, `authorPermission`) | kn-dev; kn-core |
| D26 | `scripts/check-bundles.test.mjs › B13: bundle code reading process.env or requiring a module`; `mfe/setup/src/esm/with-selector.test.tsx`; `packages/mfe-vite/src/mfe.test.ts › replaces process.env.NODE_ENV with the build mode`; `check-bundles.mjs` B13 on every build | kn-shell |

## 7. Contracts touched

kn-protocol (spec text until Craig approves):

- `schemas/flows/flow-layout.v1.schema.json` (C5); `schemas/config/types/flows.v1.schema.json`:
  `layout` refers to it.
- `schemas/catalogs/trigger-types.v1.schema.json`: `inputSchemaAllowed` (boolean, required in
  package rows); `manual` true (spec p3/02), `record` false (p3/07), `event` false (p3/09),
  `webhook` true (p3/14).
- Spec p2/08's `x-kn-widget` values `field-names` and `field-map`, and `x-kn-collection-from` (the
  sibling member that names the context collection).

kn-core package data:

- `ui-setup-categories` `automation`; the eight routes and views of C1.
- `components`: `kn.flow-designer`, `kn.flow-run`, `kn.job-runs` (C2). Test ids: `flow-designer`,
  `flow-designer-save`, `flow-designer-test`, `flow-designer-active`, `flow-designer-dirty`,
  `flow-designer-more`, `flow-designer-copy`, `flow-designer-delete`, `flow-designer-tab-{design|settings|json|runs|history}`,
  `flow-palette`, `flow-palette-state-{type}`, `flow-palette-tool-{key}`, `flow-canvas`,
  `flow-node-{state}` (with `data-start`, `data-problem`, `data-status`), `flow-breadcrumb`,
  `flow-outline`, `flow-outline-{state}`, `flow-inspector`, `flow-state-name`,
  `flow-state-set-start`, `flow-state-delete`, `flow-state-next`, `flow-param-mode-{pointer}`,
  `flow-problems`, `flow-problem` (with `data-code`, `data-state`), `flow-json`, `flow-json-apply`,
  `flow-conflict`, `flow-conflict-load`, `flow-conflict-overwrite`, `flow-draft-restore`,
  `flow-confirm`, `flow-new`, `flow-new-create`, `flow-settings`, `flow-schedules`,
  `flow-schedule-add`, `flow-schedule-save`, `flow-schedule` (with `data-id`), `flow-test-dialog`,
  `flow-test-run`, `flow-run` (with `data-status`, `data-run`), `flow-run-canvas`,
  `flow-run-version-missing`, `flow-run-steps`, `flow-run-step` (with `data-state`, `data-attempt`,
  `data-status`), `flow-run-step-input`, `flow-run-step-output`, `flow-run-step-error`,
  `flow-run-cancel`, `flow-run-retry`, `flow-run-retry-full`, `flow-run-retry-from-failure`,
  `job-runs`, `job-runs-run-now`, `job-run` (with `data-status`). The implementer may rename one in
  the slice's PR, changing the cases with it.
- `ui-messages` keys `core.flows.*`, `core.jobs.*` (`metadata/ui-messages.en.json`, equal to kn-shell's
  `mfe/setup/messages/en.json`).
- Form hints: `trigger-types` `record` (`fields`: `field-names`; `condition`: `formula.boolean`) and
  the `record.*` tools' `attributes` (`field-map`, `x-kn-collection-from: "collection"`).

## 8. Docs to update

kn-shell `CLAUDE.md` (the setup bundle's flow blocks, the canvas dependencies) and `docs/` for the
designer; kn-sdk-web `CLAUDE.md` (the two widgets); kn-core `CLAUDE.md` and `docs/flows.md` (the
layout contract, `inputSchemaAllowed`, the seeded screens); `acceptance/automation/README.md` (the UI
environment and the browser cases); `inventory/features.yaml` `core.flows.designer` (`planned: slice
p3/13`) and the note on `core.flows.scheduled-jobs`; this status line and the README's row 13.
