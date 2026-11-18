# Collection schemas

`describe_collection` (and the resource `kn://collections/{name}`) answers a collection's
definition as you see it. Its `schema` is a JSON Schema of the collection's own fields: it has
no `id` and no audit field (those are the record's envelope). A field you cannot read is not in
it.

## What a property says

| Member | Means |
|---|---|
| `type` | the JSON type of the value (`string`, `number`, `integer`, `boolean`, `array`, `object`); `["string", "null"]` when it may be empty |
| `x-kn-field-type` | the platform's field type, such as `STRING`, `TEXT`, `DOUBLE`, `CURRENCY`, `DATE`, `DATETIME`, `PICKLIST`, `LOOKUP` |
| `x-kn-ref` | a reference to another collection: `type` names it. A reference by `id` is a **relationship** of the record (send the target's id under `relationships`), never an attribute |
| `readOnly` | the platform computes the value (a formula, a roll-up, an auto number); never send it |
| `enum` | a picklist's allowed values; send one of them exactly |
| `maxLength`, `minimum`, `maximum`, `pattern` | the value's checks |
| `x-kn-unique`, `x-kn-immutable` | no two records share the value; the value cannot change after the create |
| `description`, `title` | what the field is for |

The schema's `required` lists the fields a create must set. At the root, `x-kn-type` is the
collection's name (the records' `type`) and `x-kn-display-field` names the field that labels a
record.

## The rest of the definition

- `fields` lists each field with its label (`displayName`) and its rules.
- `displayField` names the field that labels a record; `get_record` reads a record by its value
  when that field is unique and required.
- `relatedLists` names the collections whose records point at this one: list them with
  `list_records` and a filter on the reference field, such as `{"account": "<id>"}`.
- `schemaHash` changes exactly when the schema does: a schema you read earlier with the same
  hash is still current.
