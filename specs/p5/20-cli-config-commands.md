# P5.20 — kn-cli configuration commands: `kelta config <type> list|get|schema|apply|delete`

> **Status:** ✅ Built (2026-11-18; [#652](https://github.com/kelta-io/kn-dev/pull/652)). 🟡 Spec reviewed (Craig, 2026-11-17: "approve
> everything and continue on the plan"; drafted 2026-11-17). Not a security slice: it adds no path to rule 10. Its kn-core
> change extends the plan/apply engine of spec p2/31, which already runs every config write.
> **Repos:** kn-cli, kn-core, kn-protocol, kn-dev (`acceptance/platform-modules/`) · **Extractor
> session:** the p5/20 extractor session, 2026-11-17 · **Implementer session:** the p5/20 implementer session, 2026-11-17;
> not the extractor.
> **Reference:** `kelta-io/kelta` at `2a24658`. Trust the code at that SHA over any doc. It shows
> the jobs, not the shapes: Java compatibility is dropped (Craig, 2026-11-02).

Reference paths are relative to the `kelta-io/kelta` checkout. `CLI/` =
`kelta-web/packages/cli/src/`, `SMOKE` = `e2e-tests/tests/admin/cli-smoke.spec.ts`. "Spec p1/NN"
to "p5/NN" are earlier slices, and their terms are used as defined there: config type, item,
item form, natural key, provenance, in-tree, tree, authored tree, plan, step, destructive, digest,
profile, session, `ApiSession`, dangerous command. The README's design call 8 applies, amended by
D1 below.

## 1. Scope

Inventory rows: `cli.schema-commands`, `cli.ui-commands`, `cli.metadata-commands`.

A developer or an agent reads and changes a tenant's configuration from the terminal, one config
type at a time:

```bash
kelta config                                         # the tenant's config types
kelta config collections list
kelta config global-picklists get priority > priority.json
kelta config global-picklists apply -f priority.json # plan, show, consent, apply
kelta config global-picklists apply priority --restricted false
kelta config validation-rules delete accounts:no-negative-balance
kelta config ui-views schema
```

- **Commands come from data.** The CLI reads the tenant's config types from
  `GET /api/admin/config/types` (spec p2/08) on each run. Every type the tenant has, module types
  included, gets the same verbs, and a read-only type gets only the read verbs. Flags for `apply`
  come from the type's JSON Schema. No type name is written in kn-cli's code.
- **Every write is a plan and an apply.** `apply` and `delete` send one-item (or few-item) requests
  to spec p2/31's engine: the CLI shows the plan, asks for consent, and applies that plan's digest.
  So the CLI's writes get the engine's consent rules, destructive flags, cascade lists, history
  (`change_source = 'APPLY'`), the `config-applies` log and atomicity, with no second write path.
- **The engine takes items, not only files.** kn-core's plan and apply requests gain an `items`
  form (C1–C4): item forms with their type, and natural keys to delete. The server derives each
  item's key and tree path, so a client needs no copy of the tree codec. Slice p5/15 (kn-mcp's
  configuration tools) uses the same form.
- **Trees stay in `kn config`.** Export to a directory, a directory or bundle plan and apply,
  approval, pull and bundle packing are `kn config` (specs p2/20, p2/31, p2/36, p2/37), the one
  implementation. kelta gets no `metadata` group (D1).

Slice p5/21 owns records (from collection schemas), flow runs, users, invites, tokens, quotas,
tenants and audit. This slice owns configuration items only. The black-box cases run in Phase 5's
gate (slice p5/23) with `acceptance/platform-modules/`.

### Terms

| Term | Meaning |
|---|---|
| items request | A `config-plans` or `config-applies` request with `items` (and optionally `deletes`) instead of `files` (C1). |
| item entry | One member of `items`: `{configType, content}`, `content` an item form. |
| delete entry | One member of `deletes`: `{type, key}` (kn-protocol's `ItemReference`). |
| generated flag | An `apply` option made from a top-level scalar property of the type's schema (C12). |
| base item | The item that `apply`'s generated flags edit: the `-f` item, else the live item named by the key argument, else an empty object (C13). |

## 2. Behavior to keep

Each row is a job today's CLI does, with the reference that shows it. §3 says how Kelta Next does
it.

| # | Rule | Reference |
|---|---|---|
| R1 | List the items of a kind of metadata: collections, fields of a collection, picklists, validation rules, constraints, list views, menus, pages, dashboards, reports. JSON output is one row per item. | `CLI/commands/collections.ts`, `fields.ts`, `picklists.ts`, `constraints.ts`, `menus.ts`, `pages.ts`; `SMOKE › collections list returns flattened JSON rows` |
| R2 | Read one item by its name or id. | `CLI/commands/picklists.ts` (`get`), `pages.ts` (`get`); `SMOKE › list-views get retrieves a saved list view by id` |
| R3 | Create and update an item, from flags (`--name`, `--display-name`, …) or from a JSON file. | `CLI/commands/collections.ts` (`create`, `update`), `fields.ts` (`add`, `update`) |
| R4 | `apply` an item idempotently by its natural key: applied twice, the first run reports created and the second unchanged. | `CLI/commands/pages.ts` (`apply`); `SMOKE › pages apply applied twice reports created then unchanged` |
| R5 | Delete an item. A delete is a dangerous command: `--yes`, and without a terminal and without `--yes` it is refused with exit 2. | `CLI/commands/collections.ts` (`delete`); `SMOKE › destructive command without --yes is refused off-TTY with exit 2` |
| R6 | Edit part of an item: add, update or deactivate a picklist value; add or remove a constraint. | `CLI/commands/picklists.ts` (`value-add`, `value-update`, `value-deactivate`), `constraints.ts` |
| R7 | Export the tenant's metadata, compare a file with the tenant, and apply a file, with a dry run. | `CLI/commands/metadata.ts:194-293`; `SMOKE › metadata export -> diff -> apply --dry-run round-trips against the tenant` |
| R8 | An admin round trip works end to end: a collection, a field, a validation rule, a record the rule rejects, and the delete. | `SMOKE › admin round-trip: collection → field → validation rule → rejected record → delete` |
| R9 | Errors and exit codes are spec p5/19's (R12, C20): `0` ok, `1` failure, `2` usage, `3` authentication, `4` not found, `5` conflict. | `CLI/errors.ts` |

## 3. Deliberate changes

### The design call

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| D1 | **`kelta metadata` is not built; `kn config` is the one tree client.** R7's jobs are `kn config export` (a sealed tree in a new directory), `kn config plan` (the diff), `kn config apply` (`--plan` is the dry run's output), `kn config bundle pack` (one file, the reference's package), `plan --bundle` and `apply --bundle`, and in a browser the packages page (spec p2/36). Those are built, tested (`acceptance/config/`, `acceptance/metadata-contract/`) and used by the configuration repository's workflow (`.github/workflows/config.yml`). A TypeScript copy would be a second implementation of the tree codec (path chunks, sidecars, overlays, the manifest's hashes, `core_config_tree::verify`) and of the handle-relative, no-replace publish (spec p2/20), which Node and Bun have no API for. kelta's help for `config` names `kn config` for whole trees. The README's design call 8 ("hand-written code covers only meta operations: export, plan and apply") is amended: kelta's hand-written code is the per-item verbs; the tree verbs stay in `kn`. | yes | Same jobs, one implementation (ROADMAP → Guiding rules). Cut a feature an existing one covers. |
| D2 | **One namespace: `kelta config <type> <verb>`.** The README's `kelta <type> list` would put tenant data (type names) beside built-in commands: `profiles` beside `profile`, `flows` beside p5/21's flow commands, and a module's future type beside any later command. Under `config` a type name collides with nothing: `kelta config` alone lists the types (C10), so the namespace holds no built-in word. | yes | Commands generated from data must not be able to shadow code. |

### The plan/apply engine takes items (kn-core, kn-protocol)

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C1 | **The items form.** `POST /api/admin/config/plans` and `POST /api/admin/config/applies` accept `items` (an array of `{configType, content}`, at most `config.apply.max-files`) and `deletes` (an array of `{type, key}`) in place of `files`. A request holds `files` or the items form, never both (`400 INVALID_PAYLOAD`). An items request is always `merge`: an omitted `mode` is `merge`, and `full` is `400 INVALID_PAYLOAD`. `bundle` with the items form is `400 INVALID_PAYLOAD`. `environment` keeps its meaning and default (`default`). Empty `items` and empty `deletes` together are `422 TREE_EMPTY`. | yes | A client names items by type and content; only the server knows how to place them in a tree. |
| C2 | **The server builds the authored tree.** For each item entry it checks `configType` is a config type (else `422 TREE_INVALID` at `/data/attributes/items/<n>/configType`) and `content` is an object (else `422 TREE_INVALID` at `…/content`), computes the natural key from the content (`natural_key`, spec p2/08 K1) and the item's path with spec p2/20's codec, and writes the content at that path. A literal value at an `x-kn-env` position becomes a placeholder and an entry of the request environment's overlay, so R4 of spec p2/31 holds downstream unchanged: the value is this tenant's own, and an items request travels to no other environment. A `$knFile` or `$knEnv` object at an annotated position is `422 TREE_INVALID` at its pointer: the items form has no sidecar or overlay files. Elsewhere p2/20's literal-marker rule applies as in any authored tree. Two entries with one `(configType, key)` are `422 TREE_INVALID` at the second. From here the request is that authored `merge` tree: spec p2/31 R3–R43 apply unchanged, and `treeDigest` is p2/20's framing over the derived files. | yes | One engine; the items form is only a second way to send a tree. |
| C3 | **Deletes in a merge plan.** Each delete entry names an existing in-tree tenant item the caller reads: one that a `full` plan omitting it would delete (spec p2/31 R13). It becomes a `delete` step with its cascade set (R20), judged against the desired graph (R19: `409 IN_USE` with `meta.dependants` when a restricting dependant survives), ordered by R17's removal order, and destructive (R18). A delete entry naming no item is `422 TREE_INVALID` at `/data/attributes/deletes/<n>`. One naming a package row, a platform row or a read-only type's row is `422 ITEM_NOT_WRITABLE` there (a package row is reset, not deleted: `POST /api/admin/config/item-resets`). One that also has an item entry is `422 TREE_INVALID`. The delete entries are part of the steps, so they are in the digest (R24): an apply whose deletes differ from its plan's is `409 PLAN_STALE`. | yes | Today a merge plan never deletes (R13), so a single-item delete would need a whole `full` tree. Deletes join the same plan so a delete shows its cascade before consent. |
| C4 | **Nothing else changes.** Admission (R11), consent (R32: `allowDestructive`, and a PAT's approval or `config.apply.destructive-by-pat`), the locks, the recomputed digest, history, events, the `config-applies` row and limits are spec p2/31's. An approval (R50) of an items plan's digest works as for a tree. | yes | — |

### kn-cli: the commands

| # | Change | Visible to a client? | Why |
|---|---|---|---|
| C10 | **`kelta config` lists the types.** With no further argument it reads `GET /api/admin/config/types` and prints one row per type: `name`, `displayName`, `package`, `readOnly`, the natural key's attributes joined by its separator. `--output json` prints the array of those objects. It needs a session (spec p5/19 R11). | yes | The list of commands is the tenant's list of types. |
| C11 | **Commands are read from the tenant on each run.** `kelta config <type> <verb>` reads the types list first; a `<type>` the list lacks is `UNKNOWN_CONFIG_TYPE` (exit 2, nothing else sent). Verbs: `list`, `get`, `schema` for every type, and `apply`, `delete` unless the type is `readOnly` (`CONFIG_TYPE_READ_ONLY`, exit 2, before any write request). Nothing is cached: a type a package or module installs is a command on the next run, and a removed one is gone. `kelta config --help` lists the verbs, and the types when a session is available; without one it says that listing the types needs `auth login`. Slice p5/22's command manifest describes `config <type> <verb>` as one template with these verbs. | yes | Rule 1: types are data. A cache would be a stale copy of config (rule 3's spirit). |
| C12 | **Generated flags.** For `apply`, the CLI reads `GET /api/admin/config/types/{type}` and makes one option per top-level property whose schema `type` is `string`, `integer`, `number` or `boolean` (an `enum` of those included) and that is not `readOnly`: `--<kebab-case name> <value>` (`displayName` → `--display-name`). A value is parsed by the property's type: an integer or number by JSON number syntax, a boolean as `true` or `false`, a string as given; a value that does not parse, or is outside the `enum`, is `INVALID_ARGUMENTS` (exit 2) before any write request. `--unset <property>` (repeats) removes a top-level property from the base item, which spec p2/31 R12 then resolves as omitted. A property whose option would equal a fixed option (`--file`, `--yes`, `--dry-run`, `--allow-destructive`, `--show-values`, `--environment`, `--unset`, `--help`, or a global option) gets no flag: it is set with `-f`. Arrays and objects are set with `-f`. | yes | R3's flags, generated from the schema instead of written per type. |
| C13 | **`apply [key] [-f <file>…]`.** `-f` repeats and takes a path or `-` (stdin, once); each file holds one item form (a JSON object) or an array of them, read up to 32 MiB. The base item is the `-f` item, else (with `key`) the live item, else `{}`. Generated flags and `--unset` need at most one item (`INVALID_ARGUMENTS` otherwise) and edit the base item. Every item is sent as an item entry of `<type>` in one items request: one plan, one atomic apply. | yes | R3, R4: one command for create and update, idempotent by natural key. |
| C14 | **A flag edit cannot overwrite a change it did not see.** When the base item is the live item, the plan must change only the pointers the flags and `--unset` name. A plan that changes another pointer of that item (someone changed it after the CLI read it) is `ITEM_CHANGED` (exit 5); nothing is applied. With `key`, a plan that writes any other key (a flag changed a natural-key attribute) is `KEY_MISMATCH` (exit 2): a rename is a create and a delete (spec p2/31 R16), run as `apply` of the new item, then `delete` of the old. | yes | R12 of spec p2/31 replaces the whole item; a read-modify-write must not lose another writer's change. |
| C15 | **`delete <key>…`.** One items request with a delete entry per key: one plan, one apply. Before planning, each key is read (`filter[key]`); a missing one is `CONFIG_ITEM_NOT_FOUND` (exit 4) and nothing is planned. The plan's cascade sets are shown. | yes | R5, with the cascade visible before consent. |
| C16 | **Plan, show, consent, apply.** `apply` and `delete` first send the plan request (a read, spec p2/31 R10), print the plan (one line per step: action, type, key, `destructive`, `blocked`, cascade members; `--show-values` adds each change's pointer, before and after), then: an empty plan prints `unchanged` and sends no apply (exit 0); a `blocked` step is `PLAN_BLOCKED` (exit 5); `--dry-run` stops after the plan (exit 0). Otherwise the command is dangerous (spec p5/19 C19): it asks on a terminal, `--yes` skips the question, and with no terminal and no `--yes` it is refused with `CONFIRMATION_REQUIRED` (exit 2) **before any request**, `--dry-run` excepted. The apply request repeats the items, the plan's digest and `touchesAdministrators`. A `409 PLAN_STALE` is exit 5 and is never retried: the person consented to the plan they saw. | yes | R4, R5; one consent contract for every write. |
| C17 | **Destructive steps need their own flag.** For `apply`, a plan with a destructive step (spec p2/31 R18: a replace, a cascade member, an access step, a guard setting) is not applied without `--allow-destructive`: the CLI prints those steps and fails `DESTRUCTIVE_NOT_ALLOWED` (exit 5) before the apply request. With it, the request sends `allowDestructive: true`. `delete` always sends `allowDestructive: true`: its verb is the consent, given with `--yes` or the question. A server refusal (`403 DESTRUCTIVE_NEEDS_SESSION` on a PAT without an approval) is printed as the server's error, exit 1, with the hint `kelta approve --digest <digest> -f <file>` (kn-dev spec p5/15 C14). | yes | A flag edit that turns into a replace is not what a person asked for; a delete is. |
| C18 | **`list`.** Reads every page of `GET /api/admin/config/types/{type}/items` (`page[size]=1000`), following `links.next` only while it stays under the profile's `<origin>/<slug>/api/` (else `INVALID_RESPONSE`, exit 1). `--provenance <value>` and `--in-tree true\|false` pass the server's filters; `--prefix <text>` keeps keys that start with it (`kelta config fields list --prefix accounts.`). Text: one row per item: key, provenance, `modified`, and the display field's value. `--output json`: one array of `{key, provenance, modified, personal, inTree, content}`. | yes | R1; the token stays on the tenant's API (spec p5/19 C18). |
| C19 | **`get <key>`** reads `filter[key]=<key>` and prints the item form alone, in the canonical pretty form (spec p2/08), in text and json alike, so `get > f.json` then `apply -f f.json` round-trips. A missing key is `CONFIG_ITEM_NOT_FOUND` (exit 4). **`schema`** prints the `schema` attribute of `GET /api/admin/config/types/{type}` in the same form. | yes | R2; agents read schemas before they write (spec p2/08). |
| C20 | **Output of a write.** Text: the plan, then `applied: <counts per action>` or `unchanged`. `--output json`: one document `{"outcome": "applied"\|"unchanged"\|"planned", "plan": <the plan's attributes>, "apply": <the apply's attributes or null>}`; `planned` is `--dry-run`'s. A change's `before` and `after` are in `plan` only with `--show-values`, as in text: an item may hold a value its author would not put in a log (implementer, 2026-11-17). | yes | One shape for scripts and agents. |
| C21 | **New CLI error codes** (kn-cli `errors.ts`, README's table): `UNKNOWN_CONFIG_TYPE` (2), `CONFIG_TYPE_READ_ONLY` (2), `KEY_MISMATCH` (2), `CONFIG_ITEM_NOT_FOUND` (4), `ITEM_CHANGED` (5), `DESTRUCTIVE_NOT_ALLOWED` (5), `PLAN_BLOCKED` (5). Every server error passes through unchanged (spec p5/19 C20), mapped to exit codes by R12. | yes | R9. |

### The reference's commands, as Kelta Next does them

| Reference | Kelta Next |
|---|---|
| `collections list\|describe\|create\|update\|delete` | `config collections list\|get\|apply\|delete`; a collection's fields: `config fields list --prefix <name>.` |
| `fields add\|list\|update\|remove` | `config fields apply\|list\|delete`; key `<collection>.<field>` |
| `picklists create\|get\|list\|delete`, `value-add\|value-update\|value-deactivate` | `config global-picklists …`; a value is an element of `values`: `get`, edit, `apply -f` |
| `constraints create\|delete\|list` | the collection's `uniqueConstraints` attribute: `config collections get`, edit, `apply -f` |
| `validation-rules create\|delete\|list\|update` | `config validation-rules …` |
| `layouts *`, `pages *`, `pages publish` | `config ui-views …` (a record page is a view, spec p2/34); publish is `--published true` |
| `list-views *`, `menus *` | `config list-views …`, `config ui-menus …` |
| `dashboards *`, `reports *` | not built: `analytics.dashboards` and `analytics.reports` are `drop` rows |
| `metadata export\|diff\|apply` | `kn config export\|plan\|apply` and `kn config bundle pack` (D1) |
| `promote *`, `sandbox *` | kn-environments, Phase 6 (README → Rows moved out) |

## 4. Not ported

| What | Why | Evidence |
|---|---|---|
| `kelta metadata export\|diff\|apply` | D1: `kn config` and the packages page do these jobs. | `CLI/commands/metadata.ts:194-293`; specs p2/20, p2/31, p2/36 |
| One hand-written command module per kind (`collections.ts`, `fields.ts`, …) | C11: one generic set of verbs over the types list. | `CLI/commands/` |
| `picklists value-*`, `constraints *` as their own commands | They edit one attribute of an item; `get`, edit, `apply -f` does it, and the plan shows the change. | `CLI/commands/picklists.ts`, `constraints.ts` |
| `menus get --tree`, `dashboards get --components` (client-side reshaping) | JSON output plus `jq`; the item form is the shape. | `SMOKE › menus get --tree nests items under their group` |
| `dashboards data`, `dashboards validate` | Dashboards are dropped. A view's validation is spec p2/29's route, reachable with `kelta api`. | inventory `analytics.dashboards` |
| Writes by id (`--id`) | Items are named by natural key; ids are not part of the item form (spec p2/31 R12). | `SMOKE › list-views get retrieves a saved list view by id` |
| A local cache of the types list | C11. | — |
| `agent-authoring.spec.ts`'s ≤ 20-request budget | It measured the reference's tree API; here a multi-type build is one `kn config apply` of a directory (one plan, one apply). | inventory `cli.ui-commands` notes |

## 5. Open questions

None. D1 and D2 are design calls (CLAUDE.md → Spec workflow), recorded with their reasons.

## 6. Test map

### Black-box: the items form (`acceptance/platform-modules/tests/config-items.spec.ts`, `forSlice('p5/20')`)

API cases against the stack, as tenant A's admin (`API_TOKEN`, a session) and, where named, the
admin's PAT (skips without `API_PAT`) and a member the case makes: a profile with `API_ACCESS` and
`VIEW_SETUP` and without `CUSTOMIZE_APPLICATION`, a user on it and an admin-minted PAT. The
package-row case deletes a core profile row (core seeds the built-in profiles in every tenant).
Each case writes global picklists and collections named for its run, and removes them.

| Rule | Case |
|---|---|
| C1, C2 | `an items plan derives the key and plans a create` |
| C2, R4 | `an items apply creates, and the same request again plans nothing` |
| C2 | `an omitted attribute is cleared on update, as in a tree` |
| C3, C4 | `a delete is a destructive step and needs allowDestructive` |
| C3 | `a delete the plan's other items still restrict is refused IN_USE` |
| C3 | `a delete naming no item, or an item also written, is refused at its pointer` |
| C3 | `a delete of a package row is ITEM_NOT_WRITABLE` |
| C3, C4 | `an apply whose deletes differ from its plan is PLAN_STALE` |
| C1 | `items and files together, mode full or a bundle are refused` |
| C1 | `no items and no deletes is TREE_EMPTY` |
| C2 | `two entries with one key are refused at the second` |
| C2 | `an unknown type, a read-only type and a non-object content are refused` |
| C2 | `a placeholder object in an item is refused` |
| C2 | `an environment value in an item is this tenant's value` |
| C4 | `a member without CUSTOMIZE_APPLICATION can plan items but not apply them` |
| C4 | `a PAT cannot apply a delete without an approval` |
| C4 | `an items apply is logged in config-applies` |

### Black-box: the commands (`acceptance/platform-modules/tests/cli-config.spec.ts`, `forSlice('p5/20')`)

The binary the stack serves (spec p5/19's `cliBinary()`), signed in through the browser as tenant
A's admin into the case's own config directory. Its stdin is not a terminal.

| Rule | Case |
|---|---|
| C10, C11 | `config lists the tenant's types and their read-only flag` |
| C11 | `an unknown type exits 2 and a read-only type refuses apply and delete` |
| C18, C19, R1, R2 | `list and get print item forms, and a missing key exits 4` |
| C19 | `schema prints the type's schema` |
| C13, C16, R4 | `apply -f creates, and the same apply again is unchanged` |
| C19, C13 | `get then apply of the same item is unchanged` |
| C12, C14, R3, R6 | `generated flags edit the live item and change only those pointers` |
| C12 | `a flag value of the wrong type is refused before any request` |
| C14 | `a flag that changes the natural key is KEY_MISMATCH` |
| C16, R5 | `without a terminal and without --yes a write is refused, and --dry-run plans` |
| C17 | `a destructive plan without --allow-destructive is not applied` |
| C15, C16, R5 | `delete shows the cascade and removes the item` |
| C15 | `delete of a missing key exits 4 and plans nothing` |
| C20 | `--output json prints the outcome, the plan and the apply` |
| R8 | `an admin round trip: collection, field, validation rule, a refused record, delete` |

### Internal (kn-cli unit tests, `fakeRuntime` with a `FakePlatform` serving the config routes)

| Rule | Test |
|---|---|
| C10 | `commands/config/types.test.ts › prints each type`, `› json is the array`, `› a type named like a verb or `types` is still a type` |
| C11 | `commands/config/dispatch.test.ts › reads the types on every run`, `› unknown type sends nothing else`, `› read-only types have no write verbs`, `› help without a session says to sign in` |
| C12 | `commands/config/flags.test.ts › scalar top-level properties only`, `› kebab-case names`, `› integer, number, boolean and enum parsing`, `› a colliding name gets no flag`, `› readOnly properties get no flag`, `› --unset removes the property` |
| C13 | `commands/config/apply.test.ts › one object or an array per file`, `› stdin once`, `› 32 MiB cap`, `› flags need at most one item`, `› the base item is the file, else the live item, else {}` |
| C14 | `commands/config/apply.test.ts › another pointer changed is ITEM_CHANGED`, `› another key is KEY_MISMATCH` |
| C15 | `commands/config/delete.test.ts › one request for several keys`, `› a missing key plans nothing` |
| C16 | `commands/config/plan.test.ts › empty plan sends no apply`, `› blocked is PLAN_BLOCKED`, `› --dry-run stops`, `› no terminal and no --yes sends nothing`, `› the question shows the plan`, `› PLAN_STALE is not retried`, `› the apply repeats the digest and touchesAdministrators` |
| C17 | `commands/config/plan.test.ts › destructive needs --allow-destructive`, `› delete sends allowDestructive`, `› DESTRUCTIVE_NEEDS_SESSION prints the kelta approve hint` (p5/15 C14) |
| C18 | `commands/config/list.test.ts › every page`, `› a next link off the tenant's API is refused`, `› filters and --prefix`, `› text columns` |
| C19 | `commands/config/get.test.ts › canonical pretty item form in both modes`, `› missing key exits 4` |
| C20 | `commands/config/output.test.ts › text and json for applied, unchanged and planned` |
| C21 | `errors.test.ts › the new codes and their exits` |
| C11, C15 | `credentials/leaks.test.ts` gains the config commands (no token in any output) |

### Internal (kn-core, kn-protocol)

| Rule | Test | Where |
|---|---|---|
| C1 | `core_authz::config_plan::tests::items_or_files_never_both`, `› items_are_merge_only`, `› items_with_a_bundle_are_refused`, `› empty_items_form_is_tree_empty` | kn-core unit |
| C2 | `core_config::tree::items::tests::path_and_key_from_content` (the p2/20 codec vectors: every vector's item placed at its vector path), `› the_derived_tree_is_an_authored_merge_tree`, `› env_literal_becomes_placeholder_and_overlay`, `› placeholder_at_annotated_position_refused`, `› duplicate_key_at_second_entry`, `› unknown_type_and_non_object_content`, `› relocated_file_problems_name_the_item` | kn-core unit |
| C2 | `authz_it::config_items::items_tree_digest_equals_files_tree_digest` (one tree sent both ways plans one digest), `› an_items_apply_creates_then_plans_nothing` | kn-core integration |
| C3 | `authz_it::config_items::merge_delete_lists_cascade`, `› delete_restricted_is_in_use`, `› delete_package_row_not_writable`, `› deletes_are_in_the_digest`; pure: `core_config::plan::tests::{merge_delete_lists_cascade, delete_restricted_is_in_use, deletes_are_in_the_digest}`, `core_config::tree::items::tests::deletes_name_tenant_items` | kn-core integration, unit |
| C1 | `config-plan.v1.schema.json` vectors: an items request, a request with both forms (invalid), a delete entry | kn-protocol schema tests |

## 7. Contracts touched

- kn-protocol `schemas/config/config-plan.v1.schema.json`: `ItemEntry` (`configType`, `content`
  object) and, in `PlanRequestAttributes` and `ApplyRequestAttributes`, `items` (max 40000) and
  `deletes` (`ItemReference`, max 40000), with `files` no longer required: exactly one of `files`
  or (`items`, `deletes`) by `oneOf`. Descriptions name this spec's C1–C3.
- kn-protocol `openapi/core/config-plans.yaml`: the descriptions of both operations name the items
  form.
- The generated types in kn-sdk-web (`@kn/sdk`) and kn-core follow from those (rule 9).
- No new route, error code or setting on the server: C1–C3 use `INVALID_PAYLOAD`, `TREE_EMPTY`,
  `TREE_INVALID`, `ITEM_NOT_WRITABLE`, `IN_USE` and `PLAN_STALE` as spec p2/31 defines them.

## 8. Docs to update

- kn-cli `CLAUDE.md` (the map: `src/commands/config/`) and `README.md` (the `config` commands, the
  new exit codes, `kn config` for trees).
- kn-core `CLAUDE.md` and spec p2/31 §2 (R1, R13: the items form and merge deletes, by reference to
  this spec).
- `docs/config-repo.md`: one line that per-item edits from a terminal are `kelta config`, trees
  are `kn config`.
- `acceptance/platform-modules/README.md`: the two files and the inventory table (this PR).
- Inventory rows `cli.schema-commands`, `cli.ui-commands`, `cli.metadata-commands`: `built:` notes
  when built; `cli.metadata-commands`'s note names `kn config` (D1).
- This status line; `specs/p5/README.md` row 20.
