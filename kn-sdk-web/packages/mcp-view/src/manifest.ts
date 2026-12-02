/**
 * The View's synthetic UI manifest (kn-dev spec p8/08 R10): no routes, no menus, no slot
 * assignments, no adapters; the client settings' defaults from kn-protocol's settings catalog;
 * and the caller's permissions from `show_view`'s result (R4). A change of grants shows in the
 * next View, not in an open one.
 */

/** One `setting-definitions` record of a kn-protocol settings catalog. */
export interface SettingDefinition {
  readonly key: string;
  readonly default?: unknown;
  readonly exposure?: string;
}

/** The `client`-exposed settings of the given catalogs with their defaults, keys sorted. */
export function clientSettingDefaults(
  catalogs: readonly { readonly records: readonly SettingDefinition[] }[],
): Record<string, unknown> {
  const settings: [string, unknown][] = [];
  for (const catalog of catalogs) {
    for (const definition of catalog.records) {
      if (definition.exposure === 'client' && definition.default !== undefined) {
        settings.push([definition.key, definition.default]);
      }
    }
  }
  return Object.fromEntries(settings.sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)));
}

/** The `principal-permissions` attributes the core reads. */
export interface PermissionMaps {
  readonly systemPermissions: Readonly<Record<string, unknown>>;
  readonly objectPermissions: Readonly<Record<string, unknown>>;
  readonly fieldPermissions: Readonly<Record<string, unknown>>;
}

const NO_PERMISSIONS: PermissionMaps = { systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} };

function map(value: unknown): Readonly<Record<string, unknown>> {
  return typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : {};
}

/**
 * The three maps of `structuredContent.permissions`: the `GET /api/me/permissions` document
 * (`data.attributes`), or its attributes alone. Anything else is no permission at all.
 */
export function permissionMaps(permissions: unknown): PermissionMaps {
  const document = map(permissions);
  const attributes = 'data' in document ? map(map(document.data).attributes) : document;
  if (!('systemPermissions' in attributes || 'objectPermissions' in attributes || 'fieldPermissions' in attributes)) {
    return NO_PERMISSIONS;
  }
  return {
    systemPermissions: map(attributes.systemPermissions),
    objectPermissions: map(attributes.objectPermissions),
    fieldPermissions: map(attributes.fieldPermissions),
  };
}

/** The flat manifest the core installs (kn-ui-core `core::runtime_manifest` keeps it as it is). */
export function viewManifest(permissions: unknown, settings: Readonly<Record<string, unknown>>): unknown {
  return {
    routes: [],
    menus: [],
    slotAssignments: [],
    adapters: {},
    settings: { ...settings },
    principal: { permissions: permissionMaps(permissions) },
  };
}
