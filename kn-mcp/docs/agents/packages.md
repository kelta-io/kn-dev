# Packages: export, trees, bundles and seed records

Config types: every type you may read (`export_config`) or write (`plan_config`); `bundle`
requests; the records of `seed_records`. Read a type's schema with `describe_config_type`.

## Export

`export_config` answers part or all of the tenant's configuration as **files** (the tree):

- `roots`: `[{type, key}]`, the items to start from, with a `closure`: `exact` (only them),
  `dependencies` (and what they reference), `dependants` (and what references them),
  `dependants-with-dependencies`. Leave both out for the whole tree.
- `excludeTypes`: types to leave out; `environment`: the environment whose values the files hold.

The answer's `files` are `[{path, content}]`. A large tree is over the result limit
(`RESULT_TOO_LARGE`): select it with `roots`.

## The files form

Send a tree back to `plan_config` as `files` (with `mode: "merge"` or `"full"` for an authored
tree; an exported tree says its own). An unedited export plans empty. Edit a file's content to
change its item; `full` deletes what the tree leaves out, so prefer `merge` or the items form
(kn://docs/configuration) for a small change.

## Bundles

A bundle is a template: a sealed tree plus a `bundle` member, `{manifest, seed}`. The `manifest`
names it (`name`, `version`, `title`) and what it requires; `seed` holds records to create after
the configuration, `[{collection, key, attributes, relationships}]`, each relationship naming
another seed record of the bundle by `{collection, key}`. A bundle plan decides each item by its
provenance: an item the tenant changed since the bundle installed it is kept
(`keep-modified`), one the tenant deleted stays deleted (`keep-deleted`). Its seed records commit
after its configuration; a seed failure leaves the configuration applied, and the next apply of
the same bundle resumes the seed.

## `seed_records`

`seed_records` creates records of one collection, in order, as the person: `{collection, records,
references}`. Each record is the record's attributes. `references` maps a reference field to
`<collection>.<keyField>`: in each record that field holds the target's `keyField` value, such as
an account's name, instead of its id.

- Every reference value is resolved first. No match is `422 SEED_REFERENCE_UNRESOLVED`, more than
  one is `422 SEED_REFERENCE_AMBIGUOUS`, each at `/records/<n>/<field>`, and nothing is written.
- Then each record is created; the first failure stops the call. The tool error then holds the
  platform's errors, `created` (`[{index, id}]`, the records that exist) and `failed: {index}`.
  Fix that record and seed the rest; do not seed the created ones again.
- Success is `{created: [{index, id}], failed: null}`. The call is not atomic, and holds at most
  the install's `max-seed-records` records.
