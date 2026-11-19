# Menus

Config types: `ui-menus`, and the copy and look it uses: `ui-messages`, `ui-themes`,
`ui-setup-categories`. Read each schema with `describe_config_type` (or
`kn://config-types/{type}`) before you write one.

## `ui-menus`

A menu is the app's navigation: its natural key is its `name`, it has a `displayName`, and its
`items` are `[{key, route, …}]`, each a link to a route of the app by the route's key (such as
`core.app.home`), optionally nested. An item whose route the person may not open is not shown to
them, so a menu never grants access.

## `ui-messages`, `ui-themes`, `ui-setup-categories`

- `ui-messages`: the app's copy, by message key and locale; a tenant row overrides the shipped
  text.
- `ui-themes`: colors, typography and logos.
- `ui-setup-categories`: how setup screens are grouped.

Get an item first (`get_config_item`), change its `content`, then `plan_config` and apply the
digest (kn://docs/configuration).
