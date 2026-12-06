# P8.18 — View rough edges: four places where the view language disagrees with itself

> **Status:** ✅ Built ([#977](https://github.com/kelta-io/kn-dev/pull/977), merged 2026-12-06; implementer, 2026-12-05; spec by the extractor, 2026-12-05). Q1
> (author tokens in `kn.filter-builder`) and Q2 (ISO durations) are taken as recommended: Craig said
> "start the implementations" on 2026-12-05, and may overrule either in review. Not a security slice by itself. Its implementation
> PR still waits for Craig's review: rule R12 changes core-authz's `list_views.rs`, and the kn-ui-core
> changes rebuild the MCP view app (`kn-sdk-web/packages/mcp-view/`), which bundles the core. Both
> are security paths.
> **Repos (directories of the kn-dev monorepo):** `kn-protocol/` (`schemas/ui/view.v1`,
> `list-view-filters.v1`, `ui-hierarchy-levels.v1`, a new `relative-value.v1`, the view corpus,
> conformance files), `kn-core/` (`core-views`, core-authz `list_views`), `kn-ui-core/` (`check.rs`,
> `query.rs`, `models/tree_block.rs`, `models/record_list*.rs`), `kn-sdk-web/` (`@kn/blocks`
> descriptors, `check.ts`, `tree/load.ts`; the built catalogs) · **Extractor session:** the session
> that adds this file · **Implementer session:** a different session
> **Reference:** none. The cases come from a tenant agent that built a CPQ app (quotes, lines,
> bundles) over kn-mcp on 2026-12-05 and reported 14 view-engine gaps. Ten of them need slices of
> their own: p8/15 (editable related list), p8/16 (reactive forms), p8/17 (agent view authoring),
> and member-launchable flows, which has no spec yet. This slice takes the four that are
> inconsistencies, not missing features. Every claim about kn-dev was checked at `2f9f941c`
> (`main`).

## 0. Why

Each case below is a place where two parts of Kelta Next answer the same question differently.
An author, human or agent, learns one rule, then gets refused or silently broken by the other.

1. **`in` takes an array in a list view and a string in a view source** (feedback item 7). A
   list view's filter value is a scalar or an array for a list operator (`list-view-filters.v1`;
   core-authz `list_views::operand` joins an `in` array with commas). A view source's filter
   value is `literalOrBinding`: a scalar or a binding, never an array. core-views' `check_filter`
   (`definition.rs:827`) refuses an array literal: "A filter value is a literal or a binding". So
   a view must write `{"in": "a,b"}`. The runtime already sends an array for `in` as the
   comma-joined wire form (kn-ui-core `controller.rs:3403` `filter_param`, and the query source
   builder at `controller.rs:3500`). Only the check and the schema stop it.
2. **A binding inside a map-typed prop passes the server and breaks the page** (item 11). The
   agent saved a `kn.record-form` whose `fieldControls.<field>.value` was `{"$route": "id"}`. The
   catalog does not mark that member `x-kn-bindable`.
   - The server's props walk (core-views `value.rs` `check`) follows `properties` and `items`. It
     never follows an `additionalProperties` schema, so nothing inside `fieldControls.<field>` is
     checked: no binding position, no type.
   - Both client mirrors do follow it: kn-ui-core `check.rs` `binding_misplaced` (`:283`–`:298`)
     and `@kn/blocks` `check.ts` `propBindingProblems` (`:993`).
   - At run time, kn-ui-core's `contract_broken` (`check.rs:338`) sees the misplaced binding, so
     the form draws as a broken node. The view saved clean and the page showed an error.
   - The binding itself would work: `project.rs` `resolve_value` (`:219`) resolves a binding at
     any depth, and `record_form.rs` `reset_values` (`:280`) takes the resolved
     `fieldControls.<field>.value` as a create's starting value.

   The case is real and common: a create form opened from a parent record wants the parent's id
   from the route. Today authors wrap the form in `kn.wizard` to get it.
3. **`kn.stage-path` refuses field names with an underscore** (item 9). Its `field`, `stageSort`
   and `guidance` use `^[a-z][A-Za-z0-9]*$` (`@kn/blocks` `descriptors/stage-path.ts:3`). A field
   name is `^[a-zA-Z][a-zA-Z0-9_]*$` (core-metadata `fields.rs` `name_matches`, view.v1
   `$defs/fieldName`). No other catalog prop that names a field uses the narrower pattern: every
   other use of it names a state entry or a source.
4. **Relative dates and "the current user" exist in three forms, and list views have none**
   (item 10).
   - Tree levels take the strings `"$today"`, `"$now"` and `"$user"` (`ui-hierarchy-levels.v1`).
     kn-ui-core binds them in `tree_block.rs` `bound_value` (`:219`), and `"$today"` is the UTC
     date (`env.now`'s first ten characters), not the user's.
   - `kn.record-list` `fixedFilters`, menu counts and views take the object `{"$user": "id"}`
     (spec p3/12 D4; `query.rs` `user_filters`, core-metadata `menus.rs` `is_user_token`).
   - A list view's filter is a literal only (`list-view-filters.v1`), so a shared view cannot say
     "expiring in the next 14 days" or "mine".
   - No form has an offset, so even a tree cannot say "in 14 days".

## 1. Scope

Inventory rows: `core.ui-meta.list-views` (relative values in shared views), `shell.tree` (its
filter tokens), `shell.stage-path` (field names). No new row; nothing turns green that was red.

In scope: the four cases above, each fixed in the contract, the server check, both client
checks and the runtime, held together by kn-protocol's corpus and conformance files.

Out of scope:

- **Member-launchable flows.** The feedback's item 4 asked for buttons that run a flow. `kn.button`
  `click` can already run an `invoke` action with the `flow` adapter (`flow.launch`, with its
  confirm dialog, spec p3/12 C13). But the launch reads `GET /api/flows` and posts
  `/api/flow-runs`, and both need `MANAGE_WORKFLOWS` (spec p3/03 R3: "member-launchable flows are
  `later`"). So for a member the button fails at the read. Who may launch which flow, as whom,
  with which tools, is a security slice of its own.
- **Menu counts.** They keep `{"$user": "id"}` with `eq` only (spec p3/12 C10). A date token there
  needs a range operator, which counts do not take.
- **Relative values in view sources.** A view source already has `$formula` (spec p2/16) for a
  computed date and `{"$user": "id"}` for the user. The tokens of R10 are for the stored filters
  that have no binding language: list views, tree levels and `kn.record-list` `fixedFilters`.
- Derived form values, on-change actions and a form's `saved` event: spec p8/16.

## 2. Behavior to keep

### A. View-source filter operands

| # | Rule | Source |
|---|---|---|
| R1 | In `view.v1` `$defs/filter`, the operand of `in`, `containsAny` or `containsAll` may also be a literal array of 1–500 strings, numbers or booleans. Every other operator keeps a scalar literal or a binding. An array on another operator is `VIEW_SOURCE_INVALID` at the operand, "A list value belongs to in, containsAny or containsAll". It covers every source kind with a `filter` (`query`, `aggregate`, `metric`). | case 1; the list-view rule |
| R2 | An `in` array item that holds `,` is `VIEW_SOURCE_INVALID` at the item (`/…/filter/<field>/in/<n>`), because the wire form joins items with commas. This is core-authz `list_views::operand`'s rule. | case 1 |
| R3 | A comma-separated string for `in` stays valid in a view source and in a list view: it is the list grammar's wire form. Both docs (`kn-mcp/docs/agents/views.md`, `list-views.md`) and the schema examples write the array. | consistency |
| R4 | The runtime sends an array operand of `in` joined with commas, and an array operand of `containsAny` / `containsAll` as the JSON array the list grammar reads. This is today's code. A conformance file now pins it for every source kind. | `controller.rs:3403`, `:3500` |

### B. Bindings inside map-typed props

| # | Rule | Source |
|---|---|---|
| R5 | core-views' props walk checks each member of an object that `properties` does not name against `additionalProperties`, when that is a schema. So inside a map-typed prop, a binding needs `x-kn-bindable` (`VIEW_BINDING_POSITION`, `VIEW_BINDING_UNKNOWN` for an unknown tag), and a literal is checked against the member schema (`VIEW_PROP_INVALID`). This is what `check.rs` and `check.ts` already do. The server, both clients and the runtime's `contract_broken` now agree. | case 2 |
| R6 | `fieldControls.<field>.value` is `x-kn-bindable` in `kn.record-form` 1.4.0. p8/16 R26 landed first with the same change (#981), so this slice adds no version of its own. Its schema stays `string`, `number` or `boolean`. | case 2 |
| R7 | As p8/16 R26: a bound `value` resolves when a create starts. While the binding is pending the form waits, as for any pending prop. A binding that resolves to nothing (a missing `$route`, an empty source path) leaves the field at its default. A later change of the binding does not touch the form (`blocks::restarts_on`), so it never overwrites a value the user typed. With `id` set (an edit), `value` is ignored, as today. | `record_form.rs` `start_value`, `blocks::restarts_on` |
| R8 | A bound starting value that the field refuses is the field's ordinary client or server error, as if the user had typed it. Nothing is coerced or dropped silently. | — |
| R9 | No platform-seeded or module-packaged view breaks under R5. At `2f9f941c` the only binding inside a map-typed prop in `kn-core/metadata/system/records/ui-views.json` and `kn-protocol/modules/*/package/records/ui-views.json` is one `fieldControls.<field>.filter` binding, which is bindable. A unit test runs every seeded and packaged view through `core_views::validate`, published, with no error. | the scan |

### C. Relative values in stored filters

| # | Rule | Source |
|---|---|---|
| R10 | One closed grammar, `kn-protocol/schemas/ui/relative-value.v1.schema.json`, has three objects with one member each:<br>• `{"$user": "id"}`: the signed-in user's id (spec p3/12 D4, unchanged).<br>• `{"$today": "<duration>"}`: today in the user's time zone, moved by a signed ISO 8601 duration of years, months, weeks and days (`"P0D"` today, `"P14D"`, `"-P1M"`).<br>• `{"$now": "<duration>"}`: the current instant, moved by a signed ISO 8601 duration that may also have hours and minutes (`"PT0S"`, `"-PT6H"`, `"P1DT12H"`).<br>A duration is what jiff's `Span` parses, at most 100 years, no fractions, no seconds in `$today`. Anything else is `invalidToken`. | case 4 |
| R11 | Where it is allowed:<br>• `$user`: on a LOOKUP to `users`, with `eq` or `neq`.<br>• `$today`: on a DATE or DATETIME field.<br>• `$now`: on a DATETIME field.<br>The two date tokens go with `eq`, `neq`, `gt`, `gte`, `lt` or `lte`. A token is never an item of an `in` array. Anywhere else it is `invalidToken` at the value's pointer, the code menu counts already use (core-metadata `menus.rs`). | — |
| R12 | **List views.** `list-view-filters.v1`'s `value` also takes a `relative-value.v1` object. core-authz `list_views::filter_problems` checks R10 and R11 for a token, then runs a stand-in literal of the field's type (today's date or now) through the list grammar's parser as it does for every value. So a token passes exactly where a literal of that type would. A shared view's tokens bind for each reader: the same view shows each person their own records and their own today. | case 4 |
| R13 | **Tree levels.** `ui-hierarchy-levels.v1`'s filter `value` takes a `relative-value.v1` object. The strings `"$today"`, `"$now"` and `"$user"` are no longer tokens: a string is a literal. Nothing is in production (no expand and contract). The schema example changes to `{"$today": "P0D"}`. The `ui-hierarchy-rules` hook checks R10 and R11 against the level's collection. | case 4 |
| R14 | **Record lists.** `kn.record-list` 1.11.0: `fixedFilters` takes the same three objects. Today it takes `{"$user": "id"}` only. | case 4 |
| R15 | **Binding.** kn-ui-core binds every token in one function, used by the tree, the record list's fixed filters and the list views. `@kn/blocks` `tree/load.ts` mirrors it, checked by one conformance file.<br>• `$today` on a DATE field becomes the date `YYYY-MM-DD`. On a DATETIME field it becomes the instant at which that date starts in the user's zone, in RFC 3339 UTC.<br>• `$now` becomes an RFC 3339 UTC instant.<br>• Calendar steps are jiff's in the user's zone: `P1M` from Jan 31 is Feb 28 or 29.<br>• The zone is the runtime's `Env.time_zone`, the one dates are drawn in.<br>• A token that needs a user, with no one signed in, makes the read return nothing, as `user_filters` does today. | `tree_block.rs:219`, `query.rs:378` |
| R16 | A list binds its tokens once per load: at its first page read. Its later pages and its group totals (`_aggregate`, spec p2/28 C5) use the same values until the list reloads, so a page boundary never moves under the user. | — |

### D. Field names in `kn.stage-path`

| # | Rule | Source |
|---|---|---|
| R17 | `kn.stage-path` 1.1.0: `field`, `stageSort` and `guidance` take view.v1's field-name rule: `^[a-zA-Z][a-zA-Z0-9_]*$`, at most 100 characters, not `links` or `relationships`. The model (`stage_path.rs`) and the web block already read any field name. | case 3 |
| R18 | A catalog test fails when a prop has the pattern `^[a-z][A-Za-z0-9]*$` (the name of a state entry or a source) without `x-kn-state` or `x-kn-source`. At `2f9f941c` the three props of R17 are the only ones that have it unmarked. | keeps case 3 fixed |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A view that saved with a misplaced binding or a bad literal inside a map-typed prop is now refused at save (R5). | yes | Before, it saved, and the page drew the node as broken. A refusal with a pointer is what the author can fix. |
| C2 | The tree's string tokens are retired for the object form (R13). | yes | One grammar across stored filters. Nothing is in production. |
| C3 | The tree's `$today` is the user's date, not the UTC date (R15). | yes | A user west of UTC saw tomorrow's date every evening. |
| C4 | `kn.stage-path` 1.1.0 and `kn.record-list` 1.11.0 widen what they accept (`kn.record-form` 1.4.0 is p8/16's). | yes | A view pinned at the old minor still renders (a descriptor of the same major draws it). |

## 4. Not ported

Nothing: no reference behavior is involved.

## 5. Open questions

For Craig. Each has the extractor's recommendation.

1. **Authoring relative values in the list's filter builder.** R12 lets a list view store a
   token, and agents and config trees can write one. Should a person building a list view in the
   app also be able to choose "Today + N days" on a date field and "Me" on a user lookup?
   **Recommendation: yes, in this slice.** Without it a person can see "expiring in 14 days" but
   cannot make it, and copying an agent's view is the only way. It is one more value kind in
   `kn.filter-builder`: a relative mode with a signed number of days, and "Me".
2. **Duration form.** R10 stores an ISO 8601 duration (`"P14D"`), the standard form that jiff and
   every language read. A plain number of days (`{"$today": 14}`) is simpler for days but cannot
   say "one month" or "six hours". **Recommendation: the ISO duration**, with the builder of Q1
   writing it, so people never type it.

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1, R2, R3 | `acceptance/api/tests/view-rough-edges.spec.ts › an in filter takes an array in a view source`, `› an in item with a comma is refused at the item`, `› an array on eq is refused` | black-box (API) |
| R1, R2, R5 | `kn-protocol/schemas/ui/view-corpus.v1.json`: new cases for each, run by `core_views::tests::view_corpus`, kn-ui-core `admission::tests::view_corpus` and `check.test.ts` | corpus (server and both clients) |
| R4 | `kn-protocol/ui/conformance/query/source-in-array.json` (query, aggregate and metric sources; `in`, `containsAny`) | conformance (kn-ui-core, WASM) |
| R5 | `acceptance/api/tests/view-rough-edges.spec.ts › a binding in a map prop that is not bindable is refused at its member`; `core_views::tests::additional_properties_are_walked` | black-box; kn-core unit |
| R6, R7 | `acceptance/api/tests/view-rough-edges.spec.ts › a record form's starting value may be bound`; `kn-protocol/ui/conformance/render/models/kn.record-form.bound-value.json` (route value, pending source, missing route, a later change of the binding leaves the form as it is, ignored on edit) | black-box; conformance |
| R8 | `kn.record-form.bound-value.json` step "a refused starting value is the field's error" | conformance |
| R9 | `core_views::tests::seeded_and_packaged_views_pass` | kn-core unit |
| R10, R11 | `kn-protocol/ui/conformance/relative-value/tokens.json` (valid and invalid tokens per field type and operator), run by core-authz `list_views::tests`, core-metadata `hierarchies::tests` and kn-ui-core | conformance (server and client) |
| R12 | `acceptance/api/tests/view-rough-edges.spec.ts › a list view stores a relative date and the current user`, `› a token on the wrong field type is invalidToken at the value` | black-box (API) |
| R12, R15 | `acceptance/ui-runtime/tests/list-views.spec.ts › a shared view with $today and $user shows each reader their own rows` | black-box (browser) |
| R13 | `acceptance/config/tests/ui-hierarchies.spec.ts › a level filter takes a relative token, and a $ string is a literal` | black-box (config) |
| R14, R15, R16 | `kn-protocol/ui/conformance/relative-value/binding.json` (DATE and DATETIME, a zone west of UTC near midnight, a month step from Jan 31, no user, pages and counts share one binding) run by kn-ui-core `query::tests` and `@kn/blocks` `tree/load.test.ts` | conformance (kn-ui-core and TS) |
| R17 | `acceptance/api/tests/view-rough-edges.spec.ts › a stage path takes a field name with an underscore` | black-box (API) |
| R18 | `kn-sdk-web/packages/blocks/src/catalog.test.ts › the name pattern is only on state and source props` | kn-sdk-web unit |
| C1 | same as R5 | — |
| C2, C3 | same as R13, R15 | — |
| C4 | `kn-protocol/ui/conformance/render/keys/kn.stage-path.json`, `kn.record-form`'s key file: the new minor renders a view pinned at the old one | conformance |

## 7. Contracts touched

- `kn-protocol/schemas/ui/view.v1.schema.json`: `$defs/filter`'s operand (R1).
- `kn-protocol/schemas/ui/relative-value.v1.schema.json` (new, R10), referenced by
  `list-view-filters.v1`, `ui-hierarchy-levels.v1` and `kn.record-list`'s `fixedFilters`.
- `kn-protocol/schemas/ui/view-corpus.v1.json`: the R1, R2 and R5 cases.
- `kn-protocol/ui/conformance/`: `query/source-in-array.json`,
  `render/models/kn.record-form.bound-value.json`, `relative-value/tokens.json`,
  `relative-value/binding.json`, the key files of the bumped components.
- The component catalogs (`kn-sdk-web/packages/blocks/catalog.json`, `kn-shell/catalog/components.json`,
  `package.v1`'s embedded copy) are regenerated from the descriptors. The MCP view app's catalog
  holds none of the three components; its built bundle follows the kn-ui-core change (security
  path).
- Generated TS types from the schemas (`@kn/protocol`).

## 8. Docs to update

- `kn-mcp/docs/agents/views.md` and `list-views.md`: `in` as an array, the three tokens with an
  example each, bound `fieldControls.<field>.value` for a create form opened from a parent.
- `kn-core/docs/query.md`: the list-view tokens and where they bind (the client).
- `kn-ui-core/CLAUDE.md`: the one token binder.
- `inventory/features.yaml`: the notes of `core.ui-meta.list-views`, `shell.tree` and
  `shell.stage-path`.
- `specs/p3/12-*.md` D4 and `specs/p2/42-tree.md`: a line each pointing here for the token grammar.
- This status line, and the p8 README row.

## 9. PRs

One implementation PR across every directory above. It waits for Craig's review because of
core-authz and the MCP view app's bundle.
