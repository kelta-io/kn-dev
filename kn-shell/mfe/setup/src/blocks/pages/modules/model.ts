// The modules pages' rules (kn-dev spec p4/09), apart from their rendering: the shapes the blocks
// read from the server's answers (kn-protocol `module-version.v1`, `tenant-module.v1`,
// `tenant-module-plan.v1`), each narrowed without trusting it, version order, and a refusal's text.
// Nothing here rewrites what the server said: a disclosure, a blocker's detail and a widening reach
// the screen as the plan states them (spec D3).
import { isApiError } from '@kn/sdk';

export type Json = Readonly<Record<string, unknown>>;

export const isObject = (value: unknown): value is Json =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
export const str = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);
export const list = (value: unknown): readonly unknown[] => (Array.isArray(value) ? value : []);
export const objects = (value: unknown): readonly Json[] => list(value).filter(isObject);
export const strings = (value: unknown): readonly string[] =>
  list(value).filter((item): item is string => typeof item === 'string');

/** A value as the screen shows it when it has no shape of its own: text as is, else compact JSON. */
export function shown(value: unknown): string {
  if (typeof value === 'string') {
    return value;
  }
  return value === undefined ? '' : JSON.stringify(value);
}

export interface Resource {
  readonly id: string;
  readonly type: string;
  readonly attributes: Json;
  readonly relationships: Json;
  readonly meta: Json;
}

export function readResource(value: unknown): Resource | null {
  if (!isObject(value) || typeof value.id !== 'string') {
    return null;
  }
  return {
    id: value.id,
    type: str(value.type) ?? '',
    attributes: isObject(value.attributes) ? value.attributes : {},
    relationships: isObject(value.relationships) ? value.relationships : {},
    meta: isObject(value.meta) ? value.meta : {},
  };
}

/** The id a to-one relationship names, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const relationship = resource.relationships[name];
  const data = isObject(relationship) ? relationship.data : null;
  return isObject(data) ? str(data.id) : null;
}

// --- versions ---------------------------------------------------------------------------------

export interface ModuleVersion {
  readonly id: string;
  readonly moduleId: string;
  readonly version: string;
  readonly name: string;
  readonly author: string | null;
  readonly tier: string;
  readonly source: string;
  readonly origin: string;
  readonly baseUrl: string | null;
  readonly manifestSha256: string;
  readonly uiSha256: string | null;
  readonly withdrawn: boolean;
  readonly files: readonly Json[];
  readonly manifest: Json | null;
  readonly package: Json | null;
}

export function readVersion(value: unknown): ModuleVersion | null {
  const resource = readResource(value);
  if (resource === null) {
    return null;
  }
  const a = resource.attributes;
  return {
    id: resource.id,
    moduleId: str(a.moduleId) ?? '',
    version: str(a.version) ?? '',
    name: str(a.name) ?? str(a.moduleId) ?? '',
    author: str(a.author),
    tier: str(a.tier) ?? '',
    source: str(a.source) ?? '',
    origin: str(a.origin) ?? '',
    baseUrl: str(a.baseUrl),
    manifestSha256: str(a.manifestSha256) ?? '',
    uiSha256: str(a.uiSha256),
    withdrawn: a.withdrawn === true,
    files: objects(a.files),
    manifest: isObject(a.manifest) ? a.manifest : null,
    package: isObject(a.package) ? a.package : null,
  };
}

/** Semver order: numeric core first, a release above its pre-releases, then the pre-release text. */
export function compareVersions(a: string, b: string): number {
  const parse = (version: string) => {
    const [core = '', pre] = version.split('+')[0]?.split('-', 2) ?? [];
    return { parts: core.split('.').map((part) => Number.parseInt(part, 10) || 0), pre: pre ?? null };
  };
  const left = parse(a);
  const right = parse(b);
  for (let i = 0; i < 3; i += 1) {
    const diff = (left.parts[i] ?? 0) - (right.parts[i] ?? 0);
    if (diff !== 0) {
      return diff;
    }
  }
  if (left.pre === right.pre) {
    return 0;
  }
  if (left.pre === null) {
    return 1;
  }
  if (right.pre === null) {
    return -1;
  }
  return left.pre < right.pre ? -1 : 1;
}

export interface ModuleGroup {
  readonly moduleId: string;
  readonly versions: readonly ModuleVersion[];
}

/** Versions by module id (ascending), each module's newest version first (spec C8). */
export function groupVersions(versions: readonly ModuleVersion[]): ModuleGroup[] {
  const groups = new Map<string, ModuleVersion[]>();
  for (const version of versions) {
    groups.set(version.moduleId, [...(groups.get(version.moduleId) ?? []), version]);
  }
  return [...groups.entries()]
    .sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0))
    .map(([moduleId, rows]) => ({
      moduleId,
      versions: rows.sort((a, b) => compareVersions(b.version, a.version)),
    }));
}

/** What the tenant may do with `version`, from its installs: by module id, the installed version. */
export function versionChoice(
  version: ModuleVersion,
  installed: ReadonlyMap<string, string>,
): 'install' | 'upgrade' | 'installed' | null {
  const have = installed.get(version.moduleId);
  if (have === undefined) {
    return 'install';
  }
  const order = compareVersions(version.version, have);
  return order === 0 ? 'installed' : order > 0 ? 'upgrade' : null;
}

/** The files of a version's package document, parsed: path to JSON value (unparseable: left out). */
export function packageFiles(document: Json | null): ReadonlyMap<string, unknown> {
  const files = new Map<string, unknown>();
  for (const file of objects(document?.files)) {
    const path = str(file.path);
    if (path === null || typeof file.content !== 'string') {
      continue;
    }
    try {
      files.set(path, JSON.parse(file.content));
    } catch {
      // A file that is not JSON declares nothing these pages show.
    }
  }
  return files;
}

/** The rows of the package's `records/<type>.json`. */
export function packageRows(files: ReadonlyMap<string, unknown>, type: string): readonly Json[] {
  const file = files.get(`records/${type}.json`);
  return isObject(file) ? objects(file.records) : [];
}

/** The record types the package ships rows of, in path order. */
export function packageTypes(files: ReadonlyMap<string, unknown>): string[] {
  return [...files.keys()]
    .map((path) => /^records\/([a-z][a-z0-9-]*)\.json$/.exec(path)?.[1])
    .filter((type): type is string => type !== undefined)
    .sort();
}

/** A module route's public path below the app origin (kn-dev spec p4/06 C3). */
export function routePublicPath(slug: string, moduleId: string, path: string): string {
  return `/${slug}/modules/${moduleId}${path === '/' ? '' : path}`;
}

// --- installs ---------------------------------------------------------------------------------

export interface Install {
  readonly id: string;
  readonly moduleId: string;
  readonly name: string;
  readonly version: string;
  readonly source: string;
  readonly baseUrl: string | null;
  readonly enabled: boolean;
  readonly status: string;
  readonly lastError: Json | null;
  readonly acknowledgedVersion: string | null;
  readonly settling: boolean;
  readonly grants: Json;
  readonly settings: Json;
  readonly resolvedSettings: Json;
  readonly health: Json;
  readonly versionId: string | null;
  readonly lastApplyId: string | null;
}

export function readInstall(value: unknown): Install | null {
  const resource = readResource(value);
  if (resource === null) {
    return null;
  }
  const a = resource.attributes;
  const number = (item: unknown): number => (typeof item === 'number' ? item : 0);
  return {
    id: resource.id,
    moduleId: str(a.moduleId) ?? '',
    name: str(a.name) ?? str(a.moduleId) ?? '',
    version: str(a.version) ?? '',
    source: str(a.source) ?? '',
    baseUrl: str(a.baseUrl),
    enabled: a.enabled !== false,
    status: str(a.status) ?? '',
    lastError: isObject(a.lastError) ? a.lastError : null,
    acknowledgedVersion: str(a.acknowledgedVersion),
    settling: number(a.noticeSequence) > number(a.deliveredSequence),
    grants: isObject(a.grants) ? a.grants : {},
    settings: isObject(a.settings) ? a.settings : {},
    resolvedSettings: isObject(a.resolvedSettings) ? a.resolvedSettings : {},
    health: isObject(a.health) ? a.health : {},
    versionId: relatedId(resource, 'moduleVersion'),
    lastApplyId: relatedId(resource, 'lastApply'),
  };
}

// --- the plan ---------------------------------------------------------------------------------

export type Operation = 'install' | 'upgrade' | 'uninstall';

export const operationOf = (value: unknown): Operation | null =>
  value === 'install' || value === 'upgrade' || value === 'uninstall' ? value : null;

export interface Finding {
  readonly code: string;
  readonly detail: string;
  readonly pointer: string | null;
  readonly meta: Json;
}

export function readFindings(value: unknown): Finding[] {
  return objects(value).map((item) => ({
    code: str(item.code) ?? '',
    detail: str(item.detail) ?? '',
    pointer: typeof item.pointer === 'string' ? item.pointer : null,
    meta: isObject(item.meta) ? item.meta : {},
  }));
}

export interface ModulePlanData {
  readonly operation: Operation;
  readonly digest: string;
  readonly moduleId: string;
  readonly fromVersion: string | null;
  readonly toVersion: string | null;
  readonly empty: boolean;
  readonly grants: {
    readonly system: readonly Json[];
    readonly objects: readonly Json[];
    readonly fields: readonly Json[];
  };
  readonly capabilities: readonly Json[];
  readonly egress: readonly string[];
  readonly credentials: readonly Json[];
  readonly requires: readonly Json[];
  readonly ui: Json | null;
  readonly widened: readonly Json[];
  readonly steps: readonly Json[];
  readonly adopted: readonly Json[];
  readonly kept: readonly Json[];
  readonly dataStays: Json | null;
  readonly destructive: readonly Json[];
  readonly blockers: readonly Finding[];
  readonly warnings: readonly Finding[];
  readonly settings: readonly Json[];
}

/** kn-protocol `tenant-module-plan.v1`'s attributes; null for an answer that is not a plan. */
export function readPlan(value: unknown): ModulePlanData | null {
  if (!isObject(value)) {
    return null;
  }
  const operation = operationOf(value.operation);
  const digest = str(value.digest);
  if (operation === null || digest === null) {
    return null;
  }
  const consent = isObject(value.consent) ? value.consent : {};
  const grants = isObject(consent.grants) ? consent.grants : {};
  const pack = isObject(value.package) ? value.package : {};
  return {
    operation,
    digest,
    moduleId: str(value.moduleId) ?? '',
    fromVersion: str(value.fromVersion),
    toVersion: str(value.toVersion),
    empty: value.empty === true,
    grants: { system: objects(grants.system), objects: objects(grants.objects), fields: objects(grants.fields) },
    capabilities: objects(consent.capabilities),
    egress: strings(consent.egress),
    credentials: objects(consent.credentials),
    requires: objects(consent.requires),
    ui: isObject(consent.ui) ? consent.ui : null,
    widened: objects(consent.widened),
    steps: objects(pack.steps),
    adopted: objects(pack.adopted),
    kept: objects(pack.kept),
    dataStays: isObject(pack.dataStays) ? pack.dataStays : null,
    destructive: objects(value.destructive),
    blockers: readFindings(value.blockers),
    warnings: readFindings(value.warnings),
    settings: objects(value.settings),
  };
}

/** Whether the plan may open the consent dialog: a blocker or an empty plan cannot be applied. */
export function reviewable(plan: ModulePlanData | null, blockers: readonly Finding[]): boolean {
  return plan !== null && !plan.empty && blockers.length === 0;
}

// --- refusals ---------------------------------------------------------------------------------

/** A refusal's first code, or null. */
export const codeOf = (error: unknown): string | null => (isApiError(error) ? error.code : null);

/** A refusal's first `meta`, never trusted for shape. */
export function metaOf(error: unknown): Json {
  const meta = isApiError(error) ? error.errors[0]?.meta : undefined;
  return isObject(meta) ? meta : {};
}

/** The server's words for a refusal: its detail, else its code, else `fallback`. */
export function detailOf(error: unknown, fallback: string): string {
  if (isApiError(error)) {
    return error.detail ?? error.code ?? fallback;
  }
  return fallback;
}
