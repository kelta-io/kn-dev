// Boot step 6 (spec p1/11; spec p2/09a C2): the signed-in loads, in parallel, each with the
// request timeout. The caller's routes and setup categories come from `GET /api/ui/manifest`,
// which holds only the routes the caller may open; the settings list follows `links.next` under
// the client's link rule.
import type { BootApi, ResourcePage } from './ports.ts';

export interface MeIdentity {
  readonly userId: string | null;
  readonly email: string | null;
  readonly profileId: string | null;
}

export interface MePermissions {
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

export interface SignedInLoads {
  readonly identity: MeIdentity;
  readonly permissions: MePermissions;
  /** Effective `client` settings, by key. */
  readonly settings: Readonly<Record<string, unknown>>;
  readonly routes: readonly UiRouteRow[];
  readonly setupCategories: readonly UiSetupCategoryRow[];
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

function toIdentity(value: unknown): MeIdentity {
  const a = record(value);
  return { userId: str(a.userId), email: str(a.email), profileId: str(a.profileId) };
}

function toPermissions(value: unknown): MePermissions {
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

/**
 * The `ui-manifests` singleton (kn-protocol `ui-manifest.v1`): each relationship's resources, in
 * its `data` order, from `included`. A member the shell does not know is ignored.
 */
export function readUiManifest(document: unknown): {
  readonly routes: UiRouteRow[];
  readonly setupCategories: UiSetupCategoryRow[];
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
  return {
    routes: related('routes', 'ui-routes').map(toRouteRow).filter(notNull),
    setupCategories: related('setupCategories', 'ui-setup-categories').map(toCategoryRow).filter(notNull),
  };
}

/** Every load of step 6; rejects with the first failure (the client's `ApiError`). */
export async function loadSignedIn(api: BootApi, signal?: AbortSignal): Promise<SignedInLoads> {
  const options = signal === undefined ? {} : { signal };
  const [identity, permissions, settings, manifest] = await Promise.all([
    api.get<unknown>('/api/me/identity', options),
    api.get<unknown>('/api/me/permissions', options),
    allResources(api, '/api/me/settings', signal),
    api.get<unknown>('/api/ui/manifest', options),
  ]);
  return {
    identity: toIdentity(identity.data),
    permissions: toPermissions(permissions.data),
    settings: toSettings(settings),
    ...readUiManifest(manifest.data),
  };
}

/** `ui.http.timeout-ms` when it is an integer from 1 000 to 120 000 (spec p1/11 X18), else null. */
export function timeoutSetting(settings: Readonly<Record<string, unknown>>): number | null {
  const value = settings['ui.http.timeout-ms'];
  return typeof value === 'number' && Number.isInteger(value) && value >= 1000 && value <= 120_000 ? value : null;
}
