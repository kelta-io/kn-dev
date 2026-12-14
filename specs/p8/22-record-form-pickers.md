# P8.22 — Record-form pickers from metadata

> **Status:** ✅ Built. Not a security slice: it touches `kn-ui-core`'s models (not its `egress`
> module) and `kn-protocol` fixtures; no listed security path.
> **Repos (directories of the kn-dev monorepo):** `kn-ui-core/`, `kn-protocol/` (render
> fixtures), `kn-sdk-web/` (tests, the committed core WASM) · **Reference:** none. Found on a
> staging tenant's view for adding org nodes.

## 1. Scope

Inventory rows: `shell.record-pages`, `core.ui-meta.page-render`.

`kn.record-form` (and `kn.record-control`) drew every `STRING` field as a text box, also one the
definition limits to a list (`enum`) or points at another collection by key (`x-kn-ref`, spec
p2/08), and a lookup's starting value showed its raw id. The core now draws each from the served
definition, with the existing `picklist` and `reference` controls, so the web and apple renderers
change nothing and no collection is special-cased.

## 2. Rules

| # | Rule |
|---|---|
| R1 | A `STRING` field whose renderer is `text` or `textarea`, not `writeOnly`, with a non-empty `enum`, is a `picklist` control: options in the served order, each value its own label, not free. A held value the list lacks stays selected as a disabled option. A line grid's cell is the same. |
| R2 | A string field whose served `schema.properties.<field>.x-kn-ref` has `by: "key"`, `scope: "tenant"`, no `within` and no `credentialTypes`, on a form, is a `reference` control over `type`, when the caller may read `type` and `type`'s schema has a one-field `x-kn-natural-key`. Its value, and each option's, is that attribute; an option is labelled by the target's display field, else the key. A search reads the target as a lookup's does (`icontains` on a text display field, `eq` on the key without one, `fieldControls.<field>.filter`). The write sends the key as the string attribute. Otherwise the field stays a text box. |
| R3 | The form's definition waits for each such target's definition (with the derivation lookups' targets, p8/16 R19); one that fails to load leaves the text box. |
| R4 | A form reference value that no record or option labels is labelled by one read: a lookup's `GET /api/{target}/{id}`, a key's `GET /api/{target}?filter[<key>][eq]=<value>&page[size]=1`, each with `fields` when the target's definition is held. It runs on a create's starting value (`fieldControls.<field>.value`), on an edit for keys, and for a value a derivation set; a lookup's stored value keeps its included record's label, and a user's pick keeps its option's label. A failed read shows the value. A `choicesFrom` field (p9/13 R14) reads its choices list instead, and only for a value that is not the stored one. |

## 3. Deliberate changes

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | A create whose view binds a starting reference value makes one more read. | yes | R4: the name, not the id. p9/13's assignment form (`orgNode`) does. |
| C2 | A tenant that replaced a by-key text box with a static `kn.choice-input` can drop it. | yes | R2 follows the target's records. |

## 4. Not done

| What | Why |
|---|---|
| Pickers for by-key strings in a detail's inline edit and a line grid's cell | Not asked; they keep the text box. |
| Keys scoped `within` another, composite natural keys, `scope: platform` resources, typed credential references | The value is not one attribute of one collection's record, or needs a filter the metadata does not name. |
| Enum labels other than the value | The definition serves no labels for `enum`. A field that needs them is a `PICKLIST`. |

## 6. Test map

| Rule | Test | Where |
|---|---|---|
| R1 | `models::record_form::tests::a_stored_value_outside_the_enum_stays_offered`; fixtures `kn.record-form.pickers*.json` | kn-ui-core |
| R2 | fixtures `kn.record-form.pickers*.json`; `tests::{a_target_the_caller_cannot_read_keeps_the_text_box, a_composite_key_keeps_the_text_box, a_scoped_key_keeps_the_text_box}`; `RecordForm.pickers.test.tsx` | kn-ui-core, `@kn/blocks` |
| R3 | fixtures `kn.record-form.pickers*.json` (the target's definition is read before the form is ready) | kn-ui-core |
| R4 | fixtures `kn.record-form.pickers*.json`, `kn.record-form.assignment-refused.json`; `RecordForm.pickers.test.tsx` | kn-ui-core, `@kn/blocks` |
