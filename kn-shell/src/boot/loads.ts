// Boot step 6 (spec p1/11; spec p2/09a C2; spec p2/40): the signed-in loads, in parallel, each
// with the request timeout. The caller and its permissions come from one
// `GET /api/me?include=permissions`; the caller's routes and setup categories from
// `GET /api/ui/manifest`, which holds only the routes the caller may open; the settings list
// follows `links.next` under the client's link rule.
import type { ModuleRouteRef } from '@kn/blocks';
import type { UiMenuItems } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import { readMessageCatalog } from '../i18n/catalog.ts';
import { toTheme, type UiTheme } from '../theme/apply.ts';
import type { BootApi, ResourcePage } from './ports.ts';
import { uiPaths } from './safeMode.ts';

/** The caller: the `principals` resource of `GET /api/me` (spec p2/40 → Non-resource endpoints). */
export interface Principal {
  readonly userId: string | null;
  readonly email: string | null;
  readonly displayName: string | null;
  readonly profileId: string | null;
  /**
   * The assignment this sign-in is bound to (`/api/me`'s `orgAssignment`, kn-dev spec p9/02 R27),
   * or null when the server names none.
   */
  readonly orgAssignmentId: string | null;
  /**
   * The node that assignment sits at (`/api/me`'s `orgNode`, kn-dev spec p9/02 R27), or null for
   * the tenant's root (whose id is the tenant's) or when the server names none. Boot stores it for
   * the next sign-in's `kn_org_node` (kn-dev spec p9/08 R13).
   */
  readonly orgNodeId: string | null;
  /**
   * The binding node as served: `/api/me`'s `orgNode` id, the root's included, or null when the
   * server names none. The shared core binds `{"$user": "orgNode"}` to it (kn-dev spec p9/13 R5).
   */
  readonly bindingNodeId: string | null;
  /** The zone views compute in (kn-dev spec p2/43 Q1): the user's, else the tenant default; null for the device's. */
  readonly timeZone: string | null;
  /**
   * The BCP 47 locale views format in (kn-dev spec p8/14 R29): the user's, else the tenant
   * default; null for the browser's.
   */
  readonly locale: string | null;
  /**
   * Set only on an impersonation token (`/api/me`'s `meta.impersonation`, kn-dev spec p10/14 R50):
   * who acts as the caller and in which mode. `expiresAt` is not served; the tab that opened the
   * impersonation holds it (`auth/impersonation.ts`).
   */
  readonly impersonation?: { readonly by: string | null; readonly mode: 'read-only' | 'read-write' };
}

/** The `principal-permissions` attributes, as loaded: the object and field maps are checked later. */
export interface PrincipalPermissions {
  readonly systemPermissions: Readonly<Record<string, boolean>>;
  readonly objectPermissions: Readonly<Record<string, unknown>>;
  readonly fieldPermissions: Readonly<Record<string, unknown>>;
}

/** One `ui-routes` row (spec p1/11 → `ui-routes`). `target` is checked by the router. */
export interface UiRouteRow {
  readonly id: string;
  readonly name: string;
  readonly path: string;
  readonly area: string | null;
  readonly chrome: string | null;
  readonly target: unknown;
  readonly title: string | null;
  readonly description: string | null;
  readonly icon: string | null;
  readonly permissions: readonly string[];
  readonly setupCategory: string | null;
  readonly enabled: boolean;
  readonly sortOrder: number;
}

export interface UiSetupCategoryRow {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly icon: string | null;
  readonly group: string;
  readonly sortOrder: number;
}

/** One `ui-menus` resource of the manifest (spec p2/22 → Manifest). */
export interface UiMenuRow {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
  /** `app`, `setup` or `user`; null on the personal menu. */
  readonly region: string | null;
  readonly sortOrder: number;
  readonly items: UiMenuItems;
}

/** One `ui-slot-assignments` resource of the manifest (spec p2/34 R18). */
export interface UiSlotRow {
  readonly name: string;
  readonly slot: string;
  readonly area: string;
  readonly collection: string | null;
  readonly target: unknown;
  readonly title: string | null;
  readonly sortOrder: number;
}

export interface SignedInLoads {
  /** The manifest's stamp (spec p2/33 R25): a later read with the same one changes nothing. */
  readonly version: string;
  readonly principal: Principal;
  readonly permissions: PrincipalPermissions;
  /** Effective `client` settings, by key. */
  readonly settings: Readonly<Record<string, unknown>>;
  readonly routes: readonly UiRouteRow[];
  readonly setupCategories: readonly UiSetupCategoryRow[];
  /** The caller's shared menus, in the manifest's order, each filtered for the caller. */
  readonly menus: readonly UiMenuRow[];
  /** The caller's personal menu, or null. */
  readonly favorites: UiMenuRow | null;
  /** The rows that apply to this caller, in the manifest's order. */
  readonly slotAssignments: readonly UiSlotRow[];
  /** The `ui-themes` row the caller's `ui.theme.active` names (kn-dev spec p2/23), or null. */
  readonly theme: UiTheme | null;
  /** The hash of the caller's message catalog (kn-dev spec p2/41): it moves with any copy change. */
  readonly messagesVersion: string | null;
  /**
   * The caller's data catalog (`GET /api/ui/messages`, kn-dev spec p2/41 → Copy): the app's copy,
   * such as kn-dev spec p3/12's approval actions. Null when the read failed: boot goes on, and a key
   * with no message shows as the key.
   */
  readonly messages: Messages | null;
  /** The manifest document as read: the shared core installs it whole (kn-dev spec p2/46 R36). */
  readonly document: unknown;
  /** The caller may enter safe mode (kn-dev spec p2/41 → Safe mode). */
  readonly safeModeAvailable: boolean;
  /** The tenant's `config.managed-by-git` (kn-dev spec p2/37 R18). */
  readonly managedByGit: ManagedByGit;
  /**
   * The manifest's `home` (kn-dev spec p5/10 C15): the route name the caller lands on after
   * sign-in, or null (not-found). Absent (safe mode) is null.
   */
  readonly home: string | null;
  /**
   * The module routes the caller may call (the manifest's `moduleRoutes`, kn-dev spec p4/12 C34):
   * `kn.module-route-button` shows only for a route listed here. A malformed entry is dropped.
   */
  readonly moduleRoutes: readonly ModuleRouteRef[];
  /** This tab is in safe mode: every re-read goes to the safe routes. */
  readonly safeMode: boolean;
}

/** A list never has more pages than this; a longer chain is a defect, not a reason to spin. */
const MAX_PAGES = 100;

type Resource = { readonly id?: unknown; readonly attributes?: unknown };

/** Every resource of a list, following `links.next` with `getLink` (the client checks the link). */
export async function allResources(api: BootApi, path: `/api/${string}`, signal?: AbortSignal): Promise<Resource[]> {
  const options = signal === undefined ? {} : { signal };
  const resources: Resource[] = [];
  let page = (await api.get<ResourcePage>(path, options)).data;
  for (let count = 1; ; count += 1) {
    resources.push(...(page.data ?? []));
    const next = page.links?.next;
    if (typeof next !== 'string' || next === '' || count >= MAX_PAGES) {
      return resources;
    }
    page = (await api.getLink<ResourcePage>(next, options)).data;
  }
}

const str = (value: unknown): string | null => (typeof value === 'string' ? value : null);
const num = (value: unknown, fallback: number): number => (typeof value === 'number' ? value : fallback);
const record = (value: unknown): Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : {};

export function toRouteRow(resource: Resource): UiRouteRow | null {
  const a = record(resource.attributes);
  const name = str(a.name);
  const path = str(a.path);
  if (name === null || path === null) {
    return null;
  }
  const permissions = Array.isArray(a.permissions)
    ? a.permissions.filter((p): p is string => typeof p === 'string')
    : [];
  return {
    id: str(resource.id) ?? name,
    name,
    path,
    area: str(a.area),
    chrome: str(a.chrome),
    target: a.target,
    title: str(a.title),
    description: str(a.description),
    icon: str(a.icon),
    permissions,
    setupCategory: str(a.setupCategory),
    enabled: a.enabled !== false,
    sortOrder: num(a.sortOrder, 0),
  };
}

export function toCategoryRow(resource: Resource): UiSetupCategoryRow | null {
  const a = record(resource.attributes);
  const name = str(a.name);
  const displayName = str(a.displayName);
  const group = str(a.group);
  if (name === null || displayName === null || group === null) {
    return null;
  }
  return {
    id: str(resource.id) ?? name,
    name,
    displayName,
    description: str(a.description),
    icon: str(a.icon),
    group,
    sortOrder: num(a.sortOrder, 0),
  };
}

function toPermissions(value: unknown): PrincipalPermissions {
  const a = record(value);
  const system: Record<string, boolean> = {};
  for (const [name, granted] of Object.entries(record(a.systemPermissions))) {
    system[name] = granted === true;
  }
  return {
    systemPermissions: system,
    objectPermissions: record(a.objectPermissions),
    fieldPermissions: record(a.fieldPermissions),
  };
}

function toSettings(resources: Resource[]): Record<string, unknown> {
  const settings: Record<string, unknown> = {};
  for (const resource of resources) {
    const a = record(resource.attributes);
    const key = str(a.key) ?? str(resource.id);
    if (key !== null) {
      settings[key] = a.value;
    }
  }
  return settings;
}

const notNull = <T>(value: T | null): value is T => value !== null;

/** One `ui-menus` resource of the manifest; a row without a name is dropped. */
function toMenuRow(resource: Resource): UiMenuRow | null {
  const a = record(resource.attributes);
  const id = str(resource.id);
  const name = str(a.name);
  if (id === null || name === null) {
    return null;
  }
  return {
    id,
    name,
    displayName: str(a.displayName) ?? name,
    region: str(a.region),
    sortOrder: typeof a.sortOrder === 'number' ? a.sortOrder : 0,
    items: Array.isArray(a.items) ? (a.items as UiMenuItems) : [],
  };
}

/** One `ui-slot-assignments` resource of the manifest; a row without a name or slot is dropped. */
function toSlotRow(resource: Resource): UiSlotRow | null {
  const a = record(resource.attributes);
  const name = str(a.name);
  const slot = str(a.slot);
  if (name === null || slot === null) {
    return null;
  }
  return {
    name,
    slot,
    area: str(a.area) ?? 'app',
    collection: str(a.collection),
    target: a.target,
    title: str(a.title),
    sortOrder: num(a.sortOrder, 0),
  };
}

/**
 * Whether the tenant's configuration comes from git (kn-dev spec p2/37 R12, R18): `warn` shows a
 * banner on setup pages, `block` makes them read-only. The server's hook is the control.
 */
export type ManagedByGit = 'off' | 'warn' | 'block';

/** An unknown or missing mode is `off`: the banner is presentation, the hook refuses writes. */
export function managedByGitOf(value: unknown): ManagedByGit {
  return value === 'warn' || value === 'block' ? value : 'off';
}

const MODULE_ID = /^[a-z][a-z0-9-]{1,62}$/;
const ROUTE_KEY = /^[a-z][a-z0-9-]{0,55}$/;
const ROUTE_METHODS = new Set(['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE']);
/** A lower-case DNS name: no port, no wildcard, no IP literal (kn-dev spec p4/12 C19). */
const REDIRECT_HOST = /^(?=.{1,253}$)(?:[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?\.)+[a-z](?:[a-z0-9-]{0,61}[a-z0-9])?$/;

function toModuleRoute(value: unknown): ModuleRouteRef | null {
  const entry = record(value);
  const module = str(entry.module);
  const key = str(entry.key);
  const path = str(entry.path);
  const methods = Array.isArray(entry.methods) ? entry.methods : [];
  if (
    module === null ||
    !MODULE_ID.test(module) ||
    key === null ||
    !ROUTE_KEY.test(key) ||
    path === null ||
    !path.startsWith('/') ||
    path.length > 256 ||
    methods.length === 0 ||
    !methods.every((method): method is string => typeof method === 'string' && ROUTE_METHODS.has(method))
  ) {
    return null;
  }
  if (entry.answer === undefined) {
    return { module, key, path, methods };
  }
  // An answer the shell does not know drops the route: the button must not show for it.
  const answer = record(entry.answer);
  const hosts = Array.isArray(answer.hosts) ? answer.hosts : [];
  if (
    answer.kind !== 'redirect' ||
    hosts.length === 0 ||
    hosts.length > 8 ||
    !hosts.every((host): host is string => typeof host === 'string' && REDIRECT_HOST.test(host))
  ) {
    return null;
  }
  return { module, key, path, methods, answer: { kind: 'redirect', hosts } };
}

/**
 * The manifest's `moduleRoutes` attribute (kn-protocol `ui-manifest.v1`, kn-dev spec p4/12 C34);
 * a document without it, or with something else there, is `[]`.
 */
export function moduleRoutesOf(value: unknown): readonly ModuleRouteRef[] {
  return (Array.isArray(value) ? value : []).map(toModuleRoute).filter(notNull);
}

/**
 * The `ui-manifests` singleton (kn-protocol `ui-manifest.v1`): each relationship's resources, in
 * its `data` order, from `included`. A member the shell does not know is ignored.
 */
export function readUiManifest(document: unknown): {
  readonly version: string;
  readonly routes: UiRouteRow[];
  readonly setupCategories: UiSetupCategoryRow[];
  readonly menus: UiMenuRow[];
  readonly favorites: UiMenuRow | null;
  readonly slotAssignments: UiSlotRow[];
  readonly theme: UiTheme | null;
  readonly messagesVersion: string | null;
  readonly safeModeAvailable: boolean;
  readonly managedByGit: ManagedByGit;
  readonly home: string | null;
  readonly moduleRoutes: readonly ModuleRouteRef[];
  /** The document as read: the shared core installs it whole (kn-dev spec p2/46 R36). */
  readonly document: unknown;
} {
  const doc = record(document);
  const included = new Map<string, Resource>();
  for (const item of Array.isArray(doc.included) ? doc.included : []) {
    const resource = record(item);
    const type = str(resource.type);
    const id = str(resource.id);
    if (type !== null && id !== null) {
      included.set(`${type}:${id}`, resource);
    }
  }
  const related = (name: string, type: string): Resource[] => {
    const data = record(record(record(doc.data).relationships)[name]).data;
    return (Array.isArray(data) ? data : []).flatMap((identifier: unknown) => {
      const id = str(record(identifier).id);
      const resource = id === null ? undefined : included.get(`${type}:${id}`);
      return resource === undefined ? [] : [resource];
    });
  };
  const one = (name: string, type: string): Resource | undefined => {
    const identifier = record(record(record(record(doc.data).relationships)[name]).data);
    return included.get(`${type}:${str(identifier.id)}`);
  };
  const favorite = one('favorites', 'ui-menus');
  const theme = one('theme', 'ui-themes');
  const attributes = record(record(doc.data).attributes);
  return {
    document,
    version: str(attributes.version) ?? '',
    routes: related('routes', 'ui-routes').map(toRouteRow).filter(notNull),
    setupCategories: related('setupCategories', 'ui-setup-categories').map(toCategoryRow).filter(notNull),
    menus: related('menus', 'ui-menus').map(toMenuRow).filter(notNull),
    favorites: favorite === undefined ? null : toMenuRow(favorite),
    slotAssignments: related('slotAssignments', 'ui-slot-assignments').map(toSlotRow).filter(notNull),
    // A malformed theme is the built-in one: the shell applies a theme whole or not at all.
    theme: theme === undefined ? null : toTheme(theme.attributes),
    messagesVersion: str(attributes.messagesVersion),
    safeModeAvailable: attributes.safeModeAvailable === true,
    managedByGit: managedByGitOf(attributes.managedByGit),
    home: str(attributes.home),
    moduleRoutes: moduleRoutesOf(attributes.moduleRoutes),
  };
}

/** `meta.impersonation` of `/api/me` (kn-dev spec p10/14 R50): nothing unless it is well formed. */
function readImpersonation(value: unknown): Pick<Principal, 'impersonation'> {
  const found = record(value);
  const mode = found.mode;
  if (mode !== 'read-only' && mode !== 'read-write') {
    return {};
  }
  const by = record(found.by);
  return { impersonation: { by: str(by.displayName) ?? str(by.id), mode } };
}

/**
 * `GET /api/me?include=permissions` (spec p2/40): `data` is the caller's `principals` resource,
 * its `permissions` relationship names the `principal-permissions` resource in `included`. An
 * answer without it breaks the contract: boot stops rather than guess what the caller holds.
 */
export function readMe(document: unknown): {
  readonly principal: Principal;
  readonly permissions: PrincipalPermissions;
} {
  const doc = record(document);
  const data = record(doc.data);
  const a = record(data.attributes);
  const relationships = record(data.relationships);
  const profile = record(record(relationships.profile).data);
  const assignment = record(record(relationships.orgAssignment).data);
  const node = str(record(record(relationships.orgNode).data).id);
  const tenant = str(record(record(relationships.tenant).data).id);
  const link = record(record(relationships.permissions).data);
  const type = str(link.type);
  const id = str(link.id);
  const included = (Array.isArray(doc.included) ? doc.included : []).map(record);
  const permissions = included.find((resource) => type !== null && resource.type === type && resource.id === id);
  if (str(data.type) !== 'principals' || permissions === undefined) {
    throw new Error('/api/me did not answer the principal with its permissions');
  }
  return {
    principal: {
      userId: str(data.id),
      email: str(a.email),
      displayName: str(a.displayName),
      profileId: str(profile.id),
      orgAssignmentId: str(assignment.id),
      orgNodeId: node === tenant ? null : node,
      bindingNodeId: node,
      timeZone: str(a.timeZone),
      locale: str(a.locale),
      ...readImpersonation(record(doc.meta).impersonation),
    },
    permissions: toPermissions(permissions.attributes),
  };
}

/**
 * Every load of step 6; rejects with the first failure (the client's `ApiError`), except the data
 * catalog's, which only leaves `messages` null. In safe mode the manifest and the catalog are the
 * package's (`/api/ui/safe/…`, kn-dev spec p2/41).
 */
export async function loadSignedIn(api: BootApi, signal?: AbortSignal, safeMode = false): Promise<SignedInLoads> {
  const options = signal === undefined ? {} : { signal };
  const paths = uiPaths(safeMode);
  const [me, settings, manifest, messages] = await Promise.all([
    api.get<unknown>('/api/me', { ...options, query: { include: 'permissions' } }),
    allResources(api, '/api/me/settings', signal),
    api.get<unknown>(paths.manifest, options),
    api.get<unknown>(paths.messages, options).then(
      (response) => readMessageCatalog(response.data),
      () => null,
    ),
  ]);
  return {
    ...readMe(me.data),
    settings: toSettings(settings),
    ...readUiManifest(manifest.data),
    messages,
    safeMode,
  };
}

/** What a changed manifest replaces in the signed-in loads. */
export type ManifestChange = Omit<SignedInLoads, 'settings' | 'safeMode' | 'messages'>;

/**
 * A later read of the manifest (spec p2/33 R27): null when its `version` is `known`, else the
 * document with the caller's permissions, since a row the caller gained needs both. Safe mode reads
 * the package's manifest, so the tenant's broken table never comes back (kn-dev spec p2/41).
 */
export async function reloadManifest(api: BootApi, known: string, safeMode = false): Promise<ManifestChange | null> {
  const manifest = readUiManifest((await api.get<unknown>(uiPaths(safeMode).manifest)).data);
  if (manifest.version === known) {
    return null;
  }
  const me = await api.get<unknown>('/api/me', { query: { include: 'permissions' } });
  return { ...readMe(me.data), ...manifest };
}

/** `ui.http.timeout-ms` when it is an integer from 1 000 to 120 000 (spec p1/11 X18), else null. */
export function timeoutSetting(settings: Readonly<Record<string, unknown>>): number | null {
  const value = settings['ui.http.timeout-ms'];
  return typeof value === 'number' && Number.isInteger(value) && value >= 1000 && value <= 120_000 ? value : null;
}
