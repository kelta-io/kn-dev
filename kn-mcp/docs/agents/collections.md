# Collection schemas

`list_collections` names the collections you may read. In a large workspace, pass `search`: it keeps
those whose name or display name holds that text. An answer marked `shortened` gives only `name`,
`displayName` and `system`; search for less, or describe the one you want.

`describe_collection` answers a collection as you see it, in a compact form: `name`,
`displayName`, `displayField`, `schemaHash`, `schema`, `operators` and `relatedLists`. With
`detail: "full"` it answers the platform's whole document (a JSON:API resource, the members under
`data.attributes`), and so does the resource `kn://collections/{name}`. Either way, `schema` is a JSON Schema of the collection's own fields: it has
no `id` and no audit field (those are the record's envelope). A field you cannot read is not in
it.

## What a property says

| Member | Means |
|---|---|
| `type` | the JSON type of the value (`string`, `number`, `integer`, `boolean`, `array`, `object`); `["string", "null"]` when it may be empty |
| `x-kn-field-type` | the platform's field type, such as `STRING`, `TEXT`, `DOUBLE`, `CURRENCY`, `DATE`, `DATETIME`, `PICKLIST`, `LOOKUP` |
| `x-kn-ref` | a reference to another collection: `type` names it. A reference by `id` is a **relationship** of the record (send the target's id under `relationships`), never an attribute |
| `readOnly` | the platform computes the value (a formula, a roll-up, an auto number, a derived field that is not `editable`); never send it |
| `enum` | a picklist's allowed values; send one of them exactly |
| `maxLength`, `minimum`, `maximum`, `pattern` | the value's checks |
| `x-kn-unique`, `x-kn-immutable` | no two records share the value; the value cannot change after the create |
| `derive` | the platform fills the value (below) |
| `applicableWhen` | a condition over the record: the field applies only while it is true |
| `deprecated` | `true` on a field kept for old data; do not use it for new records |
| `description`, `title` | what the field is for, and its label |

The schema's `required` lists the fields a create must set. At the root, `x-kn-type` is the
collection's name (the records' `type`) and `x-kn-display-field` names the field that labels a
record.

## Derived fields

A field with `derive` is stored, but the platform fills it on every create and on any write that
sends one of its sources: `expression` is a formula over the record, and each `lookups` entry
`{reference, field}` names a field of the record a reference points to (one hop). It is filled
before validation, so a rule sees it. Write a value a form computes (a line's list price from its
price, a net total) as a derived field rather than a flow after the save. A rollup sums a derived
field, never a formula field. Send a derived field only when it is `editable`; your value then
stands until a later write sends a source again. When you cannot read one of its sources, `derive`
shows only `editable`.

## The rest of the answer

- `operators` names the filter operators `list_records` takes for each field type
  (`x-kn-field-type`). A field whose operators differ from its type's has its own entry under its
  name; an empty list means the field cannot be filtered.
- `displayField` names the field that labels a record; `get_record` reads a record by its value
  when that field is unique and required.
- `relatedLists` names the collections whose records point at this one: list them with
  `list_records` and a filter on the reference field, such as `{"account": "<id>"}`.
- `schemaHash` changes exactly when the schema does: a schema you read earlier with the same
  hash is still current.

The whole document adds `fields` (each field once more, with its operators' operands, its picklist
and its default), `validationRules`, and the collection's own settings such as `readOnly`,
`keyFields` and `icon`.
