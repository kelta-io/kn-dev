# Configuration

The config tools are on the server "Kelta MCP: workspace setup", the address that ends in `/admin`,
which needs its own permission (`KN_MCP__ADMIN`). They read and change the tenant's configuration as the signed-in person, through
one engine: every change is a **plan**, shown to the person, then an **apply** of exactly that
plan. You see the tools only when the person may read setup (`VIEW_SETUP`); the write tools
(`plan_config`, `apply_config`, `export_config`, `seed_records`) only when they may also customize
the application (`CUSTOMIZE_APPLICATION`).

## Config types

`list_config_types` lists every type with the server's flags: `readable` (you may read its items)
and `writable` (you may plan and apply them). The type arguments of the tools take only those.
`describe_config_type` (or the resource `kn://config-types/{type}`) answers a type's item schema,
its natural key and its references: read it before you write a type. No guide copies a schema.
`plan_config` lists its `files` and `items` in a short form: `describe_config_type` has an item's
schema, and `describe_tool` the request's own (kn://docs/operations).

What this server's consent opens for writing, at most (each also needs the person's own grant):

| Grant | What it means | Config types it opens |
|---|---|---|
| `CUSTOMIZE_APPLICATION` | change the data model and the UI | `collections`, `fields`, `field-types` (the tenant's own `CUSTOM_` field types), `global-picklists`, `validation-rules`, `list-views`, `member-quotas`, `message-templates` (transactional mail copy included), `metrics` (named measures agents and views ask for by name, kn-dev spec p8/09, from kn-mcp 1.8.0: kn://docs/metrics), `document-templates` and `document-assets` (PDF layouts and their images, kn-dev spec p6/12), `ui-hierarchies` (trees, kn-dev spec p2/42, from kn-mcp 1.4.0), `ui-menus`, `ui-messages`, `ui-routes`, `ui-setup-categories`, `ui-slot-assignments`, `ui-themes`, `ui-views` |
| `MANAGE_WORKFLOWS` | change automation | `flows`, `flow-tools`, `scheduled-jobs` (saved inactive: kn://docs/flows); `apis` is never writable through this server |
| `VIEW_SETUP` | read setup | `setting-values` is never writable through this server |

Users, grants, sign-in methods, identity providers, connected apps, sandboxes and credentials are
never writable here, whatever the person holds. Since kn-mcp 1.6.0 (kn-dev spec p8/06) the consent
also reads them: `VIEW_CREDENTIALS` (credentials, never a secret) and `VIEW_EMAIL_LOG`, and the
read-only grants `MANAGE_USERS`, `MANAGE_CONNECTED_APPS` and `MANAGE_SANDBOXES`, which open their
reads and nothing else. A change to them is a draft the person approves (kn://docs/administration).

## Items and natural keys

An item is named by its **natural key**, never by an id: the type's `naturalKey` fields joined by
its `naturalKeySeparator` (for example a field is `<collection>.<name>` and a list view
`<collection>:<name>`). `list_config_items` lists a type's items (filter by `key`, `provenance` or
`inTree`; follow `links.next`); `get_config_item` reads one by its key. An item's `content` is its
**item form**: what you send back to change it. A missing key, or a package item the tenant
deleted, is `404 CONFIG_ITEM_NOT_FOUND`, so a get then a plan never re-creates a deleted row. A get
then a plan of the same content is an empty plan.

## Plan

`plan_config` writes nothing. Send one of:

- **the items form**: `items` (`[{configType, content}]`, each `content` an item form) and
  `deletes` (`[{type, key}]`). It is always `merge`: it changes what it names and leaves the rest.
- **the files form**: `files` (a tree as `export_config` answers it), with `mode` and
  `environment` (kn://docs/packages).
- **a bundle**: `files` plus `bundle` (kn://docs/packages).

Never `files` with `items` or `deletes`. The plan answers `digest`, `empty`, `destructive`,
`touchesAdministrators`, its `steps` (each `action`, `type`, `key`, `destructive`, its changes and
cascade) and `unwritable`: the steps the apply would refuse, each `{type, key, reason}`:

| `reason` | Means |
|---|---|
| `setting` | the setting may not be written by this caller |
| `permission` | the person (or this server's consent) lacks the type's write permission |
| `delegated` | an agent may never write it (tenant settings, a check that reads the person's own profile) |
| `activation-needs-session` | a flow or schedule planned active: an agent saves it inactive, the person turns it on |

An unwritable step makes the apply `422 ITEM_NOT_WRITABLE`: change the request, do not ask for an
approval.

**The plan checks views, fields and validation rules.** Before it answers, the plan runs the save checks of every
`ui-views`, `fields`, `validation-rules` and `metrics` item it writes, against its end state (the stored items with
the plan's items laid over them and its deletes taken out), so a view over a collection the same
plan creates passes. Any problem refuses the plan `422`, every problem at once, each with the code
the apply would give (`VIEW_INVALID` with `meta.diagnostic`, `FORMULA_INVALID`, …), `meta.item`
`{type, key}` and a pointer into its item: fix them all and plan again. The data checks (unique
values, required fields on stored records) still run only at apply. To write a view, read
kn://docs/views and call `describe_view_components` for the blocks' props.

## Show, then apply

Show the person the plan's steps before you apply: every destructive and every unwritable step.
Then call `apply_config` with the **same** request plus `planDigest` (the plan's `digest`),
`touchesAdministrators` (the plan's flag), and `allowDestructive: true` only when the plan is
destructive and the person agreed. Without `planDigest` the tool refuses before any request. The
engine plans again under its locks: if the tenant changed since, it is `409 PLAN_STALE`, so plan
again and show the new plan. The same digest twice is `PLAN_STALE` once the first applied. A plan
that turned destructive without `allowDestructive` is `409 DESTRUCTIVE_NOT_ALLOWED`.

## Destructive steps and approvals

A delete, a replace, a cascade member, an access change (an owner scope, a webhook trigger, a
`runAs`) and a deactivation of a running flow or schedule are **destructive**. An agent's apply of
a destructive plan needs the same person's approval of its digest, given on their own signed-in
session. Without one the apply is `403 DESTRUCTIVE_NEEDS_SESSION`, and the tool error carries
`approval: {digest, command, file, detail}`:

1. Write the request you sent (the `apply_config` arguments without `planDigest`,
   `allowDestructive` and `touchesAdministrators`) as JSON to the named file.
2. Ask the person to run `command` (`kelta approve --digest <digest> -f <file>`): it plans the
   request again, shows them the plan, and records their approval.
3. Call `apply_config` again with the same arguments. The approval is used once.

## Errors and pointers

Every platform refusal reaches you as a tool error with its HTTP `status` and JSON:API `errors`.
Pointers have two bases, naming the same members:

- this server's own errors (`INVALID_ARGUMENT`) point into your tool arguments: `/planDigest`,
  `/items/0/configType`, `/records/<n>/<field>`;
- the engine's errors point into the request document, whose `attributes` are your arguments:
  `/data/attributes/items/0/content/name` is `items[0].content.name`.

Common codes: `INVALID_PAYLOAD`, `TREE_EMPTY` (nothing to plan), `TREE_INVALID`,
`ITEM_NOT_WRITABLE`, `IN_USE` (something still references the item), `PLAN_STALE`,
`DESTRUCTIVE_NOT_ALLOWED`, `DESTRUCTIVE_NEEDS_SESSION`. A request over the route's body limit
(1 MiB) is `413`: a larger change is `kn config apply` for the person.

## The deadline

Every call has a deadline. A `PLATFORM_TIMEOUT` during `apply_config` means the apply may have
committed: call `plan_config` with the same request. An empty plan means it applied; otherwise
show the plan and apply it again.
