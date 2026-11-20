/**
 * kn-alerting (kn-dev specs/p6/01-alerting-watches.md): the module, registered by the platform
 * admin and installed by a tenant's admin, beside the stack (spec C15). Not a test file.
 *
 * The stack reaches kn-alerting through the module fixture's proxy (spec p4/10 C35):
 * `proxy('/kn-alerting', upstream)` forwards every request below that prefix to kn-alerting's own
 * address `KN_ALERTING_URL`, as acceptance/modules does for kn-billing. kn-alerting runs with
 * `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-alerting`.
 *
 * Callers (spec §6): two portal members on a profile with the C10 member grants, each called with an
 * admin-minted PAT (spec p2/25 design call 8); a staff user (`INTERNAL`) holding `VIEW_ALL_DATA`
 * only; and tenant A's admin, whose System Administrator profile holds `MODIFY_ALL_DATA`.
 */
import { createHash, randomBytes } from 'node:crypto';

import type { APIRequestContext } from '@playwright/test';

import type { FixtureSpace, ModuleFixture } from '../../modules/support/module-fixture.mjs';
import {
  admin,
  call,
  create,
  isRecord,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  type ApiResult,
  type Client,
  type Resource,
} from './api';
import { registerSecret } from './run-secrets';
import { expect } from './test';

export const ALERTING_ID = 'kn-alerting';
export const ALERTING_PREFIX = `/${ALERTING_ID}`;
export const TARGETS = 'kn_alerting_targets';
export const WATCHES = 'kn_alerting_watches';
export const SLOTS = 'kn_alerting_slots';
export const ALERTS = 'kn_alerting_alerts';
export const DELIVERIES = 'kn_alerting_deliveries';
export const COLLECTIONS = [TARGETS, WATCHES, SLOTS, ALERTS, DELIVERIES] as const;
export const DATES_RULE = 'dates-in-order';

export const REGISTRY = '/api/admin/module-versions';
export const VERSIONS = '/api/module-versions';
const INSTALLS = '/api/tenant-modules';
const PLANS = '/api/tenant-module-plans';
const APPLIES = '/api/tenant-module-applies';

/** kn-alerting's own address (plain HTTP), or `null`: every kn-alerting case skips without it. */
export const alertingUrl: string | null = process.env.KN_ALERTING_URL?.trim() || null;

/** Why the kn-alerting cases cannot run here, or `null` when they can. */
export function alertingUnavailable(operator: Client | null): string | null {
  if (alertingUrl === null) return 'KN_ALERTING_URL is not set (spec p6/01 C15)';
  if (operator === null) return 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: kn-alerting is a registered version';
  return null;
}

/** Routes kn-alerting's prefix to kn-alerting; returns the manifest URL the platform registers. */
export function proxyAlerting(fixture: ModuleFixture): string {
  if (alertingUrl === null) throw new Error('kn-alerting unavailable');
  const base = fixture.proxy(ALERTING_PREFIX, alertingUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}

// ---------------------------------------------------------------------------------------------
// Registry, plans and installs (spec p4/01, p4/03)
// ---------------------------------------------------------------------------------------------

/** Registers a version by its manifest URL at `path`; returns the stored version's id. */
export async function registerVersion(request: APIRequestContext, client: Client, url: string, path = REGISTRY): Promise<string> {
  // 200 when an earlier run left the same version registered (the fetch is idempotent).
  const fetched = await create(request, client, path, 'module-versions', { url });
  expect([200, 201], show(fetched)).toContain(fetched.status);
  return resourceOf(fetched).id;
}

export interface Planned {
  readonly operation: 'install' | 'upgrade' | 'uninstall';
  readonly versionId?: string;
  readonly installId?: string;
  readonly removeData?: boolean;
}

function planBody(type: string, planned: Planned, extra: Record<string, unknown>): unknown {
  const relationships: Record<string, unknown> = {};
  if (planned.versionId !== undefined) relationships.moduleVersion = { data: { type: 'module-versions', id: planned.versionId } };
  if (planned.installId !== undefined) relationships.tenantModule = { data: { type: 'tenant-modules', id: planned.installId } };
  const attributes: Record<string, unknown> = { operation: planned.operation, ...extra };
  if (planned.removeData !== undefined) attributes.removeData = planned.removeData;
  return { data: { type, attributes, relationships } };
}

/** `POST /api/tenant-module-plans`; asserts nothing. */
export function planOf(request: APIRequestContext, client: Client, planned: Planned): Promise<ApiResult> {
  return call(request, client, 'POST', PLANS, planBody('tenant-module-plans', planned, {}));
}

/** `POST /api/tenant-module-applies` with `digest`; asserts nothing. */
export function applyOf(request: APIRequestContext, client: Client, planned: Planned, digest: string, allowDestructive: boolean): Promise<ApiResult> {
  return call(request, client, 'POST', APPLIES, planBody('tenant-module-applies', planned, { planDigest: digest, allowDestructive }));
}

export interface Finding {
  readonly code: string;
  readonly pointer?: string;
  readonly meta?: Record<string, unknown>;
}

/** A `200` plan's attributes. */
export function planAttributes(plan: ApiResult): Record<string, unknown> {
  expect(plan.status, show(plan)).toBe(200);
  return resourceOf(plan).attributes;
}

/** A plan's blockers. */
export function blockersOf(plan: ApiResult): Finding[] {
  const blockers = planAttributes(plan).blockers;
  return Array.isArray(blockers) ? blockers.filter((entry): entry is Finding => isRecord(entry) && typeof entry.code === 'string') : [];
}

/** Plans, expects no blocker, applies with `allowDestructive`; returns the install's id. */
export async function planAndApply(request: APIRequestContext, client: Client, planned: Planned, allowDestructive = true): Promise<string> {
  const plan = await planOf(request, client, planned);
  expect(blockersOf(plan), show(plan)).toEqual([]);
  const applied = await applyOf(request, client, planned, resourceOf(plan).id, allowDestructive);
  expect(applied.status, show(applied)).toBe(201);
  const related = resourceOf(applied).relationships?.tenantModule;
  const data = isRecord(related) ? related.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : (planned.installId ?? '');
}

/** Waits until the install is active and its notices settled (spec p4/03 C22). */
export async function awaitActive(request: APIRequestContext, client: Client, installId: string): Promise<Resource> {
  const read = await until(
    () => call(request, client, 'GET', `${INSTALLS}/${installId}`),
    (result) =>
      result.status === 200 &&
      resourceOf(result).attributes.status === 'active' &&
      resourceOf(result).attributes.deliveredSequence === resourceOf(result).attributes.noticeSequence,
    60_000,
  );
  expect(read.status, show(read)).toBe(200);
  expect(resourceOf(read).attributes.status, show(read)).toBe('active');
  return resourceOf(read);
}

/** Installs `versionId` for `client`'s tenant (destructive: spec C1) and waits until it is active. */
export async function install(request: APIRequestContext, client: Client, versionId: string): Promise<string> {
  const installId = await planAndApply(request, client, { operation: 'install', versionId });
  await awaitActive(request, client, installId);
  return installId;
}

/** Plans and applies an uninstall; any outcome is accepted (cleanup), refusals go to stderr. */
export async function uninstallQuietly(request: APIRequestContext, client: Client, installId: string | null, removeData = true): Promise<void> {
  if (installId === null) return;
  const planned: Planned = { operation: 'uninstall', installId, removeData };
  const plan = await planOf(request, client, planned);
  if (plan.status !== 200) {
    if (plan.status !== 404) console.warn(`cleanup: uninstall plan of ${installId}: ${show(plan)}`);
    return;
  }
  const applied = await applyOf(request, client, planned, resourceOf(plan).id, true);
  if (applied.status >= 300) console.warn(`cleanup: uninstall apply of ${installId}: ${show(applied)}`);
}

// ---------------------------------------------------------------------------------------------
// Test packages served by the module fixture (spec C9's plan cases)
// ---------------------------------------------------------------------------------------------

export interface TreeFile {
  readonly path: string;
  readonly content: string;
}

function sha256Hex(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

/** A package tree file `records/<type>.json`. */
export function recordsFile(type: string, records: readonly Record<string, unknown>[]): TreeFile {
  return { path: `records/${type}.json`, content: JSON.stringify({ collection: type, records }) };
}

/** A module id no other case or run uses. */
export function fixtureModuleId(): string {
  return `acc-${randomBytes(6).toString('hex')}`;
}

/**
 * Serves a package-only tenant module version (no UI, no base URL) in `space`: its package document
 * and its manifest, which pins the document's digest (spec p4/01 C8, C9). Returns the manifest URL.
 */
export function serveTestPackage(
  space: FixtureSpace,
  id: string,
  version: string,
  files: readonly TreeFile[],
  permissions: Record<string, unknown>,
): string {
  const packageJson: TreeFile = { path: 'package.json', content: `${JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }, null, 2)}\n` };
  const packageBody = JSON.stringify({ formatVersion: 1, files: [packageJson, ...files] });
  const packagePath = `${version}/kn-package.json`;
  space.serve(packagePath, { body: packageBody });
  const manifest = {
    protocolVersion: 2,
    id,
    version,
    name: `Acceptance ${id}`,
    description: 'A test package of the p6/01 cases.',
    tier: 'tenant',
    permissions,
    package: { path: 'kn-package.json', sha256: sha256Hex(packageBody) },
  };
  return space.serve(`${version}/kn-module.json`, { body: `${JSON.stringify(manifest, null, 2)}\n` });
}

// ---------------------------------------------------------------------------------------------
// Profiles, users and callers
// ---------------------------------------------------------------------------------------------

export interface Crud {
  readonly canCreate?: boolean;
  readonly canRead?: boolean;
  readonly canEdit?: boolean;
  readonly canDelete?: boolean;
}

export const READ: Crud = { canRead: true };
export const ALL: Crud = { canCreate: true, canRead: true, canEdit: true, canDelete: true };

function doc(type: string, attributes: Record<string, unknown>, relationships: Record<string, unknown> = {}): unknown {
  return { data: { type, attributes, ...(Object.keys(relationships).length === 0 ? {} : { relationships }) } };
}

function to(type: string, id: string | null): { data: { type: string; id: string } | null } {
  return { data: id === null ? null : { type, id } };
}

/** The id of tenant collection `name`, as `client` reads it. */
export async function collectionId(request: APIRequestContext, name: string, client: Client = admin): Promise<string> {
  const found = await call(request, client, 'GET', `/api/collections?filter[name]=${encodeURIComponent(name)}`);
  expect(found.status, show(found)).toBe(200);
  const rows = resourcesOf(found);
  expect(rows.length, `one collection named ${name}: ${show(found)}`).toBe(1);
  return rows[0].id;
}

/** Creates a profile with `API_ACCESS`, `system` and `grants` (collection name → flags); returns its id. */
export async function profileWith(
  request: APIRequestContext,
  grants: Readonly<Record<string, Crud>>,
  system: readonly string[] = [],
): Promise<string> {
  const deadline = Date.now() + 15_000;
  const body = doc('profiles', { name: uniqueName('Acc p601'), description: 'kn-acceptance p6/01' });
  let created = await call(request, admin, 'POST', '/api/profiles', body);
  while (created.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    created = await call(request, admin, 'POST', '/api/profiles', body);
  }
  expect(created.status, show(created)).toBe(201);
  const profile = resourceOf(created).id;
  await grantOn(request, profile, grants, ['API_ACCESS', ...system]);
  return profile;
}

/** Adds system permissions and object grants to an existing profile; returns the grant ids. */
export async function grantOn(
  request: APIRequestContext,
  profile: string,
  grants: Readonly<Record<string, Crud>>,
  system: readonly string[] = [],
): Promise<{ system: string[]; objects: string[] }> {
  const made = { system: [] as string[], objects: [] as string[] };
  for (const permission of system) {
    const granted = await call(
      request,
      admin,
      'POST',
      '/api/profile-system-permissions',
      doc('profile-system-permissions', { permissionName: permission }, { profileId: to('profiles', profile) }),
    );
    expect(granted.status, `grant ${permission}: ${show(granted)}`).toBe(201);
    made.system.push(resourceOf(granted).id);
  }
  for (const [collection, flags] of Object.entries(grants)) {
    const granted = await call(
      request,
      admin,
      'POST',
      '/api/profile-object-permissions',
      doc(
        'profile-object-permissions',
        { canCreate: false, canRead: false, canEdit: false, canDelete: false, ...flags },
        { profileId: to('profiles', profile), collectionId: to('collections', await collectionId(request, collection)) },
      ),
    );
    expect(granted.status, `object grant on ${collection}: ${show(granted)}`).toBe(201);
    made.objects.push(resourceOf(granted).id);
  }
  return made;
}

/** The C10 member grants. */
export const MEMBER_GRANTS: Readonly<Record<string, Crud>> = {
  [TARGETS]: READ,
  [WATCHES]: ALL,
  [ALERTS]: READ,
  [DELIVERIES]: READ,
};

export interface Caller {
  readonly client: Client;
  readonly userId: string;
}

/** A user of `userType` on `profile`, called through an admin-minted PAT. */
export async function userOn(request: APIRequestContext, profile: string, userType: 'PORTAL' | 'INTERNAL', label: string): Promise<Caller> {
  const email = `acc-p601-${randomBytes(5).toString('hex')}@example.com`;
  const created = await call(
    request,
    admin,
    'POST',
    '/api/users',
    doc('users', { email, userType, status: 'ACTIVE' }, { profileId: to('profiles', profile) }),
  );
  expect(created.status, show(created)).toBe(201);
  const userId = resourceOf(created).id;
  const expiresAt = new Date(Date.now() + 86_400_000).toISOString();
  const minted = await call(
    request,
    admin,
    'POST',
    `/api/admin/users/${userId}/tokens`,
    doc('personal-access-tokens', { name: uniqueName('acc'), expiresAt }),
  );
  expect(minted.status, `mint a PAT: ${show(minted)}`).toBe(201);
  return { client: { label, base: admin.base, token: String(resourceOf(minted).attributes.token) }, userId };
}

/** Deactivates a user (cleanup); any outcome is accepted. */
export async function deactivate(request: APIRequestContext, userId: string): Promise<void> {
  await call(request, admin, 'PATCH', `/api/users/${userId}`, { data: { type: 'users', id: userId, attributes: { status: 'INACTIVE' } } });
}

/** The user id of `client` (`GET /api/me`). */
export async function userIdOf(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

/** Reads `path` as `client` until it is not `401`/`403`/`503` (a new grant reaching the edge), up to 30 s. */
export async function admitted(request: APIRequestContext, client: Client, path: string): Promise<ApiResult> {
  return until(() => call(request, client, 'GET', path), (result) => ![401, 403, 503].includes(result.status), 30_000);
}

// ---------------------------------------------------------------------------------------------
// Records
// ---------------------------------------------------------------------------------------------

/** `POST /api/kn_alerting_targets`; asserts nothing. */
export function postTarget(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return call(request, client, 'POST', `/api/${TARGETS}`, doc(TARGETS, attributes));
}

/** A fresh active target, created by the admin. */
export async function newTarget(request: APIRequestContext, extra: Record<string, unknown> = {}): Promise<Resource> {
  const created = await postTarget(request, admin, {
    source: 'acc-p601',
    externalId: uniqueName('ext'),
    name: uniqueName('Target'),
    category: 'acceptance',
    ...extra,
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

export interface WatchInput {
  readonly target: string;
  /** The `member` relationship; omitted, the platform stamps the caller. */
  readonly member?: string | null;
  readonly attributes?: Record<string, unknown>;
}

/** `POST /api/kn_alerting_watches`; asserts nothing. */
export function postWatch(request: APIRequestContext, client: Client, input: WatchInput): Promise<ApiResult> {
  const relationships: Record<string, unknown> = { target: to(TARGETS, input.target) };
  if (input.member !== undefined) relationships.member = to('users', input.member);
  return call(request, client, 'POST', `/api/${WATCHES}`, doc(WATCHES, input.attributes ?? {}, relationships));
}

/** A watch `client` creates on `target`; asserts `201`. */
export async function newWatch(request: APIRequestContext, client: Client, target: string, attributes: Record<string, unknown> = {}): Promise<Resource> {
  const created = await postWatch(request, client, { target, attributes });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** `PATCH /api/{collection}/{id}` with attributes and relationships; asserts nothing. */
export function patchRecord(
  request: APIRequestContext,
  client: Client,
  collection: string,
  id: string,
  attributes: Record<string, unknown>,
  relationships: Record<string, unknown> = {},
  ifMatch?: string,
): Promise<ApiResult> {
  const body = { data: { type: collection, id, attributes, ...(Object.keys(relationships).length === 0 ? {} : { relationships }) } };
  return ifMatch === undefined
    ? call(request, client, 'PATCH', `/api/${collection}/${id}`, body)
    : callWithHeaders(request, client, 'PATCH', `/api/${collection}/${id}`, body, { 'If-Match': ifMatch });
}

/** A relationship to a user, for `patchRecord`. */
export function toUser(id: string | null): { data: { type: string; id: string } | null } {
  return to('users', id);
}

/** A relationship to a target, for `patchRecord`. */
export function toTarget(id: string): { data: { type: string; id: string } | null } {
  return to(TARGETS, id);
}

/** The id a resource's to-one relationship names, or null. */
export function relatedId(resource: Resource, name: string): string | null {
  const related = resource.relationships?.[name];
  const data = isRecord(related) ? related.data : null;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

/** One call with extra headers (`If-Match`); asserts nothing. */
export async function callWithHeaders(
  request: APIRequestContext,
  client: Client,
  method: 'GET' | 'PATCH' | 'DELETE',
  path: string,
  body: unknown,
  headers: Record<string, string>,
): Promise<ApiResult> {
  const sent: Record<string, string> = { Accept: 'application/vnd.api+json', ...headers };
  if (client.token !== null) sent.Authorization = `Bearer ${registerSecret(client.token)}`;
  if (body !== undefined) sent['Content-Type'] = 'application/vnd.api+json';
  const response = await request.fetch(`${client.base}${path}`, {
    method,
    headers: sent,
    data: body === undefined ? undefined : JSON.stringify(body),
    failOnStatusCode: false,
  });
  const text = await response.text();
  let parsed: unknown = {};
  try {
    parsed = text.trim() === '' ? {} : JSON.parse(text);
  } catch {
    parsed = { raw: text };
  }
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed }, headers: response.headers() };
}

/** Every row of `collection` `client` lists with `query` (one page of up to 200). */
export async function listed(request: APIRequestContext, client: Client, collection: string, query = ''): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/${collection}?page[size]=200${query === '' ? '' : `&${query}`}`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Creates a member quota on active watches; returns its id. */
export async function watchCap(request: APIRequestContext, limit: number, appliesTo: readonly string[] = ['PORTAL']): Promise<string> {
  const name = uniqueName('acc-p601-cap').replace(/_/g, '-').toLowerCase().slice(0, 60);
  const created = await create(request, admin, '/api/member-quotas', 'member-quotas', {
    name,
    label: `Acceptance ${name}`,
    collection: WATCHES,
    entitlement: `acc-${randomBytes(6).toString('hex')}`,
    default: limit,
    appliesTo,
    where: { status: ['active'] },
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** Deletes a row; any outcome is accepted (cleanup). */
export async function dropRow(request: APIRequestContext, client: Client, collection: string, id: string | null): Promise<void> {
  if (id !== null) await call(request, client, 'DELETE', `/api/${collection}/${id}`);
}
