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
import { credentialRequest, credentialText } from '../../support/credential-results';
import { retryOwnedModuleCleanup } from '../../support/owned-module-cleanup';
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
import { storedId, wire } from '../../support/wire';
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

/** Cleans up an install created by this fixture, including explicitly refused transient plans.
 * A fresh plan may become stale as metadata or module notices settle. Confirm absence before
 * allowing the next test to reuse the tenant. Direct install/upgrade/uninstall contract cases
 * use planOf and applyOf and still assert the first response.
 */
export async function uninstallQuietly(request: APIRequestContext, client: Client, installId: string | null, removeData = true): Promise<void> {
  if (installId === null) return;
  const planned: Planned = { operation: 'uninstall', installId, removeData };
  const result = await retryOwnedModuleCleanup(async () => {
    const plan = await planOf(request, client, planned);
    if (plan.status !== 200) return plan;
    return applyOf(request, client, planned, resourceOf(plan).id, true);
  });
  expect([201, 404], `cleanup: uninstall of ${installId}: ${show(result)}`).toContain(result.status);
  const read = await call(request, client, 'GET', `${INSTALLS}/${installId}`);
  expect(read.status, `cleanup: install ${installId} is still present: ${show(read)}`).toBe(404);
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

/**
 * What the member pages read besides the data (C10): a record block reads its collection's
 * definition and the field types. A `PORTAL` caller reads nothing it holds no grant for (spec
 * p2/25), so the tenant grants these to the members' profile as well.
 */
export const PAGE_GRANTS: Readonly<Record<string, Crud>> = {
  collections: READ,
  fields: READ,
  'field-types': READ,
};

export interface Caller {
  readonly client: Client;
  readonly userId: string;
  /** The user's address: a fresh `@example.com` one no other case or run uses. */
  readonly email: string;
}

/** A user of `userType` on `profile`, called through an admin-minted PAT. */
export async function userOn(request: APIRequestContext, profile: string, userType: 'PORTAL' | 'INTERNAL', label: string, firstName?: string): Promise<Caller> {
  const email = `acc-p601-${randomBytes(5).toString('hex')}@example.com`;
  const created = await call(
    request,
    admin,
    'POST',
    '/api/users',
    doc('users', { email, userType, status: 'ACTIVE', ...(firstName === undefined ? {} : { firstName }) }, { profileId: to('profiles', profile) }),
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
  return { client: { label, base: admin.base, token: String(resourceOf(minted).attributes.token) }, userId, email };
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

// =============================================================================================
// Slice p6/02 (kn-dev specs/p6/02-alerting-dispatch.md): ingest, matching and dispatch
// =============================================================================================

export const INGEST_PERMISSION = 'KN_ALERTING__INGEST';
/** The ingest route below a tenant's base (spec p6/02 C2). */
export const INGEST_PATH = `/modules/${ALERTING_ID}/observation-batches`;
export const FAN_OUT_TYPE = 'kn-alerting.fan-out';
export const FAN_OUT_JOB = 'kn-alerting-fan-out';
export const SLOT_OPENED = 'kn-alerting.slot-opened';
export const ALERT_TEMPLATE = 'kn_alerting.alert';
/** The source the p6/02 cases' targets use. */
export const SOURCE = 'acc-p602';
/** The final statuses of a job run (spec p3/01). */
const FINAL_JOB_STATUSES = ['SUCCEEDED', 'FAILED', 'SKIPPED', 'TIMED_OUT', 'CANCELLED'];
/** A delivery's final statuses (spec p6/01 C6). */
export const FINAL_DELIVERY = ['sent', 'skipped', 'failed'] as const;

function optionalEnv(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim().replace(/\/+$/, '');
}

/**
 * Tenant A's issuer (`OIDC_ISSUER`, `{issuer base}/<slug>`) and tenant B's (`TENANT_B_ISSUER`), where
 * a connected app's secret is minted and its machine token issued (spec p5/08). `AUTH_BASE_URL`
 * reaches the issuer's origin through another origin, as acceptance/auth reads it.
 */
export const issuerA: string | null = optionalEnv('OIDC_ISSUER');
export const issuerB: string | null = optionalEnv('TENANT_B_ISSUER');

/** Why the p6/02 cases cannot run here, or `null` when they can. */
export function dispatchUnavailable(operator: Client | null): string | null {
  return alertingUnavailable(operator) ?? (issuerA === null ? "needs OIDC_ISSUER: the poller is a connected app (spec p6/02 C4)" : null);
}

/** `url` on `AUTH_BASE_URL`'s origin when it is set and `url` is on `issuer`'s. */
function reach(url: string, issuer: string): string {
  const via = optionalEnv('AUTH_BASE_URL');
  if (via === null || new URL(url).origin !== new URL(issuer).origin) return url;
  const target = new URL(url);
  return `${new URL(via).origin}${target.pathname}${target.search}`;
}

// ---------------------------------------------------------------------------------------------
// Pollers: connected apps with client_credentials (spec p5/08, p6/02 C4)
// ---------------------------------------------------------------------------------------------

export interface Poller {
  /** The `connected-apps` item. */
  readonly app: Resource;
  /** The app's `SERVICE` principal (spec p5/08 C14): a user with no email address. */
  readonly principalId: string;
  /** Calls the API with the app's machine token, on `owner`'s base. */
  readonly client: Client;
}

/**
 * Grants `owner`'s own profile each of `system` it does not hold yet. An admin may give a
 * connected app only what they hold themselves (spec p5/08 C4, `CONSENT_EXCEEDS_CALLER`), and a
 * module's permission is held by no profile until an admin grants it (spec p6/02 C4: the admin
 * holds `KN_ALERTING__INGEST` before creating the poller's app).
 */
async function holdSystem(request: APIRequestContext, owner: Client, system: readonly string[]): Promise<void> {
  if (system.length === 0) return;
  const me = await call(request, owner, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const linkage = resourceOf(me).relationships?.profile?.data;
  const profile = isRecord(linkage) && typeof linkage.id === 'string' ? linkage.id : null;
  expect(profile, `${owner.label} has a profile: ${show(me)}`).not.toBeNull();
  const permissions = await call(request, owner, 'GET', '/api/me/permissions');
  expect(permissions.status, show(permissions)).toBe(200);
  const held = resourceOf(permissions).attributes.systemPermissions;
  const holds = (name: string): boolean => isRecord(held) && held[name] === true;
  for (const permission of system.filter((name) => !holds(name))) {
    const granted = await call(
      request,
      owner,
      'POST',
      '/api/profile-system-permissions',
      doc('profile-system-permissions', { permissionName: permission }, { profileId: to('profiles', profile) }),
    );
    expect(granted.status, `${owner.label} holds ${permission}: ${show(granted)}`).toBe(201);
  }
}

/**
 * Creates a machine app in `owner`'s tenant (`client_credentials`, `scopes: [api]`, `system` as its
 * `permissions.system`), mints its secret on `issuer` and gets a machine token at the issuer's
 * token endpoint with `client_secret_basic`. The token lives `ttlSeconds`: by default an hour,
 * longer than any suite; the expired-token case asks for the shortest the app allows (300 s).
 */
export async function createPoller(
  request: APIRequestContext,
  owner: Client,
  issuer: string,
  system: readonly string[],
  label = 'poller',
  ttlSeconds = 3600,
): Promise<Poller> {
  await holdSystem(request, owner, system);
  const created = await create(request, owner, '/api/connected-apps', 'connected-apps', {
    name: uniqueName('acc-p602').replace(/_/g, '-').toLowerCase(),
    clientType: 'confidential',
    grantTypes: ['client_credentials'],
    scopes: ['api'],
    accessTokenTtlSeconds: ttlSeconds,
    ...(system.length === 0 ? {} : { permissions: { system: [...system] } }),
  });
  expect(created.status, show(created)).toBe(201);
  const app = resourceOf(created);
  const secretUrl = reach(`${issuer}/connected-app-secrets`, issuer);
  const minted = await callUrl(request, owner, 'POST', secretUrl, {
    data: { type: 'connected-app-secrets', attributes: {}, relationships: { connectedApp: { data: { type: 'connected-apps', id: storedId('coa', app.id) } } } },
  });
  expect(minted.status, `mint the app's secret: ${show(minted)}`).toBe(201);
  const value = registerSecret(String(resourceOf(minted).attributes.secret));
  const clientId = String(app.attributes.clientId);
  // A new app reaches the token endpoint once kn-identity's handler has run (spec p5/08 C9).
  const answer = await until(() => machineTokenRequest(request, issuer, clientId, value), (a) => a.status !== 401, 15_000);
  expect(answer.status, `the machine token: ${answer.status} ${typeof answer.json.error === 'string' ? answer.json.error : ''}`).toBe(200);
  const token = registerSecret(String(answer.json.access_token));
  const principal = await until(
    () => call(request, owner, 'GET', `/api/connected-apps/${app.id}`),
    (read) => read.status === 200 && typeof resourceOf(read).attributes.principalId === 'string',
    15_000,
  );
  expect(typeof resourceOf(principal).attributes.principalId, `the app's principal: ${show(principal)}`).toBe('string');
  const principalId = wire('usr', String(resourceOf(principal).attributes.principalId));
  return { app, principalId, client: { label, base: owner.base, token } };
}

/** Deletes a poller's app; any outcome is accepted (cleanup). */
export async function deletePoller(request: APIRequestContext, owner: Client, poller: Poller | null): Promise<void> {
  if (poller !== null) await call(request, owner, 'DELETE', `/api/connected-apps/${poller.app.id}`);
}

interface TokenAnswer {
  readonly status: number;
  readonly json: Record<string, unknown>;
}

async function machineTokenRequest(request: APIRequestContext, issuer: string, clientId: string, secret: string): Promise<TokenAnswer> {
  const found = await request.get(reach(`${issuer}/.well-known/openid-configuration`, issuer), { failOnStatusCode: false });
  expect(found.status(), 'the issuer answers discovery').toBe(200);
  const document: unknown = await found.json();
  const endpoint = isRecord(document) && typeof document.token_endpoint === 'string' ? document.token_endpoint : `${issuer}/oauth2/token`;
  const url = reach(endpoint, issuer);
  const pair = `${encodeURIComponent(clientId)}:${encodeURIComponent(registerSecret(secret))}`;
  const response = await credentialRequest(url, () =>
    request.post(url, {
      form: { grant_type: 'client_credentials' },
      headers: { Accept: 'application/json', Authorization: `Basic ${Buffer.from(pair).toString('base64')}` },
      failOnStatusCode: false,
      maxRedirects: 0,
    }),
  );
  const text = await credentialText(response);
  let json: Record<string, unknown> = {};
  try {
    const parsed: unknown = JSON.parse(text);
    json = isRecord(parsed) ? parsed : {};
  } catch {
    json = {};
  }
  if (typeof json.access_token === 'string') registerSecret(json.access_token);
  return { status: response.status(), json };
}

/** One JSON:API call to an absolute URL (kn-identity's routes on the issuer); asserts nothing. */
async function callUrl(request: APIRequestContext, client: Client, method: 'GET' | 'POST', url: string, body?: unknown): Promise<ApiResult> {
  const headers: Record<string, string> = { Accept: 'application/vnd.api+json' };
  if (client.token !== null) headers.Authorization = `Bearer ${registerSecret(client.token)}`;
  if (body !== undefined) headers['Content-Type'] = 'application/vnd.api+json';
  const response = await credentialRequest(url, () =>
    request.fetch(url, { method, headers, data: body === undefined ? undefined : JSON.stringify(body), failOnStatusCode: false, maxRedirects: 0 }),
  );
  const text = await credentialText(response);
  let parsed: unknown = {};
  try {
    parsed = text.trim() === '' ? {} : JSON.parse(text);
  } catch {
    parsed = { raw: text };
  }
  return { status: response.status(), body: isRecord(parsed) ? parsed : { value: parsed }, headers: response.headers() };
}

// ---------------------------------------------------------------------------------------------
// A module principal token (spec p4/02 C21): a fixture module's, from its `installed` notice
// ---------------------------------------------------------------------------------------------

export interface FixturePrincipal {
  readonly client: Client;
  readonly installId: string;
  readonly versionId: string;
}

/**
 * Installs a package-only test module whose base URL is `space` and which acknowledges every
 * lifecycle notice; returns its principal token (`Kn-Access-Token` of the `installed` notice), whose
 * `client_id` is `kn-module-host` like kn-alerting's own.
 */
export async function fixturePrincipal(request: APIRequestContext, owner: Client, space: FixtureSpace): Promise<FixturePrincipal> {
  space.serve('lifecycle', { status: 200, body: '{}', contentType: 'application/json' });
  const id = fixtureModuleId();
  const packageJson: TreeFile = { path: 'package.json', content: `${JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }, null, 2)}\n` };
  const packageBody = JSON.stringify({ formatVersion: 1, files: [packageJson] });
  space.serve('1.0.0/kn-package.json', { body: packageBody });
  const manifest = {
    protocolVersion: 2,
    id,
    version: '1.0.0',
    name: `Acceptance ${id}`,
    description: 'A test module of the p6/02 cases: its principal token only.',
    tier: 'tenant',
    baseUrl: space.url('').replace(/\/+$/, ''),
    permissions: { system: [], objects: [] },
    package: { path: 'kn-package.json', sha256: sha256Hex(packageBody) },
  };
  const url = space.serve('1.0.0/kn-module.json', { body: `${JSON.stringify(manifest, null, 2)}\n` });
  const versionId = await registerVersion(request, owner, url, VERSIONS);
  const installId = await install(request, owner, versionId);
  const notice = await until(
    async () => space.requests().find((received) => received.method === 'POST' && received.path === `${space.prefix}lifecycle` && received.body.toString('utf8').includes('"installed"')) ?? null,
    (found) => found !== null,
    60_000,
  );
  const token = notice?.headers['kn-access-token'];
  expect(token, 'the installed notice carries Kn-Access-Token').toBeDefined();
  return { client: { label: 'module principal', base: owner.base, token: registerSecret(String(token)) }, installId, versionId };
}

/** Uninstalls a fixture module and deletes its version; any outcome is accepted (cleanup). */
export async function removeFixturePrincipal(request: APIRequestContext, owner: Client, made: FixturePrincipal | null): Promise<void> {
  if (made === null) return;
  await uninstallQuietly(request, owner, made.installId, true);
  await call(request, owner, 'DELETE', `${VERSIONS}/${made.versionId}`);
}

// ---------------------------------------------------------------------------------------------
// Observations and the ingest route (spec p6/02 C2, C3, C5)
// ---------------------------------------------------------------------------------------------

export interface Observation {
  readonly source?: string;
  readonly externalId?: string;
  readonly slotKey?: string;
  readonly status?: string;
  readonly windowStart?: string;
  readonly windowEnd?: string;
  readonly quantity?: number;
  readonly observedAt?: string;
}

/** An observation of `target`'s `slotKey`, `open` and seen now unless `extra` says otherwise. */
export function observation(target: Resource, slotKey: string, extra: Observation = {}): Observation {
  return {
    source: String(target.attributes.source),
    externalId: String(target.attributes.externalId),
    slotKey,
    status: 'open',
    observedAt: new Date().toISOString(),
    ...extra,
  };
}

/** A slot key no other case or run uses. */
export function slotKey(prefix = 'slot'): string {
  return uniqueName(prefix);
}

/** `POST {base}/modules/kn-alerting/observation-batches` as `client`; asserts nothing. */
export function postBatch(request: APIRequestContext, client: Client, observations: readonly unknown[]): Promise<ApiResult> {
  return call(request, client, 'POST', INGEST_PATH, { data: { type: 'observation-batches', attributes: { observations } } });
}

export interface IngestResult {
  readonly outcome: string;
  readonly slot: string | null;
}

/** The `results` of a `201` answer, one per observation. */
export function resultsOf(answer: ApiResult): IngestResult[] {
  expect(answer.status, show(answer)).toBe(201);
  const results = resourceOf(answer).attributes.results;
  expect(Array.isArray(results), show(answer)).toBe(true);
  return (results as unknown[]).filter(isRecord).map((entry) => ({
    outcome: String(entry.outcome),
    slot: typeof entry.slot === 'string' ? entry.slot : null,
  }));
}

/** Posts one batch as the poller; asserts `201` and one result per observation; returns them. */
export async function ingest(request: APIRequestContext, poller: Client, observations: readonly Observation[]): Promise<IngestResult[]> {
  const results = resultsOf(await postBatch(request, poller, observations));
  expect(results.length).toBe(observations.length);
  return results;
}

/** Reports one observation; returns its result. */
export async function observe(request: APIRequestContext, poller: Client, item: Observation): Promise<IngestResult> {
  return (await ingest(request, poller, [item]))[0];
}

/** A target of the p6/02 cases, created by the admin (active unless `extra` says otherwise). */
export function newSourceTarget(request: APIRequestContext, extra: Record<string, unknown> = {}): Promise<Resource> {
  return newTarget(request, { source: SOURCE, ...extra });
}

// ---------------------------------------------------------------------------------------------
// Slots, alerts and deliveries, as the admin reads them
// ---------------------------------------------------------------------------------------------

/** One record as `client` reads it; asserts 200. */
export async function record(request: APIRequestContext, collection: string, id: string, client: Client = admin): Promise<Resource> {
  const read = await call(request, client, 'GET', `/api/${collection}/${id}`);
  expect(read.status, show(read)).toBe(200);
  return resourceOf(read);
}

/** Waits until the slot's opening is matched (`matchedEpisode` = `episode`, spec C8); returns it. */
export async function awaitMatched(request: APIRequestContext, slotId: string, timeoutMs = 45_000): Promise<Resource> {
  const slot = await until(
    () => record(request, SLOTS, slotId),
    (read) => typeof read.attributes.episode === 'string' && read.attributes.matchedEpisode === read.attributes.episode,
    timeoutMs,
  );
  expect(slot.attributes.matchedEpisode, `slot ${slotId} matched: ${JSON.stringify(slot.attributes)}`).toBe(slot.attributes.episode);
  return slot;
}

/** The alerts of `watch`, as the admin lists them. */
export function alertsOf(request: APIRequestContext, watch: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, ALERTS, `filter[watch][eq]=${watch}`);
}

/** The deliveries of `alert`, as the admin lists them. */
export function deliveriesOf(request: APIRequestContext, alert: string, client: Client = admin): Promise<Resource[]> {
  return listed(request, client, DELIVERIES, `filter[alert][eq]=${alert}`);
}

/** Waits until `watch` has at least `count` alerts; returns them. */
export async function awaitAlerts(request: APIRequestContext, watch: string, count = 1, timeoutMs = 45_000): Promise<Resource[]> {
  const found = await until(() => alertsOf(request, watch), (rows) => rows.length >= count, timeoutMs);
  expect(found.length, `alerts of watch ${watch}`).toBeGreaterThanOrEqual(count);
  return found;
}

/** Waits until every delivery of `alert` is final (sent, skipped or failed); returns them. */
export async function awaitFinalDeliveries(request: APIRequestContext, alert: string, timeoutMs = 60_000): Promise<Resource[]> {
  const found = await until(
    () => deliveriesOf(request, alert),
    (rows) => rows.length > 0 && rows.every((row) => (FINAL_DELIVERY as readonly unknown[]).includes(row.attributes.status)),
    timeoutMs,
  );
  expect(found.length, `deliveries of alert ${alert}`).toBeGreaterThan(0);
  for (const row of found) expect(FINAL_DELIVERY as readonly unknown[], JSON.stringify(row.attributes)).toContain(row.attributes.status);
  return found;
}

// ---------------------------------------------------------------------------------------------
// Install settings (spec p4/04 C20, p6/02 C15)
// ---------------------------------------------------------------------------------------------

/** Replaces the install's settings with `settings` and waits until its notices settled; asserts 200. */
export async function putSettings(request: APIRequestContext, installId: string, settings: Record<string, unknown>): Promise<void> {
  const patched = await call(request, admin, 'PATCH', `${INSTALLS}/${installId}`, {
    data: { type: 'tenant-modules', id: installId, attributes: { settings } },
  });
  expect(patched.status, show(patched)).toBe(200);
  await awaitActive(request, admin, installId);
}

// ---------------------------------------------------------------------------------------------
// The fan-out job (spec p6/02 C9; spec p3/01 C8)
// ---------------------------------------------------------------------------------------------

/** The packaged schedule `kn-alerting-fan-out` of `client`'s tenant; asserts it exists. */
export async function fanOutSchedule(request: APIRequestContext, client: Client = admin): Promise<Resource> {
  const found = await call(request, client, 'GET', `/api/scheduled-jobs?filter[name][eq]=${FAN_OUT_JOB}`);
  expect(found.status, show(found)).toBe(200);
  const schedule = resourcesOf(found)[0];
  expect(schedule, 'the packaged fan-out schedule').toBeDefined();
  return schedule;
}

/** Pauses or resumes the packaged schedule (the tenant may, spec p4/04 C16); asserts 200. */
export async function setFanOutActive(request: APIRequestContext, active: boolean, client: Client = admin): Promise<void> {
  const schedule = await fanOutSchedule(request, client);
  const patched = await call(request, client, 'PATCH', `/api/scheduled-jobs/${schedule.id}`, {
    data: { type: 'scheduled-jobs', id: schedule.id, attributes: { active } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

/** Runs the fan-out now (a paused schedule runs too, spec p3/01 C8) and waits until the run is final. */
export async function runFanOut(request: APIRequestContext, client: Client = admin): Promise<Resource> {
  const schedule = await fanOutSchedule(request, client);
  const queued = await until(
    () => create(request, client, '/api/job-runs', 'job-runs', {}, { scheduledJob: { data: { type: 'scheduled-jobs', id: schedule.id } } }),
    // A run another case started may still be going (`overlap: skip`).
    (result) => result.status !== 409,
    150_000,
  );
  expect(queued.status, show(queued)).toBe(201);
  const runId = resourceOf(queued).id;
  const final = await until(
    () => call(request, client, 'GET', `/api/job-runs/${runId}`),
    (result) => result.status === 200 && FINAL_JOB_STATUSES.includes(String(resourceOf(result).attributes.status)),
    150_000,
  );
  expect(final.status, show(final)).toBe(200);
  const run = resourceOf(final);
  expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
  return run;
}

/** A count of a fan-out run's `output` (`matched`, `alerts`, `sent`, `skipped`, `failed`, `retrying`). */
export function outputCount(run: Resource, name: string): number {
  const output = run.attributes.output;
  const value = isRecord(output) ? output[name] : undefined;
  expect(typeof value, `output.${name} of ${JSON.stringify(output)}`).toBe('number');
  return value as number;
}

// ---------------------------------------------------------------------------------------------
// Mail: templates, the email log, suppressions and Mailpit (spec p5/13, p6/02 C12)
// ---------------------------------------------------------------------------------------------

export const MESSAGES = '/api/notify/email-messages';
export const TEMPLATES = '/api/message-templates';
export const SUPPRESSIONS = '/api/email-suppressions';
const MAILPIT_URL = optionalEnv('MAILPIT_URL');
/** Whether `MAILPIT_URL` is set: the cases that read mail skip without it. */
export const MAILPIT_URL_SET = MAILPIT_URL !== null;
export const MAIL_TIMEOUT_MS = Number(optionalEnv('MAIL_TIMEOUT_MS') ?? '60000');

/** The packaged `kn_alerting.alert` template (locale `en`); asserts it exists. */
export async function alertTemplate(request: APIRequestContext): Promise<Resource> {
  const found = await call(request, admin, 'GET', `${TEMPLATES}?filter[key][eq]=${ALERT_TEMPLATE}&filter[locale][eq]=en`);
  expect(found.status, show(found)).toBe(200);
  const row = resourcesOf(found)[0];
  expect(row, 'the packaged kn_alerting.alert template').toBeDefined();
  return row;
}

/** Suppresses `address` (spec p5/13: what a one-click unsubscribe writes); asserts 201; returns the row id. */
export async function suppress(request: APIRequestContext, address: string): Promise<string> {
  const created = await create(request, admin, SUPPRESSIONS, 'email-suppressions', { address, reason: 'UNSUBSCRIBE' });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

export interface Mail {
  readonly id: string;
  readonly subject: string;
  readonly text: string;
  readonly html: string;
  readonly headers: Record<string, string[]>;
}

function mailpit(): string {
  if (MAILPIT_URL === null) throw new Error("MAILPIT_URL is required for the mail cases: the stack's Mailpit API");
  return MAILPIT_URL;
}

async function mailpitJson(request: APIRequestContext, path: string): Promise<Record<string, unknown>> {
  const response = await request.get(`${mailpit()}${path}`, { failOnStatusCode: false });
  expect(response.status(), `Mailpit ${path}`).toBe(200);
  const body: unknown = await response.json();
  return isRecord(body) ? body : {};
}

/** The ids of the mails Mailpit holds for `to`, without the platform's own invitation of the new user. */
export async function mailIdsTo(request: APIRequestContext, to: string): Promise<string[]> {
  const body = await mailpitJson(request, `/api/v1/search?query=${encodeURIComponent(`to:"${to}"`)}`);
  const messages = Array.isArray(body.messages) ? body.messages.filter(isRecord) : [];
  return messages.filter((item) => !String(item.Subject ?? '').startsWith('You have been invited')).map((item) => String(item.ID));
}

/** One mail, with its bodies and headers (header names lower case). */
export async function readMail(request: APIRequestContext, id: string): Promise<Mail> {
  const body = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}`);
  const headersBody = await mailpitJson(request, `/api/v1/message/${encodeURIComponent(id)}/headers`);
  const headers: Record<string, string[]> = {};
  for (const [name, values] of Object.entries(headersBody)) {
    headers[name.toLowerCase()] = Array.isArray(values) ? values.map(String) : [String(values)];
  }
  return { id, subject: String(body.Subject ?? ''), text: String(body.Text ?? ''), html: String(body.HTML ?? ''), headers };
}

/** Waits for exactly one mail to `to` and reads it. */
export async function waitForMail(request: APIRequestContext, to: string): Promise<Mail> {
  const ids = await until(() => mailIdsTo(request, to), (found) => found.length > 0, MAIL_TIMEOUT_MS);
  expect(ids.length, `one mail to ${to}`).toBe(1);
  return readMail(request, ids[0]);
}

// ---------------------------------------------------------------------------------------------
// Tenant flows on the module event (spec p6/02 C13; spec p4/05 C20–C22)
// ---------------------------------------------------------------------------------------------

/** An active flow that starts on `event` and succeeds at once, run as the admin; asserts 201. */
export async function createEventFlow(request: APIRequestContext, event: string): Promise<Resource> {
  const me = await call(request, admin, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  const created = await create(request, admin, '/api/flows', 'flows', {
    name: uniqueName('acc-p602-flow').replace(/_/g, '-'),
    displayName: 'Acceptance p6/02 event flow',
    active: true,
    trigger: { type: 'event', config: { event } },
    runAs: String(resourceOf(me).attributes.email),
    definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } },
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** The runs of `flow` whose event payload (`input`) names `target`. */
export async function flowRunsFor(request: APIRequestContext, flow: string, target: string): Promise<Resource[]> {
  const found = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${flow}&page[size]=100`);
  expect(found.status, show(found)).toBe(200);
  return resourcesOf(found).filter((run) => {
    const input = run.attributes.input;
    return isRecord(input) && isRecord(input.target) && input.target.id === target;
  });
}

// ---------------------------------------------------------------------------------------------
// kn-billing beside the stack (spec p4/12 C25, p4/13 C18), for the entitlement cases (spec C11, C20)
// ---------------------------------------------------------------------------------------------

/** kn-billing's own address (`KN_BILLING_URL`), or `null`: the kn-billing case skips without it. */
export const billingUrl: string | null = optionalEnv('KN_BILLING_URL');

/** Routes `/kn-billing` to kn-billing; returns the manifest URL the platform registers. */
export function proxyBilling(fixture: ModuleFixture): string {
  if (billingUrl === null) throw new Error('kn-billing unavailable');
  const base = fixture.proxy('/kn-billing', billingUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}

/** A default plan (spec p4/13 R2) that sorts first, with `entitlements`; returns its id. */
export async function defaultPlan(request: APIRequestContext, entitlements: Record<string, unknown>): Promise<string> {
  const code = uniqueName('acc-p602-plan').replace(/_/g, '-').toLowerCase();
  const created = await create(request, admin, '/api/kn_billing_plans', 'kn_billing_plans', {
    code,
    name: `Plan ${code}`,
    kind: 'default',
    active: true,
    sortOrder: -2_000_000_000,
    entitlements,
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

/** An entitlement key no other case or run uses (spec p4/13 C4). */
export function channelsKey(): string {
  return `acc-p602-channels-${randomBytes(4).toString('hex')}`;
}

/**
 * Posts an observation of an unregistered target (it writes nothing, spec C3) until the poller's
 * token is admitted: a new app's grants reach the edge after its `ConfigChanged`.
 */
export async function awaitIngestReady(request: APIRequestContext, poller: Client): Promise<void> {
  const probe = { source: SOURCE, externalId: uniqueName('probe'), slotKey: 'probe', status: 'closed', observedAt: new Date().toISOString() };
  const last = await until(() => postBatch(request, poller, [probe]), (answer) => answer.status === 201, 30_000);
  expect(last.status, `the poller is admitted: ${show(last)}`).toBe(201);
}

/** Asserts `status` and an error with `code` whose `source.pointer` starts with `pointer`. */
export function expectErrorUnder(answer: ApiResult, status: number, code: string, pointer: string): void {
  expect(answer.status, show(answer)).toBe(status);
  const errors = Array.isArray(answer.body.errors) ? answer.body.errors.filter(isRecord) : [];
  const match = errors.find((error) => {
    const source = isRecord(error.source) ? error.source : {};
    return error.code === code && typeof source.pointer === 'string' && source.pointer.startsWith(pointer);
  });
  expect(match, `${code} at ${pointer} in ${show(answer)}`).toBeDefined();
}

/**
 * kn-alerting at slice p6/01's version (`KN_ALERTING_PREVIOUS_URL`, optional), running with
 * `KN_MODULE_BASE_URL={MODULE_FIXTURE_ORIGIN}/kn-alerting-previous`: the upgrade case (spec C1)
 * skips without it.
 */
export const previousAlertingUrl: string | null = optionalEnv('KN_ALERTING_PREVIOUS_URL');

/** Routes `/kn-alerting-previous` to the earlier kn-alerting; returns its manifest URL. */
export function proxyPreviousAlerting(fixture: ModuleFixture): string {
  if (previousAlertingUrl === null) throw new Error('the earlier kn-alerting is unavailable');
  const base = fixture.proxy(`${ALERTING_PREFIX}-previous`, previousAlertingUrl);
  return `${base.replace(/\/$/, '')}/.well-known/kn-module.json`;
}
