# P8.10 — kn-mcp saved views and record pages: views an admin defines, shown by name in the agent's client

> **Status:** ✅ Built ([#951](https://github.com/kelta-io/kn-dev/pull/951), merged 2026-12-03; implementer, 2026-12-03; §5 Q1–Q4 decided by Craig,
> 2026-12-03, as recommended and as built; §10 lists the departures). **Security slice:** it changes core-authz's view
> admission for a delegated request (spec p5/01 C11, for three new read routes only), adds a
> read-only session to `kn-ui-core` that the view app relies on to never write, and widens what
> kn-mcp's view app draws and opens. Craig reviews this spec, and its code PRs never auto-merge
> (CLAUDE.md rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-core/` (`core-authz` views, `core-api`
> `ui_manifest`, system metadata), `kn-protocol/` (`openapi/core/`, `schemas/ui/`, `schemas/mcp/`,
> `modules/kn-mcp/`, `ui/mcp-view/`), `kn-ui-core/`, `kn-sdk-web/` (`packages/mcp-view/`,
> `packages/blocks/`), `kn-mcp/`, `acceptance/platform-modules/`, `inventory/`, `.github/` ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different
> session (CLAUDE.md → Spec workflow)
> **Reference:** none for the mechanism; today's Kelta draws nothing inside an agent's client. The
> jobs come from p8/08 in use: on staging, from Claude Desktop, `show_view` works, but every view
> is written from scratch. Every claim about kn-dev was checked at `ceb8246e` (`main`).
> **Depends on:** [p8/08](08-mcp-view-app.md) (the view app, the relay, R3's check, R9's
> catalog), [p8/06](06-mcp-admin-read-plan.md) (the meet's read-only side), p2/29 (view
> admission), p2/34 (record pages and `detail.page`), p2/46 (the core's `open`).

"Spec pN/NN" is an earlier slice, and its terms are used as defined there. p8/08's terms (view app,
view tool, relay tool, relayable operation, host policy, excluded blocks) are used as defined
there. "The meet" is p5/01 C11's two-sided decision: the caller as themself, and the install's
delegation profile as a grant set only.

## 0. Why

p8/08 lets an agent show a `view.v1` definition it writes. On staging that works, and it is the
wrong shape for most of what people ask for:

- **Slow and fragile.** To draw one page the agent reads the collection, reads a record or two to
  learn the field shapes, and writes a definition of 10–60 KB. A `$source` path that is wrong by one
  segment draws "No values" with no error the model can see, so it guesses again (§0.1).
- **Different every time.** The same question gives a different page on every run. A team cannot
  rely on "show me the account" looking the same tomorrow.
- **Not the tenant's pages.** A tenant's admins already built the pages their people use: saved
  `ui-views` and, per collection, a record page assigned to `detail.page` (p2/34). The agent cannot
  show any of them. `show_view` refuses `kn.record-detail` (p8/08 R9, because it writes), and a
  delegated token cannot render a saved view (p5/01 C11, `views.rs` `render_view`).

Craig wants a curated experience: **admins define the views, and the agent only picks which one to
show and for which record**, always the same. p8/08 §5 Q1 (Craig, 2026-12-01) already chose the
mechanism: a security slice that admits a delegated token to view admission, proved on the meet, as
p8/06 did for kn-identity's reads, and a `{view}` input for `show_view`.

### 0.1 Speed, today and after

Today's path for "show me order 1234" (estimated from p8/08's docs, the tool shapes and the
staging runs; the implementer records a measured run in §10):

| Step | Tool calls | Model output |
|---|---|---|
| `describe_collection` to learn the fields | 1 | small |
| `get_record` or `list_records` to learn the value shapes and find the id | 1–2 | small |
| `show_view {definition}` | 1 | the definition: 10–60 KB, about 2,500–15,000 tokens |
| fix and retry on `VIEW_INVALID`, or after the person says a tile shows "No values" | 2–6 | the definition again each time |
| **Total** | **about 5–10** | **5,000–60,000 tokens; at 50–100 tokens/s, 1–10 minutes of writing** |

After this slice:

| Ask | Tool calls | Model output |
|---|---|---|
| "show me order 1234" | `show_record {collection, id}`: **1** (plus 1 `search` when the person names the record by text) | about 30 tokens |
| "show me the pipeline dashboard" | `show_view {view}`: **1** (the offered names are in the tool's input schema, R9) | about 20 tokens |

Behind the one call, kn-mcp makes the catalog reads every call already makes (p5/14 C11) plus one
platform read (R6 or R8). The View's own reads go through the relay as before (p8/08 R16a): a record
page with three related lists opens with 4 relays.

### What already exists, and is reused

| Piece | Where | Used here for |
|---|---|---|
| View admission in one proof statement (`PROOF`), its batch form for the manifest (`filter_manifest_targets`) | kn-core `core-authz/src/views.rs` | admitting a saved view on the meet (R5, R6) |
| The meet's read side: `holds_for_read`, `read_intent`, `platform_admin = false` | kn-core `core-authz/src/delegated.rs`; p8/06 R3, R4 | the delegated subject of R5 |
| The record page's resolution: `applicable`, then the render filter, then `resolve` per (slot, area, collection) | kn-core `core-api/src/ui_manifest.rs:106-144`, `core-authz/src/api.rs:904-929`; p2/34 R14–R18 | picking the record page (R8) |
| The default record page: the seeded route `core.app.record` (`/app/o/:collection/:id`), target `kn.record-detail` with its `routes`, `actions` and `slots: true` | `kn-core/metadata/system/records/ui-routes.json:208-240`; kn-shell `pages/blocks.tsx:92-125` | the `default` page (R8) |
| The record page blocks: `kn.record-detail`, `kn.record-header`, `kn.record-section`, `kn.record-field`, `kn.related-list` | kn-ui-core `models/record_detail.rs`, `record_page.rs`; `@kn/blocks` | drawing a record page in the View (R14–R19) |
| Preview's inert actions | kn-ui-core `controller.rs` (`preview`, the `inert` effect, p2/35 R15) | the read-only session's view actions (R14) |
| `show_view`, `view_request`, R3's check, R9's catalog, the View's `Host` | kn-mcp `view.rs`; `@kn/mcp-view` | everything this slice extends |

### Terms

| Term | Meaning |
|---|---|
| offered view | A `ui-views` row an admin marked `offeredToAgents: true` (R1) |
| agent render | The answer of R6 or R8: an admitted definition plus the route paths the View needs to link into the workspace |
| record page | What `/app/o/<collection>/<id>` shows: the caller's winning `detail.page` view of that collection, else the default `kn.record-detail` page (p2/34 R1, R12) |
| read-only session | A `kn-ui-core` session opened with `readOnly: true` (R14) |
| workspace link | A link that opens a Kelta route in the person's browser through the host's `ui/open-link` (R18) |

## 1. Scope

Inventory rows: `mcp.view-app` (its `deferred: saved views by name` line is this slice),
`mcp.agent-parity` (three new operations, R20).

An admin marks a `ui-views` row as offered to agents. kn-mcp lists the offered views the caller may
open in `show_view`'s input, and `show_view {view, params}` sends the name, never a definition. Core
admits the saved view on the meet and answers its definition with the route paths it links to.
`show_record {collection, id}` asks core for that collection's record page, resolved exactly as the
app resolves `/app/o/<collection>/<id>` for this caller. The view app opens either in a new
read-only session of `kn-ui-core`, so `kn.record-detail` and its child blocks draw with no inline
edit, Edit, Delete, record actions or favourite star, and p8/08 R9's excluded list drops it. Record
links, related-list rows and the record header open the record in the workspace through the host.

Out of scope:

- **Writes from a View.** p8/08 §5 Q4 stands: a later slice. A saved view's forms and buttons draw
  inert (R14);
- **Other writing blocks** (`kn.record-list`, `kn.stage-path`, `kn.tree`, `kn.favorite-toggle`): the
  read-only session would let them in, but each needs its own check of what it emits (§5 Q3);
- **Setup views** (`area: setup`): admin UI, never offered (R2);
- **A form page** (`form.page`): it writes;
- **Model-written views** (`show_view {definition}`): unchanged, except that they now also open in
  a read-only session (R14) and contract version 2 (R10);
- **Workspace links from a model-written view:** it still has no routes (p8/08 R10), so it has no
  links. Only an admin-written page links into the workspace (§5 Q4);
- **Realtime, uploads, the scanner, location, ink, remote images and maps:** as p8/08;
- **Validator gaps** that let a definition pass and then draw nothing (a `$source` path that misses
  the result's shape, record blocks with no `kn.record-detail`, an unbounded `timeBucket`): the
  sibling [p8/11](11-view-check-gaps.md), in `core-views`, so R11's check gets them too.

New black-box cases are `acceptance/platform-modules/tests/mcp-saved-views.spec.ts` (JSON-RPC) and
`mcp-saved-views-ui.spec.ts` (browser, p8/08 R23's test host), `forSlice('p8/10')`, and core cases in
`acceptance/api/tests/views/agent-views.spec.ts`. The Phase 8 gate list gains the files.

## 2. Behavior to keep

| # | Rule | Reference |
|---|---|---|
| K1 | Every tool and every relay acts as the caller through the delegated token, decided on the meet: what the person cannot read, the agent cannot show. | p5/01 C11; p8/08 K1 |
| K2 | A view's data is read by the View through the relay, as the caller, admitted only where a tool in the caller's own catalog serves that read. A definition holds no data. | p8/08 R14, K5 |
| K3 | The shell's own view admission is unchanged: `renderUiView` and the manifest keep refusing nothing new and admitting nothing new. A delegated `renderUiView` stays `404` (`views.rs` `render_view`). | p2/29; p5/01 C11 |
| K4 | An unknown, unpublished, inactive, foreign or denied view answers one `404 VIEW_NOT_FOUND`, so a name's existence never leaks. | p2/29 annex §2; `views.yaml` |
| K5 | The record page a person sees in the app for a collection is the one their profile's `detail.page` assignment names, else the default. No per-record variant. | p2/34 R1, R12, R17; §4 |
| K6 | A View never writes: the relay admits `GET` of tier `read` only. | p8/08 R13, R14.4, C6 |
| K7 | kn-mcp keeps nothing between requests; every list is built from the caller's view of the tenant on each request. | p5/14 C11; p8/08 K2 |

## 3. Deliberate changes

### Which views are offered

| # | Rule | Visible? | Why |
|---|---|---|---|
| R1 | **The flag.** The `ui-views` collection gains a boolean field `offeredToAgents`, default `false`, writable by whoever may write the row (`CUSTOMIZE_APPLICATION`, p2/29), with a label and help text in the field catalog ("Agents may show this view"). It is config like the rest of the row: it travels in the config tree and plans (p2/31), and its change publishes the row's `ConfigChanged` (rule 3). The view builder's settings panel shows it as a toggle (`@kn/blocks` builder, p2/35). | yes | Each view is offered by the admin who owns it, per tenant: data, not code (rule 1). `area` cannot say it: an `app` view may be a private dashboard. A setting holding a list of names would drift from the rows it names |
| R2 | **What may be offered.** Offering applies only to `area` `app` and `portal`. A save with `offeredToAgents: true` and `area: setup` is `422 VIEW_NOT_OFFERABLE` at `/data/attributes/offeredToAgents`. The row's `formFactor` must be `standard` (absent counts): a watch view is `422 VIEW_NOT_OFFERABLE` too. Nothing else about the definition is checked at save: core does not know kn-mcp's catalog (R11 checks it at show time). | yes | Setup views are administration, and p8/06 keeps administration to reads the agent already has as tools. A watch layout is not drawn by the web renderer |

### Core: admission on the meet

| # | Rule | Visible? | Why |
|---|---|---|---|
| R3 | **Three new reads, not `renderUiView`.** The agent path is served by three new operations in `kn-protocol/openapi/core/agent-views.yaml`: `listAgentViews` (`GET /api/agent-views`), `getAgentView` (`GET /api/agent-views/{name}`) and `getAgentRecordPage` (`GET /api/agent-record-pages/{collection}`). Each admits a delegated request and every other signed-in member alike. `renderUiView` and `createUiViewValidation` keep refusing a delegated request (K3). | yes | p8/08 §5 Q1 named `renderUiView`. The agent's answer needs two things the shell's does not: the record page's resolution and the route paths the View links to (R18). Adding them to `renderUiView` would give one route two shapes by caller type; three small reads keep the shell's contract fixed. The job Q1 named is unchanged |
| R4 | **One admission.** All three call one new function of `core-authz/src/views.rs`, `Views::admit_for_agent(subject, names)`, built on the existing `PROOF` statement and its fences, so the tenant, user, `API_ACCESS`, published, active and bundle-revision checks are the same statement the shell's render runs. On top of `Proof::visible`, a view is admitted for an agent only when its row has `offeredToAgents = true` (read in the same statement, `$8`), `area` is `app` or `portal` and `formFactor` is `standard`. | no | One proof, one set of fences: the agent path cannot drift from the shell's (p2/29 annex §2) |
| R5 | **The delegated subject.** For `amr` `delegated`: <ul><li>`API_ACCESS` and the user's status are the caller's (the delegation side always holds `API_ACCESS`, p5/01 C11);</li><li>the observed platform-admin grant is taken as `false`, so `MANAGE_TENANTS` opens nothing (p5/01 C11 "never a platform admin");</li><li>the setup bit is `false`: no setup view is offered anyway (R2), and this keeps `setup_access!` from reading the caller's raw profile for a delegated request;</li><li>`requiredPermission`, when set, is held by the **caller's own profile** (`permission_held`, as today). The delegation side does not hold it: `offeredToAgents` is the admin's consent for that view, standing for the delegation side's check (§5 Q1);</li><li>a request that is not delegated (`oidc`, `pat`, `app`) is decided exactly as `renderUiView` decides it, plus R4's conditions, so a person can see the list their agent sees.</li></ul> The source scan of p5/01 C11 (`no_raw_profile_read_for_delegated`) admits this one read of the caller's profile by name, with a comment pointing here. | yes | A view holds no data (K2), so `requiredPermission` gates which page a person may open, not what it reads: every source is read on the meet through the relay. A tenant's own permission can never be in kn-mcp's delegation profile, which is fixed by its package, so requiring it there would make every gated view unshowable. The admin who sets the flag is the one who may also change who sees the view |
| R6 | **`GET /api/agent-views/{name}`** answers `200` with one resource of type `agent-views`, `id` the name, `attributes`: `contractVersion` 1, `displayName`, `description` (the row's, may be `null`), `area`, `viewVersion`, `contentHash`, `definition` (as `renderUiView` serves it), `params` (the `$route` keys the definition binds, sorted, from `core-views`' binding walk), and `routes` (R18). A view R4 does not admit is `404 VIEW_NOT_FOUND`, the same answer for every reason (K4). A failed proof is `503`, as `renderUiView`. `Cache-Control: private, no-store`. No query parameter is admitted (`400`). | yes | The same document discipline as `renderUiView`; `params` tells kn-mcp and the model what to pass (R10) |
| R7 | **`GET /api/agent-views`** answers the views R4 admits for this caller, in one proof statement (the batch form, as `filter_manifest_targets`): resources of type `agent-views` with `displayName`, `description` and `params` only, no definition, sorted by `displayName` then `id`. It pages by `page[size]` (1–200, default 50) and `page[after]` (the last `id`), with JSON:API `links.next`. A tenant with no offered view answers an empty `data`. | yes | kn-mcp lists the offered views without reading 60 KB definitions (R9). The batch proof is the manifest's, so a list of 200 costs one statement |
| R8 | **`GET /api/agent-record-pages/{collection}`** resolves the caller's record page of `collection`, as the manifest resolves `detail.page` for this caller: `ui_manifest::applicable` (active, the caller's profile or none, area `app`), then admission by **R4 without the `offeredToAgents` condition**, then `ui_manifest::resolve`. The shared code is moved into one function of `ui_manifest` that the manifest build and this route both call, so the two orders cannot drift. It answers one resource of type `agent-record-pages`, `id` the collection, with `attributes`: <ul><li>`page` `assigned`, `view` the view's name and `definition`, `viewVersion`, `contentHash` as R6; or</li><li>`page` `default`, `view` `null`, and `definition` the default page: one `kn.page` node holding one `kn.record-detail` whose `collection` is the literal name, `id` is `{"$route": "id"}`, and whose `routes`, `actions` and `slots` are the seeded `core.app.record` route's target params, read from that route row (never copied into code);</li><li>`params` `["id"]` and `routes` (R18).</li></ul> `collection` is checked as `getRecord` checks it: a collection the caller cannot read on the meet, or a system collection, is `404 COLLECTION_NOT_FOUND`. `Cache-Control: private, no-store`. | yes | The record page is not an offered view: an admin who assigned a `detail.page` already decided that is what a record of that collection looks like, to everyone with that profile (K5). Requiring the flag too would show the default page to some and the assigned page to others for the same record. The default is built from the same route row the shell's default reads, so "the same page as the app" holds by construction |

### kn-mcp

| # | Rule | Visible? | Why |
|---|---|---|---|
| R9 | **Listing.** For a caller to whom `show_view` is listed (p8/08 R1), kn-mcp reads `GET /api/agent-views` (one page, `page[size]` = the module setting `max-listed-views`, integer 0–200, default 50; 0 turns the saved-view input off) only for `tools/list` and for a `show_view {view}` call, never for other tools. `show_view`'s input schema then has the `view` member's `enum` set to the listed names, and its description lists each as `name: displayName — description` (description cut at 120 characters). When the list has a `next` link, the description says "more views exist; ask the person for the view's name", and `view` takes any key-shaped name instead of an enum. A platform failure of this read leaves `view` out of the schema for that request and does not fail `tools/list`. | yes | The model picks from what the admin offered, by name, with no extra tool call (§0.1). The read is skipped for every other tool, so the cost lands only where the list is used (p8/08 R16a). A per-request list keeps K7 |
| R10 | **`show_view`'s input** becomes one of two shapes: p8/08's `{definition, title?, params?}`, or `{view, params?}`, where `view` is a `view.v1` key and `params` an object of string values. A call with both `definition` and `view`, or neither, is `INVALID_ARGUMENT`. `structuredContent` moves to `contractVersion` 2, which adds `origin` (`agent` for a definition, `saved` for a view, `record` for R12), `view` (the name or `null`), `routes` (R18; `[]` for `agent`) and `readOnly` (`true`). The View accepts versions 1 and 2. | yes | One tool for "show a view", whichever writes it. The version moves because the View's behavior depends on the new members |
| R11 | **`show_view {view}`.** kn-mcp calls `getAgentView` as the caller. A `404` is the tool error `VIEW_NOT_FOUND` with the text "No view with that name is offered to you; list the offered views in show_view's description". kn-mcp then checks the returned definition with p8/08 R3's checker and catalog, with three changes: (1) an action of kind `navigate` is admitted when its `route` is in the answer's `routes`; (2) `submitForm` and `invoke` actions are admitted, and draw inert (R14); (3) `max-view-bytes` does not apply (core's `ui.views.max-bytes` already bounds a saved definition). A failure is the tool error status `422`, code `VIEW_NOT_SHOWABLE`, one error per diagnostic at its pointer under `/definition`, with the text "This saved view uses something the view app cannot show here; an admin can change it" and the codes p8/08 R3 names (an excluded block, a `module-route` source, a source over a collection that is not one of the caller's non-system readable collections, `rowActions`). A `params` key the definition does not bind, or a bound key missing, is `INVALID_ARGUMENT` naming the answer's `params`. The result's `title` is the row's `displayName`. Its text block is the title, "Your saved view <name>, as you see it in Kelta", and the workspace link of p8/08 R4. | yes | A curated view is either shown the same way every time or refused with a reason an admin can act on, never drawn half-denied. Navigate actions become workspace links (R18) because an admin wrote them; a model-written view still may not navigate |
| R12 | **`show_record`.** A new hand-written tool `show_record`, listed with `show_view` (same condition), `_meta.ui.resourceUri` `ui://kn-mcp/view`, annotations `readOnlyHint: true`, `openWorldHint: false`. Input `{collection, id}`: `collection` with the non-system read enum `get_record` uses, `id` a string of 1–200 characters. kn-mcp calls `getAgentRecordPage` as the caller and runs R11's check on its definition (the default page passes by construction; an assigned page may fail as R11). `structuredContent` is R10's with `origin` `record`, `params` `{collection, id}`, `title` the collection's label (from the catalog read). kn-mcp does not read the record: a missing or unreadable id is the record block's own not-found or denied state in the View, and the text block says so ("If the record does not exist or you cannot read it, the page says so"). Its description says to call it for "show me this record" and to find the id first with `search` or `list_records` when the person names a record by text. | yes | One call per record page (§0.1). Not reading the record keeps the result free of record data (p8/08 R4) and saves a platform read; the View reads it anyway |
| R13 | **Telemetry and limits.** `kn_mcp_tool_calls_total{tool}` gains `show_record`; a new counter `kn_mcp_saved_views_total{outcome}` (`shown`, `not-found`, `not-showable`, `default-page`, `assigned-page`) counts R11 and R12. No name, collection or id is a label (p5/14 C19). The result is bounded by `max-result-bytes` (p8/08 K4). | no | Operators see which path agents use and how often a saved view cannot be shown |

### The view app

| # | Rule | Visible? | Why |
|---|---|---|---|
| R14 | **A read-only session in `kn-ui-core`.** p2/46's `open` input gains `readOnly` (boolean, default `false`). In a read-only session, in one module (`kn-ui-core/src/read_only.rs`): <ul><li>**permissions:** the session's object permissions report `create`, `edit` and `delete` false for every collection, and every field's writability false, whatever the manifest's permissions say. So `can_edit`, `can_delete`, `is_editable` and every block that asks them draw no write control: `kn.record-detail` has no Edit, no Delete, no inline edit and no conflict dialog; `kn.related-list` has no New;</li><li>**record actions:** `model.menu` and `model.actions` are empty and `record_action` emits `inert` `invoke`;</li><li>**favourites:** `model.favorite` is `null`;</li><li>**view actions:** `submitForm` and `invoke` emit `inert`, as preview does (p2/35 R15); `navigate` runs (R18);</li><li>**the guard:** the controller refuses every `http` effect whose method is not `GET` (but for a report's two computations, kn-dev spec [p11/03](../p11/03-ai.md) R8) before it is emitted, and answers the block locally as status `403` with one error `VIEW_REQUEST_REFUSED`, `meta.reason` `read-only`. Own-preference writes (`own_setting`) are refused the same way, which is what the View's host already answered them (p8/08 R11).</li></ul> The View always opens a read-only session, for every origin. | yes | Turning off the write controls one block at a time would leave the next block that writes to chance. One session flag decides the permissions every block already asks, and the guard makes a missed control harmless: nothing but a `GET` leaves the core. It is generic (rule 0): any host that must only read (a kiosk, a shared screen) can use it |
| R15 | **The View's inert toast.** On an `inert` effect the View shows its own toast, "This view only reads here. Open it in Kelta to make changes.", with a workspace link to the view's own page when one is known (R18), else to the workspace. | yes | An admin's button that does nothing must say why |
| R16 | **The catalog.** `kn.record-detail` leaves `packages/mcp-view/src/excluded.ts`, so it is in `kn-protocol/ui/mcp-view/catalog.json` (p8/08 R9). Its reason in the excluded list was "writes by itself"; R14's guard is now the reason it does not. `kn-ui-core`'s `only_excluded_blocks_write_or_use_ports` runs every kept block **in a read-only session** and fails on any non-`GET` `http` effect that reaches the host or any port effect, with no admitted case (the `own_setting` exception becomes the guard's refusal). A second test, `read_only_record_detail_has_no_write_controls`, drives `kn.record-detail` with a full manifest (routes, every permission) and asserts no `edit`, `menu`, `favorite`, `editable` field or related-list `new` in the model. | yes | p8/08 R9's rule stands: a block the View lists is a block it can draw. The read-only session is what makes `kn.record-detail` drawable |
| R17 | **Tabs and slots.** The record page draws in the View as in the app: the header (`kn.record-header` in the `header` slot, else the title), the Details tab with its fields or the `body` slot, the `tabs` slot's `kn.record-section` tabs, collapsible related groups, the rail when it has visible blocks, and History when the collection has `trackHistory`. A tab switch is the core's local state (`tab`), with no read. History's reads are `listRecordVersions` through the relay: where the caller's catalog has no such tool, the History tab shows the denied state, not an error (p8/08 R14.3). The rail is drawn below the body in `sizeClass` `compact` (the View's usual width) and beside it in `regular`. | yes | The person sees the page their app shows. Each piece already has its read path in p8/08; nothing here adds a relayable operation |
| R18 | **Workspace links.** The agent render's `routes` member (R6, R8) is `[{name, path}]`: the name and path of every enabled route of the view's area that the caller's manifest lists (`getUiManifest`'s route filter, decided on the meet), and no other member of the route. The View's synthetic manifest (p8/08 R10) lists them, without targets, so the core builds `link`s and `navigate` effects to them as in the app. In the View, the `Host`'s `navigate {route, params}` builds `{workspace.origin}/{workspace.slug}{path}`, each `:param` replaced by its value percent-encoded once, refuses a path with an unfilled param or a param that is not a string (no link), and sends `ui/open-link` with that URL. `@kn/blocks`' route link in the View is drawn as an anchor labeled by its own text with a trailing "Open in Kelta" icon and accessible name, and its click calls `navigate`, never following an `href` inside the iframe. So a record field's reference, a related-list row and its "View all", and a saved view's `navigate` action all open the workspace in the person's browser. In a read-only session `kn.record-detail`'s model gains `open`, the record's own `detail` route link, which the header draws as an "Open in Kelta" button. A host that does not offer `openLinks` (`hostCapabilities`) draws the links as text with no action. | yes | p8/08 left "navigation into the workspace" out because no agent reads the manifest. Here core sends the route paths with the page, decided for this caller, so the link is the app's own route and the host may still ask the person before opening it. Paths are not secrets: the shell sends them to every signed-in member |
| R19 | **The caption.** p8/08 R8's fixed caption is "Drawn by your agent from your Kelta data" for `origin` `agent`, and "From your Kelta workspace" for `saved` and `record`. No definition can change either. | yes | The caption tells a person whether an admin or the model wrote what they see (p8/08 §9 N8) |

### Contracts, docs, security paths

| # | Rule | Visible? | Why |
|---|---|---|---|
| R20 | **The agent surface.** The three operations are tagged `x-kn-agent` `{expose: tool, tier: read}` and claimed by kn-mcp's hand-written tools in `CLAIMS` (`operations.rs:74`): `listAgentViews` and `getAgentView` by `show_view`, `getAgentRecordPage` by `show_record`. They are **not relayable**: p8/08 R14.3's claimed list does not gain them, so a View cannot open another page by itself. `renderUiView` keeps `never` `refused`, its detail now pointing to this slice. `x-kn-caller: member`. | yes | p8/04's guard needs every operation tagged. A page opens from a model's tool call, never from inside another View |
| R21 | **The docs.** `kn://docs/view-app` gains a first section "Showing a saved view or a record": prefer `show_record` for one record and `show_view {view}` for an offered view; write a definition only when no offered view answers the question. `kn://docs/views` says how an admin offers a view (`offeredToAgents`). kn-mcp's instructions name `show_record`. | yes | Agents choose by the docs; the curated path must be the first thing they read |
| R22 | **The module.** kn-mcp's new version adds the setting `max-listed-views` (R9) to `module-settings.json`; its consent description adds "and the saved views and record pages your admins offer". The delegated grant does not change: the three reads need only `API_ACCESS` and the meet. | yes | Rule 1; the admin who installs kn-mcp sees the new reach |
| R23 | **Security paths.** The code PR adds `/kn-ui-core/crates/kn-ui-core/src/read_only.rs` (the guard a View's no-write rests on) and `/kn-protocol/openapi/core/agent-views.yaml` to `.github/security-paths.yaml`. `core-authz` views, kn-mcp and `@kn/mcp-view` are already listed. | no | Rule 10 |

### Design calls

| # | Call | Why |
|---|---|---|
| D1 | The name crosses the wire, never the definition: kn-mcp sends `{name}` to core and gets back the admitted definition. | A model cannot alter an admin's view, and core decides admission on the live row, as every render does. |
| D2 | A flag per view, not a setting list or `area`. | R1's Why. A list would be a second place that names views; `area` already means who the page is for. |
| D3 | Record pages need no flag. | R8's Why: the assignment is already the admin's decision for that page. |
| D4 | One read-only session flag in the core, not a `readOnly` prop on `kn.record-detail` or a second block. | A prop lives in the definition, which an admin (or, for model-written views, the model) writes, so the View could not rely on it. A second block would fork the record page. The session flag is set by the host alone and covers every block, including the next one that writes. |
| D5 | Saved views are checked by kn-mcp at show time, not by core at save time. | The view app's catalog is kn-mcp's (p8/08 R9): core knowing it would put one module's rules into core (rule 0). R11's error names what to change. |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| Per-record-type record pages | dropped by p2/34; the page is per collection and profile | p2/34 §4 "Record-type key on assignments" |
| A separate "agent layout" per collection | the record page is the app's page; a second layout is a second thing to keep in step | D3 |

## 5. Open questions

For Craig. Each with the extractor's recommendation. **All four decided (Craig, 2026-12-03:
"agree all"): each recommendation stands.**

- **Q1. `requiredPermission` on the caller's side only?** R5 checks a view's `requiredPermission`
  on the caller's own profile and lets `offeredToAgents` stand for the delegation side. This
  departs from p5/01 C11's "a check's permission needs both", for these three reads only.
  *Recommendation:* yes, as R5. The alternative, the meet with p8/06's read semantics
  (`holds_for_read`), refuses every view gated by a tenant's own permission, because kn-mcp's
  delegation profile is fixed by its package and can never hold one. The view's data is still
  read on the meet.
  **Decided (Craig, 2026-12-03):** yes, as R5.
- **Q2. Record pages without a flag?** R8 shows a collection's `detail.page` view whether or not it
  is offered. *Recommendation:* yes (D3). An admin who wants a record page hidden from agents can
  leave the collection out of what the person may read.
  **Decided (Craig, 2026-12-03):** yes (D3).
- **Q3. More writing blocks in the View?** With R14's guard, `kn.record-list`, `kn.stage-path` and
  `kn.tree` could draw read-only too. *Recommendation:* not in this slice. Each emits different
  writes, and each deserves its own `read_only_*_has_no_write_controls` test; one small amendment
  per block when a tenant asks.
  **Decided (Craig, 2026-12-03):** not in this slice. *kn-dev spec [p8/17](17-mcp-view-authoring.md) R17, R18 is the amendment for `kn.record-list`: it draws read-only and leaves the excluded list.*
- **Q4. Workspace links in model-written views?** R18 gives routes only to admin-written pages.
  *Recommendation:* keep it so. A model-written link is a model-chosen URL into the workspace; the
  record page already gives the person the links they need.
  **Decided (Craig, 2026-12-03):** keep it so: links on admin-written pages only.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `agent-views.spec.ts › offeredToAgents defaults false`, `› a config plan carries offeredToAgents`; `core_metadata::views::tests::offered_change_publishes_config_changed` | black-box; kn-core unit |
| R2 | `agent-views.spec.ts › a setup view offered is VIEW_NOT_OFFERABLE`, `› a watch view offered is VIEW_NOT_OFFERABLE` | black-box (negative) |
| R3, K3 | `agent-views.spec.ts › renderUiView still answers 404 to a delegated token`; `kn-core api::tests::route_table` (snapshot gains the three routes) | black-box; kn-core unit |
| R4 | `kn_core::authz_it::agent_views::admission_is_the_render_proof_plus_offered`, `::an_unoffered_view_is_not_found`, `::a_portal_view_opens_only_to_a_portal_user` | kn-core integration |
| R5 | `kn_core::authz_it::agent_views::delegated_is_never_platform_admin`, `::delegated_setup_bit_is_false`, `::required_permission_is_the_callers_own`, `::a_person_sees_the_list_their_agent_sees`; `core_authz::delegated::tests::no_raw_profile_read_for_delegated` (with the one named exception) | kn-core integration; kn-core unit |
| R6, K4 | `agent-views.spec.ts › getAgentView answers the definition, params and routes`, `› unknown, unpublished, inactive, unoffered and denied all answer the same 404`, `› a query parameter is 400`, `› Cache-Control is private, no-store` | black-box |
| R7 | `agent-views.spec.ts › listAgentViews lists only admitted offered views, sorted`, `› pages with page[after] and links.next`, `› no definition in the list` | black-box |
| R8, K5 | `agent-views.spec.ts › no assignment answers the default page from core.app.record's params`, `› the profile's assignment beats the no-profile one`, `› an assignment whose view the caller cannot render falls to the next`, `› an unoffered assigned view is still the page`, `› a system collection is COLLECTION_NOT_FOUND`; `core_api::ui_manifest::tests::record_page_and_manifest_share_resolution` | black-box; kn-core unit |
| R9 | `mcp-saved-views.spec.ts › tools/list puts the offered names in view's enum`, `› max-listed-views 0 removes view`, `› more than the cap makes view free-form and says so`, `› a failed list read leaves tools/list working`; `kn-mcp view::tests::list_read_only_for_tools_list_and_show_view` | black-box; kn-mcp unit |
| R10 | `mcp-saved-views.spec.ts › definition and view together are INVALID_ARGUMENT`; `packages/mcp-view/src/app.test.tsx › contract versions 1 and 2 both open` | black-box; kn-sdk-web unit |
| R11 | `mcp-saved-views.spec.ts › show_view {view} answers origin saved with the row's displayName`, `› an unoffered name is VIEW_NOT_FOUND`, `› a saved view with an excluded block is VIEW_NOT_SHOWABLE with its pointer`, `› a navigate action to a listed route is admitted`, `› a missing bound param is INVALID_ARGUMENT`; `kn-mcp view::tests::saved_check_admits_navigate_and_inert_actions_only` | black-box; kn-mcp unit |
| R12 | `mcp-saved-views.spec.ts › show_record answers origin record with collection and id`, `› a system collection is INVALID_ARGUMENT`, `› show_record reads no record`; `mcp-saved-views-ui › show_record draws the default record page read-only`, `› an assigned record page draws its tabs`, `› a missing id draws the not-found state` | black-box (JSON-RPC and browser) |
| R13 | `kn-mcp metrics::tests::saved_view_outcomes_are_closed_labels` | kn-mcp unit |
| R14 | `kn-ui-core read_only::tests::permissions_report_no_write`, `::non_get_http_never_leaves_the_core`, `::own_setting_is_refused_locally`, `::submit_and_invoke_are_inert`, `::navigate_runs`, `::favorite_and_record_actions_are_absent` | kn-ui-core unit |
| R15 | `mcp-saved-views-ui › an inert button shows the read-only toast with a workspace link` | black-box (browser) |
| R16 | `packages/mcp-view/src/catalog.test.ts › kn.record-detail is kept`; `kn-ui-core models::tests::only_excluded_blocks_write_or_use_ports` (read-only, no admitted case), `::read_only_record_detail_has_no_write_controls`; the `MCP view app` job's diff check | kn-sdk-web unit; kn-ui-core unit; CI |
| R17 | `mcp-saved-views-ui › tabs switch with no relay`, `› History without the history tool shows denied`, `› the rail draws below the body in compact` | black-box (browser) |
| R18 | `packages/mcp-view/src/host.test.ts › navigate opens the workspace URL through ui/open-link`, `› a param is encoded once`, `› an unfilled param opens nothing`, `› without openLinks a link is text`; `mcp-saved-views-ui › a related-list row opens the record in the workspace`, `› the header's Open in Kelta opens the record`; `agent-views.spec.ts › routes holds only name and path of routes the manifest lists for the caller` | kn-sdk-web unit; black-box |
| R19 | `mcp-saved-views-ui › a saved view's caption is From your Kelta workspace`, `› no definition hides it` | black-box (browser) |
| R20 | `scripts/agent_parity.py --check` (the three operations tagged, claimed, not in the relay's list); `kn-mcp view::tests::agent_view_operations_are_not_relayable` | Guards; kn-mcp unit |
| R21 | `kn-mcp resources::tests::index_equals_the_files`, `::the_docs_examples_check` | kn-mcp unit |
| R22 | `kn-mcp lib::tests::module_settings_parse` (with `max-listed-views`), `package::tests::consent_names_saved_views` | kn-mcp unit |
| R23 | `scripts/codeowners.py --check` | Guards |
| K1, K2, K6, K7 | p8/08's `mcp-view.spec.ts` and `mcp-view-ui.spec.ts` stay green; `mcp-saved-views.spec.ts › a saved view's source over a collection the meet cannot read is VIEW_NOT_SHOWABLE` | black-box |

## 7. Contracts touched

- `kn-protocol/openapi/core/agent-views.yaml` (new): the three operations (R3, R6–R8, R20).
- `kn-protocol/schemas/ui/agent-view.v1.schema.json` (new): the `agent-views` and
  `agent-record-pages` resources, `routes` (R6–R8, R18).
- `kn-protocol/openapi/core/views.yaml`: `renderUiView`'s `x-kn-agent` detail (R20).
- `kn-core/metadata/system/collections/ui-views.json`: `offeredToAgents` (R1); its field catalog
  label and help.
- `kn-protocol/schemas/ui/core-input.v1.schema.json`: `open`'s `readOnly` (R14);
  `core-effect.v1`'s `inert` description names the read-only session.
- `kn-protocol/schemas/mcp/view-result.v1.schema.json`: `contractVersion` 2 (R10), `show_record`'s
  input (R12).
- `kn-protocol/modules/kn-mcp/`: a new version with `max-listed-views` and the consent sentence
  (R22).
- `kn-protocol/ui/mcp-view/catalog.json`: regenerated with `kn.record-detail` (R16).
- `kn-protocol/generated/agent-operations.json`, `agent-surface.json`: regenerated (R20).

## 8. Docs to update

- `kn-core/CLAUDE.md`: `core-authz` views (`admit_for_agent`), `ui_manifest`'s shared resolution.
- `kn-ui-core/CLAUDE.md`: the read-only session (`read_only.rs`).
- `kn-mcp/CLAUDE.md`: `show_record`, `show_view {view}`, the setting.
- `kn-mcp/docs/agents/view-app.md`, `views.md`, `instructions.md` (R21).
- `kn-sdk-web/CLAUDE.md`: `@kn/mcp-view`'s workspace links and read-only session.
- `.github/security-paths.yaml` (R23), then `scripts/codeowners.py`.
- `inventory/features.yaml`: `mcp.view-app` loses its `deferred` line and notes this slice.
- `specs/p8/08-mcp-view-app.md`: R9's excluded list and §1's out-of-scope items point here.
- `specs/p8/README.md`: this row's status.

## 9. Review answers

None yet.

## 10. Implementation notes

Written by the implementer: §0.1's measured run (tool calls and seconds, before and after, on a
staging tenant named only in the PR), and any departure from the text above.

**Open questions.** §5 Q1–Q4 are decided (Craig, 2026-12-03: "agree all"), each as recommended,
which is what the build does (Q1: `requiredPermission` on the caller's own profile; Q2: record
pages need no flag; Q3: no other writing block; Q4: no workspace links in a model-written view).

**Measured run.** See the PR description: the "before" path was measured on staging before this
build; the "after" numbers are recorded once the build is deployed there.

**Departures and choices the text left open.**

- **R1.** The view builder's settings panel is kn-shell's (`mfe/setup/src/blocks/builder/PageDrawer.tsx`),
  not `@kn/blocks`': the toggle and its copy (`core.builder.offeredToAgents`, `…Help`) are there.
  The field catalog's label and help are the field's `description` and those messages. R1's unit
  test `core_metadata::views::tests::offered_change_publishes_config_changed` is the DB test
  `kn_core::authz_it::agent_views::offered_change_publishes_config_changed`: the `ui-views` hooks are
  core-authz's, and the event needs the pipeline and the outbox.
- **R2.** The check runs first in the `ui-views` validator `view-definition` (`views::offer_problem`),
  before the definition check, so a watch view is `VIEW_NOT_OFFERABLE` rather than a renderer error.
- **R4.** `$8` of `PROOF` is "also every offered view" (`v.name = ANY($3) OR ($8 AND
  v.offered_to_agents)`): the list's batch. `false` on every other path, so the render's statement
  is unchanged. The offer, area and form factor are read in the same statement and decided by
  `Proof::visible_for_agent`.
- **R5.** The builder's portal preview (`VIEW_SETUP` opens a `portal` view to an `INTERNAL`
  caller) never opens an agent view, for a person or their agent: a `portal` view opens to a
  `PORTAL` caller only, so a person's list is their agent's.
- **R8.** The default page's `componentVersion`s are the tenant's `components` rows for `kn.page`
  and `kn.record-detail` (never copied into code); a missing `core.app.record` row gives a
  `kn.record-detail` with no `routes`, `actions` or `slots`. A record page's `routes` are area
  `app`'s.
- **R9.** `show_view {view}` reads `getAgentView` only, not the list: core decides the name on the
  live row, and the enum only guides the model. The case "a failed list read leaves tools/list
  working" is kn-mcp's unit test `view::tests::list_read_only_for_tools_list_and_show_view`: no
  stack switch makes core's list fail alone.
- **R10.** `show_view`'s input has no top-level `oneOf` (not every client draws a combinator):
  `definition` and `view` are both optional properties and "both or neither" is
  `INVALID_ARGUMENT` at the call. kn-protocol `view-result.v1` holds the exact shape
  (`$defs/showViewInput`, `$defs/showRecordInput`); its `routes` are inline, since kn-mcp embeds
  the file alone.
- **R14.** An own-preference write is refused by kn-ui-core's guard; the View's host answer to a
  non-`GET` stays as a fallback. kn-protocol's `kn.record-detail` render model gains `open`.
- **R17.** The record blocks also read through `@kn/sdk` (history, activity, reference labels):
  the View gives them an `ApiProvider` whose `fetch` is `relayFetch`, a `GET` of `/{slug}/api/…`
  through `view_request` and a `403` for anything else, and a `BlocksProvider` with the result's
  permissions. So every read, the core's and the blocks', is a relay.
- **R18.** `@kn/blocks`' `BlocksNavigation` gains the generic `opensOutside`: a `RouteLink` then
  shows an "Open in Kelta" icon and name and always calls `navigate`. The View's navigation fills
  a listed route's path into the workspace URL.
- **R20.** The parity check is `kn-protocol/scripts/agent-surface.mjs --check` (there is no
  `scripts/agent_parity.py`); the three operations are tagged `tool` `read` with no toolset.
- **R22.** kn-mcp 1.10.0. The consent `description` is at its 1000-character bound, so three of its
  sentences are shortened with the new phrase.
- **K3.** The delegated `renderUiView` case is in `platform-modules`' `mcp-saved-views.spec.ts`
  (it needs the module fixture's delegated token), not in `api`'s `agent-views.spec.ts`.
- **Size.** With the record page and the read-only core the View went 2.7 KB over p8/08 R7's 5 MiB
  raw bound. A read-only session never mounts the rich text editor, so the View's build resolves
  `@kn/blocks`' `RichTextEditor.tsx` to `src/no-rich-text-editor.tsx` (`scripts/build.ts`,
  `noRichTextEditor`), which drops Lexical: about 4.98 MB raw, 1.26 MB brotli.
- **The black-box run (2026-12-07).** `mcp-saved-views.spec.ts` and `mcp-saved-views-ui.spec.ts`
  passed twice in a row on a local all-in-one stack and are the Phase 8 gate list's
  (`acceptance/gate/p8.yaml`, group `mcp-views`; [p8/08](08-mcp-view-app.md) §10 → The black-box
  run). Two defects found there were fixed in that PR. First, R8 and the definition's
  `relatedLists` decided a delegated read on `access::load`'s meet, which loses a read the caller
  has through `VIEW_ALL_DATA`; both now ask the compiled bundle (`Authorization::allows`,
  `read_fields`). Second, R18's related-list rows linked nothing in the View: its routes carry no
  target, so kn-ui-core now falls back to the enclosing detail's `routes.detail`. A record field's
  reference in the View still links nothing (open). Two UI cases were corrected: the assigned
  page's section takes a `kn.record-field` child, and the inert button's view launches a flow the
  case makes (`flow.launch`). The api suite's `agent-views.spec.ts` has not run against a stack.
