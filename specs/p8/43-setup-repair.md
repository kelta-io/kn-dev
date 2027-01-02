# P8.43 — Setup repair: forms, labels, help text and dead links

> **Status:** 🟡 Built, PR in review.
> **Security slice:** it touches listed paths (`ui-routes.json`, the org collections' definitions,
> the kn-files and kn-mcp packages, generated agent files; §7), so the PR waits for Craig's review
> (rule 10).
> **Repos (directories of the kn-dev monorepo):** `kn-shell/` (the setup bundle), `kn-sdk-web/`
> (`JsonSchemaForm`, the formula editor), `kn-core/` (definitions, seeded rows), `kn-protocol/`
> (schema titles, module packages, generated files), `acceptance/`. One PR ·
> **Extractor session:** the session that adds this file · **Implementer session:** a different one.
> **Reference:** none needed. This slice finishes p2/19 R3 and repairs seeded data; it adds no job.
> **Source checked:** kn-dev `main` at `5700f045f`, on 2027-01-01. §0 was read from the code and
> counted by script.

**Depends on:** p2/08, p2/19, p8/22, p8/40 (built).

## 0. Why

Setup shows an admin the table, not the task, and some of it does not work. A redesign around use
cases is a later slice. This one repairs what is there, and every later screen uses the repair.

| # | Observation | Where |
|---|---|---|
| E1 | The generated editor draws a choice as an empty text box. 15 fields of 21 config types limit their value with an `enum` (client type, link rule, connector kind, approval locking, …) and the admin must know the words. p2/19 R3 promised enums, references and schema-from settings; they were never built. p8/22 drew them only in the core's form, and this editor uses React `RecordForm`. | `kn-sdk-web/packages/blocks/src/FieldControl.tsx` `Control`; `kn-shell/mfe/setup/src/blocks/config/ConfigEditor.tsx` |
| E2 | A reference by key is a text box too: 13 fields (credential, job type, connector API, prompt model, …). | same |
| E3 | 25 `JSON` fields of those types have a published schema, and `JsonSchemaForm` can draw it. Only 4 are drawn, because `schemaFieldsOf` admits a schema only when it names a field or holds a formula. 3 have an editor of their own; 18 are raw JSON, and R3 draws 17 of them (R4 names the other). | `kn-shell/mfe/setup/src/core/schemaFields.tsx` `schemaFieldsOf` |
| E4 | `scheduled-jobs.parameters` is raw JSON, though its schema is in the chosen job type (`x-kn-schema-from`). No UI code reads that annotation. | `kn-core/…/core-metadata/src/schema.rs` |
| E5 | No system field has a display name: 0 of 1,335 fields in 120 collections. Every form, list and record page shows `recordEditability`, `createdAt`, `orgNodeId`. | `kn-core/metadata/system/collections/`; `core-model/src/spec.rs` `FieldSpec::label` |
| E6 | Help text is written for developers. About 1,740 served texts cite a spec or a rule number ("spec p10/14 R15"), and they show under inputs, in Settings, in the permission matrix and in the flow designer. | `kn-core/metadata/system/`, `kn-protocol/modules/*/package/` |
| E7 | Ten packaged lists open nothing. On four tabs of Calendars, and on its cutoffs, New, a row and Edit lead back to the same list, so a calendar can be made only in the Resource browser. A row of the connector request log, the orphan events and the LLM calls does the same. The last two, retention policies and erasure rules, name a route that does not exist. | `ui-views.json` `core.calendars`, `core.calendar-cutoffs`, `core.connectors`, `core.llm-models`, `core.erasure` |
| E8 | The cutoffs screen has no menu entry and no link to it. | `ui-routes.json` `core.calendar-cutoffs` |
| E9 | Setup's home page lists "Request" and "Endpoint requests" with `href="#"`: their paths need a parameter. The palette and the breadcrumb's home leave such routes out; the home page does not. | `kn-observability`'s `ui-routes.json`; `SetupDirectory.tsx` |
| E10 | Mail templates, shared picklists, record buttons and decision tables have no menu entry. | `ui-routes.json` |
| E11 | The field panel asks for the API name first and does not derive it. A missing display name is marked off screen, so "Add field" seems to do nothing. The optional "Applies when" formula says "(required)". | `kn-shell/mfe/setup/src/core/FieldDialog.tsx`; `kn-sdk-web/…/formula/FormulaEditor.tsx` |

## 1. Scope

Inventory rows: `shell.setup-hub`, `core.audit.setup-audit-trail` (the generated editors),
`core.calendars.data`, `core.metadata.fields`. All stay `complete`.

An admin can fill every generated Setup form without knowing a stored word wherever the platform
already publishes the choices, reads labels and help in plain words, and never meets a link that
goes nowhere. No API operation, stored value or permission changes. Gate suite moved: `ui`.

**Where the work goes.** The editor already loads the type's JSON Schema, and `JsonSchemaForm`
already draws selects, pickers, lists and nested objects from one. So the repair widens which fields
go to `JsonSchemaForm`. It adds no component. `FieldControl` does not change, and `RecordForm` only takes R8's heading.
When the editor later moves to the shared core's form, the same field editors go with it.

## 2. Behavior to keep

All of p2/19 (R1–R6, R12, R14), p2/33 (R32, R33), p5/05 C14 and p8/40 (R4, R8, R31, R32) stays: one
editor for every type, `fieldEditors` win over anything generated, unsaved input is guarded, and the
server's validator is the authority. What follows is new or finishes them.

### The generated form

| # | Rule |
|---|---|
| R1 | **Choices.** A writable `STRING` field whose served property has a non-empty `enum` is a select with the values in served order. An optional field also offers the empty choice. A stored value the list lacks stays selected and is offered until it is changed. |
| R2 | **References by key.** A writable `STRING` field whose property has `x-kn-ref` with `by: "key"` and no `within` is a picker over that type, and the form stores the key. An option shows the target's display name, and the key when they differ. When `x-kn-ref` has `credentialTypes`, only credentials of those types are offered. When the caller may not read the target, the field is a text box and says that the choices cannot be read. |
| R3 | **Structured values.** A writable `JSON` field whose property has a schema is drawn from it: nested fields, lists with add, remove and move, a choice of shape. A list of unique values from an `enum` is a set of checkboxes. A member with no schema of its own is JSON text. |
| R4 | **JSON text stays** for a field with no schema, and for one whose schema refers back to its own root (`message-templates.variables`, which holds a JSON Schema). Text that does not parse shows an error at the field and is not sent. |
| R5 | **Schema from another item.** A `JSON` field with `x-kn-schema-from` is drawn from the schema at `pointer` in the item its `field` names. Until an item is chosen, the field says what to choose first ("Choose Job type first"). When the choice changes, the members the new schema also has are kept and the others are dropped. An item whose schema has no members shows "Nothing to set". |
| R6 | **Opening changes nothing.** Opening and saving an item without touching a structured field sends no value for it. An edit keeps every stored member the schema does not name. Emptying a required list sends `[]`; emptying an optional one sends `null`. |
| R7 | **Choices hidden in a pattern** become an `enum` in the definition, with the same values: `calendar-days.kind`, `cutoff-rules.{anchor, roll}`, `decision-tables.{hitPolicy, noMatch}`, `period-schedules.unit`, `scheduled-jobs.{overlap, missedRuns, onNonWorkingDay}`. `llm-models.protocol` becomes a reference by key to `llm-protocols`. |
| R8 | **Heading.** `kn.config-editor` takes an optional `newTitle`. Each seeded `*.new` view sets it to its route's title ("New lifecycle", not "New Lifecycles"). Without it the heading is "New item in {collection}". The heading is the record form's, so `RecordForm` takes it as a code-only prop. |

### Labels

| # | Rule |
|---|---|
| R9 | Every field of a system or packaged collection is served with a display name in words, in the collection definition, the type's schema and the `fields` row. This covers the four audit fields and the kernel's collections. |
| R10 | The name comes from the definition's `displayName`, else from the API name by one rule, applied once when the collection is registered: split at capitals, lower case, a capital first letter (`recordEditability` is "Record editability"); known initialisms in capitals (`ID`, `URL`, `URI`, `API` and their plurals, `IP`, `TTL`, `MFA`, `OIDC`, `JWKS`, `ACR`, `AMR`, `DPoP`, `HTML`, `PDF`, `JSON`, `SQL`, `HTTP`, `LLM`, `UI`, `SMS`, `CSV`); and a reference loses a last `Id` (`collectionId` is "Collection"). Where the rule reads badly, the definition sets `displayName`. |
| R11 | No two fields of one collection have the same display name. |
| R12 | Every member of a schema R3 or R5 draws has a `title` in words, and an `x-kn-order`, in its source file. The server's JSON holds members by name, so without the order a form would list them by letter. |
| R13 | A tenant's own field without a display name is served as today. So are the fields the platform adds to a tenant's collection (the audit fields, the org node): naming them would change export headers and what the report assistant is sent. |

### Help text

| # | Rule |
|---|---|
| R14 | No text served to a person names a spec, a rule number or a decision. This covers the descriptions of collections, fields, settings, permissions, event types, job types, flow tools, credential types, field types, components, views, routes and the schemas R3 draws, in the core's package and every module's. |
| R15 | The sentence that remains says what the value does and its limits. A constraint a writer needs is kept in words ("At most 10"). A reference to the spec is deleted, not moved: the spec names the field, and git holds the history. |

### Links

| # | Rule |
|---|---|
| R16 | **Calendars can be edited.** Calendars, work weeks, days, schedules and cutoffs each have a New and an edit route on `kn.record-form`, and their lists link to them. Each of the five has one form view for both its routes: a form's `routes` are literals, which the package check holds, so one view cannot serve five lists. `MANAGE_CALENDARS` still decides who may save. |
| R17 | **Cutoffs is the fifth tab** of Calendars. `/calendars/cutoffs` keeps working. |
| R18 | **Log rows open.** The connector request log, the orphan events and the LLM calls each get a read-only detail route, and their lists have no New or Edit. The connector detail routes ask for `VIEW_SETUP` (a setup route takes only a setup permission) and the LLM call's for `MANAGE_WORKFLOWS`; the rows keep the permission of their log. |
| R19 | A row of retention policies or erasure rules opens its editor. |
| R20 | **Setup's home page lists only routes that open without a parameter**, by the rule the palette and the breadcrumb's home use. The two `kn-observability` routes lose their `setupCategory`. |
| R21 | **A packaged list never leads nowhere.** Every route a packaged view names exists in the packages it ships with, and a list's `detail`, `new` and `edit` are not the list's own route. A test holds this for every package. |
| R22 | **A Setup tab is in the address** (`?tab=<value>`), as a record page's is (p2/34 R21). Reload and Back return to it, and an unknown value opens the first tab. |

### Entries and the field panel

| # | Rule |
|---|---|
| R23 | Four entries open the generated editor of a type that had none: **Message templates** (`/message-templates`, User interface), **Record buttons** (`/record-buttons`, User interface), **Shared picklists** (`/shared-picklists`, Data model) and **Decision tables** (`/decision-tables`, Automation). Each is one route row that targets `core.config-editor` with the type as a parameter value, and needs `VIEW_SETUP`, which is the types' read permission. |
| R24 | The field panel and the wizard's dialog ask for the display name first. While a new field's API name has not been typed in, it follows the display name by the rule the collection wizard uses for a collection's name ("Due date" gives `due_date`). |
| R25 | A refused "Add field" or "Save" moves focus to the first field with an error, and so scrolls it into view. |
| R26 | A formula editor marks its expression required only where the host says so. "Applies when" does not. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | `displayName` of a system field is words, not its API name; `title` in a type's schema is the same. Lists, reports and the agent tools that show a label change with it. | yes | R9. The attribute name is unchanged, and clients address fields by it. |
| C2 | A value outside the lists of R7 is refused with the `enum` code instead of `pattern`, at the same pointer and status. | yes | R7. |
| C3 | Descriptions are shorter. | yes | R14. |
| C4 | The stored value of a structured field is rewritten as the form builds it: an optional list that is emptied becomes `null`. | no | R6. |

## 4. Not done

| What | Why |
|---|---|
| The 25 `JSON` fields with no schema: `ui-routes.permissions`; `oidc-providers.acrValues`; `scheduled-jobs.fanOut`; `analytics-schemas.{views, policy}`; `connectors.{operations, operationSettings, allowedCallers, retry, limits, record, inbound}`; `llm-models.{defaults, limits, pricing}`; `llm-prompts.{variables, outputSchema, parameters}`; `seal-rules.{operations, allowedFields}`; `snapshot-specs.{params, settings, config, records}`; `message-templates.channels` | Each needs a contract first (rule 9), and the server then checks writes by it. The next slice (Q1). |
| Work days and days of the month in a calendar stay JSON text | Same reason. Their help text shows an example. |
| Words for the values of an `enum` | The value is what the API, the config files and the help text use. p8/22 §4 left it out too. |
| Hiding fields that do not fit the chosen kind (a password method's provider) | System collections have no `applicableWhen`, and it is a write rule as well as a display rule (p8/13). It belongs to the sign-in and integration screens. |
| Moving the editor to the shared core's form; workspaces, a Setup home by task, Setup search, "where used" | Later slices of the redesign. |
| A mail template editor | R23 makes the type reachable; its body stays text. |

## 5. Open questions

For Craig. Each with a recommendation.

- **Q1. Should the 25 fields without a schema be in this slice?** *No: make them the next one.* They
  cover most of connectors, LLM models and prompts, seal rules, analytics and snapshots, so those
  forms improve only in part here. But each schema becomes a server rule, and connector settings are a
  security path. Keeping them apart lets this repair ship sooner. **Decided (Craig, 2027-01-01): as
  recommended.**
- **Q2. Are the names and places of the four new entries right (R23)?** *As written.* "Record buttons"
  and "Shared picklists" are the words an admin would look for; the types stay `ui-record-actions`
  and `global-picklists`. **Decided (Craig, 2027-01-01): as written.**

## 6. Test map

`ui` is `acceptance/ui/tests/admin/`. Every acceptance case is `forSlice('p8/43')`.

| Rule | Test | Where |
|---|---|---|
| R1 | `setup-forms.spec.ts › a choice is a select with the served values`; `schemaFields.test.tsx › a stored value the enum lacks stays offered` | ui; setup unit |
| R2 | `setup-forms.spec.ts › a reference by key is picked by name and stored by key`; `schemaFields.test.tsx › offers only credentials of the allowed types`, `› a target the caller may not read leaves a text box that says so` | ui; setup unit |
| R3 | `setup-forms.spec.ts › a connected app is created with no JSON typed`; `JsonSchemaForm.test.tsx › a unique list of enum values is checkboxes` | ui; `@kn/blocks` unit |
| R4 | `schemaFields.test.tsx › a schema that refers to its own root stays JSON text`, `› a field without a schema stays JSON text`, `› text that does not parse is an error and is not sent` | setup unit |
| R5 | `setup-forms.spec.ts › a job's parameters follow its type`; `schemaFields.test.tsx › keeps the members the new schema also has` | ui; setup unit |
| R6, C4 | `setup-forms.spec.ts › saving an untouched structured value leaves it as stored`; `schemaFields.test.tsx › keeps members the schema does not name`, `› an emptied list is [] when required and null when not` | ui; setup unit |
| R7, C2 | `setup-forms.spec.ts › the served schemas list the choices patterns hid` (and its refusal); kn-core `authz_it::llm::a_model_names_a_protocol_of_the_catalog` | ui; kn-core database |
| R8 | `setup-forms.spec.ts › a create form is headed in the singular`; `ConfigEditor.test.tsx › without newTitle the heading names the collection` | ui; setup unit |
| R9, R11, C1 | `setup-words.spec.ts › every config type's fields are named in words, once each`; kn-core `core_model::registry::tests::every_system_field_has_a_unique_label_in_words` (all collections, audit fields and kernel included) | ui; kn-core unit |
| R10 | `core_model::labels::tests::{words_from_an_api_name, initialisms_stay_capital, a_reference_loses_its_id, a_display_name_wins}` | kn-core unit |
| R12 | `kn-protocol/scripts/served-text.test.mjs › every member a generated form draws has a title in words` | kn-protocol |
| R13 | `core_model::registry::tests::a_tenant_field_without_a_display_name_is_served_without_one` | kn-core unit |
| R14, R15, C3 | `setup-words.spec.ts › no served text cites a spec`; `kn-protocol/scripts/served-text.test.mjs › no packaged text cites a spec or a rule`; kn-core `core_model::registry::tests::no_description_cites_a_spec` (the kernel's) | ui; kn-protocol; kn-core unit |
| R16 | `setup-links.spec.ts › a calendar is created, opened and changed in Setup`, `› every calendar tab has a form for a new row` | ui |
| R17 | `setup-links.spec.ts › cutoffs is a tab of Calendars and keeps its address` | ui |
| R18, R19, R21 | `setup-links.spec.ts › every route a packaged list names exists and is not the list`; kn-core `core_views::tests::packaged_lists_lead_somewhere` (the module packages too) | ui; kn-core unit |
| R20 | `setup-links.spec.ts › every link on Setup's home page leads somewhere`; `hub.test.tsx › a route that needs a parameter is not listed` | ui; setup unit |
| R22 | `setup-links.spec.ts › a Setup tab is in the address`; `SetupTabs.test.tsx › an unknown tab opens the first` | ui; setup unit |
| R23 | `setup-links.spec.ts › the three new entries open their type's editor` | ui |
| R24 | `setup-forms.spec.ts › a field's API name follows its display name until it is typed` | ui |
| R25, R26 | `setup-forms.spec.ts › a refused field takes focus, and an optional formula is not marked required` | ui |

## 7. Contracts touched

- `kn-core/metadata/system/collections/*.json`: descriptions, `enum` and reference (R7), `displayName`
  where R10 reads badly. `org-nodes.json`, `org-node-types.json` and `org-assignments.json` are
  security paths; only their descriptions change.
- `kn-core/metadata/system/records/`: `ui-routes.json` (**security path**; R16, R18, R23), `ui-views.json`,
  `ui-messages.json` and the catalogs' descriptions. `platform/setting-definitions.json`: descriptions.
- `kn-protocol/modules/*/package/`: descriptions, and kn-observability's two routes, each with a patch version. The kn-files
  and kn-mcp packages and kn-identity's setting definitions are security paths; only their descriptions change, and the titles of
  the kn-files job types' parameters (R12).
- `kn-core/crates/core-metadata/src/llm.rs` (**security path**): its own check that a model's protocol exists goes;
  R7's reference by key makes the same check at the same field.
- `kn-protocol/schemas/`: `title` and descriptions in the schemas the 25 fields name.
  `schemas/config/types/`, `generated/` and the component catalog are regenerated. The agent tool list
  is a security path; its byte budget (p8/41) gets looser, not tighter.
- `kn.data-table` 1.4.1 and `kn.image` 1.0.1: descriptions only.
- `kn.config-editor` 1.4.0 (`newTitle`), `kn.setup-tabs` 1.1.0 (the address). No OpenAPI change.

**For the implementer.** All but about 140 of the texts cite a spec only inside brackets, so a script can
cut them; reword the rest by hand. Commit the script's result, not the script. Do R14 first and alone in
its own commit, so the review can skip it.

## 8. Docs to update

`kn-shell/.claude/docs/bundles.md` (→ Fields and formulas in setup), `kn-shell/CLAUDE.md`,
`kn-sdk-web/CLAUDE.md` (`JsonSchemaForm`), `kn-core/docs/metadata-package.md` (labels and help text:
what an author writes), `kn-protocol/README.md`, `acceptance/ui/README.md`, the specs index, this
status line.
