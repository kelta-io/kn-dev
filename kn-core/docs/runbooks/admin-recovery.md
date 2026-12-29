# Runbook: recovering a tenant's admin screens

The admin screens are data (spec p2/41): `ui-routes`, `ui-setup-categories`, `ui-menus`,
`ui-slot-assignments`, `ui-views`, `ui-messages` and `ui-themes` rows, seeded from the embedded
package and editable by the tenant. Nothing is frozen, so a tenant can break its own setup.
p2/22's lockout guards stop the common mistakes; this runbook is for what gets past them.

Four tools, in order of reach. Use the first one that works.

| Situation | Tool |
|---|---|
| One recent edit broke a screen; someone can still reach the config panel | [Revert](#revert) |
| A package row was edited or deleted; the API works | [Reset](#reset) |
| The screens are broken but the API is not | [Safe mode](#safe-mode) |
| No one can sign in, or no one holds the right | [`kn ui reset`](#kn-ui-reset) |
| A row was changed by SQL and a pod still serves the old one | [`kn config refresh`](#kn-config-refresh) |

On an all-in-one install run the commands with `kn` instead of `kn-core` (`kn ui reset …`):
same arguments, same config, same exit codes.

## Revert

`POST /{slug}/api/<type>/{id}/_revert` (p2/19's panel) works on all seven `ui-*` types. It runs
every validator and creates a new version. Use it when the last good version is in the row's
history and someone can still reach the panel.

## Reset

Puts package rows back to the content embedded in the running binary. One engine
(`core_metadata::reset`) serves the API, `kn ui reset` and p2/31's `reset` apply step; its
provenance write is `core_metadata::provenance::record_reset`.

```http
POST /{slug}/api/admin/config/item-resets
Content-Type: application/vnd.api+json

{"data": {"type": "config-item-resets", "attributes": {"configType": "ui-views", "key": "core.users"}}}
```

or, for the whole admin set:

```json
{"data": {"type": "config-item-resets", "attributes": {"scope": "admin-ui", "disableColliding": false}}}
```

| Row | Result |
|---|---|
| Package row the tenant edited | Back to the embedded content, new version, provenance clean (`updated`) |
| Package row the tenant deleted | Re-created, new version, provenance `CREATED` with the new id (`created`) |
| Package row, unedited | `201`, `changed: false` (`unchanged`) |
| `ADOPTED`, `bundle:<name>` or tenant row | `409 RESET_NOT_AVAILABLE` |
| A reference the packaged content needs is gone (code `reference`), or a collision | `422` with the pointer and `meta.configType`/`meta.key` of the row; nothing written |
| Stale `If-Match` (one row) | `409 STALE_WRITE` |

- **Rights.** One row: the collection's `writePermission`. The admin set: `CUSTOMIZE_APPLICATION`.
  It runs as the caller, through every write stage.
- **The admin set**: `ui-routes`, `ui-views`, `ui-slot-assignments`, `ui-messages` of area `setup`;
  `ui-menus` of region `setup` or `user` with no owner; every `ui-setup-categories` and `ui-themes`
  row. Only `core` and module rows whose content differs from the package (or are gone) are
  written; tenant rows are untouched. The set is read from each row's packaged content
  (`core_metadata::reset::in_admin_set`), so a new `ui-*` package row joins it with no code change.
- **Collisions.** A packaged route whose path matches the same URLs as an enabled tenant route
  (`routePathCollision`), or a shared menu whose region an enabled tenant menu holds
  (`menuRegionTaken`), refuses the whole reset and names the tenant row. With
  `disableColliding: true` the same transaction sets `enabled: false` on that tenant row and on
  every enabled tenant redirect naming a disabled route, transitively, and resets a package
  route outside the set that names one. Every row is reported in `items`, ordered by
  `(configType, key)`, with `action` `updated`, `created`, `unchanged` or `disabled`.
- **Order and cycles.** The writes run dependencies first in the graph the reset leaves (the
  tenant's, with each written row's references as its packaged content holds them): a re-created
  view before the route that targets it, a category before its routes. The engine judges guard
  G5 (no cycle of required references) once against that graph, so no write re-reads the whole
  tenant; a cycle refuses the reset with `422 reference` at the row. A full `admin-ui` reset of
  every seeded setup route and view fits well inside its session
  (`kn_core::authz_it::recovery::admin_reset_recreates_every_deleted_setup_row`).
- **Fence.** It takes the tenant fence (export, UI input, metadata) before any row lock, and
  publishes through the outbox. The tenant route's session (`Views::begin_write`) has a 30 s
  deadline (`views::WRITE_BUDGET`); a reset still running then answers `503 DATABASE_BUSY` with
  `Retry-After` and writes nothing, never a `500`
  (`kn_core::authz_it::recovery::a_reset_out_of_time_is_busy`).
- **Another tenant.** A platform admin (current `MANAGE_TENANTS`) uses
  `POST /{slug}/api/admin/tenants/{tenantId}/config/item-resets`, same body, limited to the seven
  `ui-*` types (any other type is `404`). It runs as `Actor::PlatformAdmin`: validators run,
  API-caller guards do not. It ignores "managed by git" and says so (`meta.managedByGit:
  "ignored"`).

`GET /{slug}/api/admin/config/types/{type}/items/{key}/packaged` returns the embedded item form
of a package row (`packaged-config-items`, id `<type>/<key>`) to diff against before a reset; a
deleted row still has one, an `ADOPTED` or tenant row is `404`. `config-items` carry
`packageUpdate`: true when the row is modified and the package now ships content other than the
content the row was installed from, and `deleted`: true for a package row the tenant deleted,
which the list keeps with its packaged item form as `content`.

## Safe mode

For when the screens are broken but the API works. Add `?safe-mode=1` to any shell URL, or follow
"Open safe mode" on a not-found or error page. The shell then reads:

- `GET /{slug}/api/ui/safe/manifest`: the manifest built from the embedded package's rows, never the
  tenant's `ui-*` rows (`safeModeAvailable: true`);
- `GET /{slug}/api/ui/safe/views/{name}`: the packaged view, rendered under the usual per-view
  check;
- `GET /{slug}/api/ui/safe/messages`: the packaged copy (`locale` `en`);
- `POST /{slug}/api/ui/safe/entries`: writes the audit event `ui.safe-mode.entered`; the shell does
  not enter if it fails.

All are `no-store`. Only a caller with current `CUSTOMIZE_APPLICATION` or an effective
platform-admin grant in the tenant may use it; anyone else gets the same `404` on every route,
and the normal manifest says `safeModeAvailable: false`. Safe mode grants nothing: every API call
is authorized as usual. From safe mode, fix the rows (revert, edit, or reset), then exit.

## `kn ui reset`

For when no one can sign in, or no one who can holds the right.

```bash
kn-core ui reset <tenant-slug> --type ui-views --key core.users [--dry-run]
kn-core ui reset <tenant-slug> --admin-ui [--disable-colliding] [--dry-run]
```

- Reads `DATABASE_*` only (and the settings from the database). No NATS, no sign-in.
- Runs the reset engine for that tenant as `Actor::Platform("ui-reset")`, `changeSource`
  `SYSTEM`, in one labelled platform transaction (`ui-reset`) with the tenant fence first; every
  validator runs and the events go through the outbox.
- Prints JSON lines in the loader's report format: one `"kind": "item"` line per row
  (`collection`, `naturalKey`, `action`), then a `"kind": "summary"` line with the counts,
  `changed`, `dryRun` and `"managedByGit": "ignored"`. A refusal prints the row with
  `"action": "failed"` and its error codes and pointers. It never prints row content.
- `--dry-run` reports, then rolls back.
- Exits `0` when done, `1` when refused or failed, `78` on a config problem.

## `kn config refresh`

A SQL change to a cached admin row (settings, tenants, collection definitions, quotas, Cedar
bundles, the edge's tables) is seen at the next event on that type, at a registry's backstop
reload, or at a restart. To make every pod reload one type now:

```bash
kn config refresh <tenant-slug> --type <config-type>
kn config refresh --platform --type <config-type>
```

It reads only `DATABASE_*` and enqueues one `kn.config.reload` event through the outbox; each
registry rebuilds the whole type in its own handler on every pod, so it is an operator's tool,
not a routine step. For a `ui-*` type it also closes open view watches; for an authorization
input it advances `authz_revision`.

## SQL, as a last resort

SQL skips every validator and takes no fence. If you must:

- Run as `kn_platform` on the primary, one statement per change, inside a transaction.
- Set `updated_at = now()` on every row you change, so the next builder save sees a conflict
  instead of silently winning against the old ETag.
- `ui_message` holds only the messages the tenant edited or added. For any other message, insert a row
  with the `id`, `key`, `locale` and `area` that `ui_message_live` shows for the tenant.
- A SQL edit writes no version: `_history` does not show it; the next API write's version does.
  Provenance compares content, so `modified` and reset still see it.
- Readers tolerate a bad row (the manifest drops a row that fails its schema and logs its name
  once), but prefer reset: it validates and versions.
- Then run [`kn config refresh`](#kn-config-refresh) for any cached type you touched.
