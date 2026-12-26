/**
 * P5.01 helpers: fixture modules with acting routes, their installs, route calls through the edge
 * and the tokens the module receives (spec kn-dev specs/p5/01-delegated-tokens.md). Not a test
 * file.
 *
 * The module is served from a fixture space of acceptance/modules' module fixture
 * (`../../modules/support/module-fixture.mjs`); its base URL is that space, so a route call reaches
 * `{space}/routes{rest}` (spec p4/06 C14) and the lifecycle notices reach `{space}/lifecycle`
 * (spec p4/03 C22). The publish, fetch, plan and apply shapes are spec p4/01's and p4/03's, as
 * acceptance/modules' helpers write them; this suite keeps its own copy because it must not import
 * a file of another suite that imports `@playwright/test`.
 *
 * Tokens are never printed: every token a case sends or keeps is a run secret, and a check on a
 * header compares booleans.
 */
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { sliceBuilt } from './slices';
import { createHash, randomBytes } from 'node:crypto';
import { request as httpRequest } from 'node:http';
import { request as httpsRequest } from 'node:https';

import { expect, type APIRequestContext } from '@playwright/test';

import { registerSecret } from '../../modules/support/run-secrets';
import {
  sha256Hex,
  type FixtureResponse,
  type FixtureSpace,
  type ModuleFixture,
  type RecordedRequest,
} from '../../modules/support/module-fixture.mjs';

import { call, create, isRecord, relatedId, resourceOf, show, until, type ApiResult, type Client, type Json, type Resource } from './api';

export const VERSIONS = '/api/module-versions';
export const INSTALLS = '/api/tenant-modules';
export const PLANS = '/api/tenant-module-plans';
export const APPLIES = '/api/tenant-module-applies';
export const ROUTES_FILE = 'module-routes.json';
export const PACKAGE_PATH = 'kn-package.json';
export const MANIFEST_PATH = 'kn-module.json';

/** What a grant set holds (spec p4/02 C15a; the same shape for `permissions.delegated`, spec C2). */
export interface Grants {
  readonly system?: readonly string[];
  readonly objects?: readonly { readonly collection: string; readonly actions: readonly ('read' | 'create' | 'edit' | 'delete')[] }[];
  readonly fields?: readonly { readonly collection: string; readonly field: string; readonly visibility: 'READ_ONLY' | 'HIDDEN' }[];
}

/** One entry of `module-routes.json` (spec p4/06 C1, with spec C1's `actsFor`). */
export interface ModuleRoute {
  readonly key: string;
  readonly path: string;
  readonly methods: readonly ('GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE')[];
  readonly auth: 'required' | 'public';
  readonly permission?: string;
  readonly kind?: 'http' | 'sse' | 'ws';
  readonly actsFor?: 'caller';
  /** Kn-dev spec p5/01 C22: the install principal's token beside the delegated token. */
  readonly principal?: true;
}

/** A `required` `GET` route on `path` that acts for its caller, with `API_ACCESS`. */
export function actingRoute(key: string, path: string): ModuleRoute {
  return { key, path, methods: ['GET'], auth: 'required', permission: 'API_ACCESS', actsFor: 'caller' };
}

/** The same route without `actsFor`. */
export function plainRoute(key: string, path: string): ModuleRoute {
  return { key, path, methods: ['GET'], auth: 'required', permission: 'API_ACCESS' };
}

export interface ModuleSpec {
  /** The module id (default: a fresh `acc-…`). */
  readonly id?: string;
  readonly version?: string;
  readonly routes: readonly unknown[];
  /** The principal's own grants (`permissions`, spec p4/02 C15a). */
  readonly grants?: Grants;
  /** The delegated grants (`permissions.delegated`, spec C2); absent leaves the member out. */
  readonly delegated?: Grants;
}

export interface Published {
  readonly id: string;
  readonly url: string;
}

/** A module id no other case or run uses. */
export function moduleId(): string {
  return `acc-${randomBytes(6).toString('hex')}`;
}

function grantsJson(grants: Grants): Json {
  return {
    ...(grants.system === undefined ? {} : { system: [...grants.system] }),
    ...(grants.objects === undefined ? {} : { objects: grants.objects.map((entry) => ({ ...entry, actions: [...entry.actions] })) }),
    ...(grants.fields === undefined ? {} : { fields: grants.fields.map((entry) => ({ ...entry })) }),
  };
}

/** The module's base URL as the platform stores it (spec p4/02 C9). */
export function baseUrlOf(space: FixtureSpace): string {
  return space.url('').replace(/\/+$/, '');
}

/**
 * Serves one module version whose base URL is `space` and whose package holds `module-routes.json`
 * with `spec.routes`; the manifest and package are served from a fresh space of their own.
 */
export function publish(fixture: ModuleFixture, space: FixtureSpace, spec: ModuleSpec): Published {
  const id = spec.id ?? moduleId();
  const files = fixture.space('p501-files');
  const routes = `${JSON.stringify({ formatVersion: 1, routes: spec.routes }, null, 2)}\n`;
  const packageJson = `${JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }, null, 2)}\n`;
  const packageBody = JSON.stringify({
    formatVersion: 1,
    files: [
      { path: 'package.json', content: packageJson },
      { path: ROUTES_FILE, content: routes },
    ],
  });
  files.serve(PACKAGE_PATH, { body: packageBody });
  const permissions: Json = {
    ...grantsJson(spec.grants ?? {}),
    ...(spec.delegated === undefined ? {} : { delegated: grantsJson(spec.delegated) }),
  };
  const manifest: Json = {
    protocolVersion: 2,
    id,
    version: spec.version ?? '1.0.0',
    name: `Acceptance ${id}`,
    description: 'A module version a p5/01 case made.',
    tier: 'tenant',
    baseUrl: baseUrlOf(space),
    package: { path: PACKAGE_PATH, sha256: sha256Hex(packageBody) },
    permissions,
  };
  const url = files.serve(MANIFEST_PATH, { body: `${JSON.stringify(manifest, null, 2)}\n` });
  return { id, url };
}

/** `POST /api/module-versions {url}` (spec p4/01 C16); asserts nothing. */
export function fetchVersion(request: APIRequestContext, client: Client, url: string): Promise<ApiResult> {
  return create(request, client, VERSIONS, 'module-versions', { url });
}

/** Fetches `published` and returns the stored version's id. */
export async function storeVersion(request: APIRequestContext, client: Client, published: Published): Promise<string> {
  const stored = await fetchVersion(request, client, published.url);
  expect(stored.status, show(stored)).toBe(201);
  return resourceOf(stored).id;
}

export interface PlanRequest {
  readonly operation: 'install' | 'upgrade' | 'uninstall';
  readonly versionId?: string;
  readonly installId?: string;
  readonly removeData?: boolean;
}

function planBody(type: string, planned: PlanRequest, extra: Json): unknown {
  const relationships: Json = {};
  if (planned.versionId !== undefined) relationships.moduleVersion = { data: { type: 'module-versions', id: planned.versionId } };
  if (planned.installId !== undefined) relationships.tenantModule = { data: { type: 'tenant-modules', id: planned.installId } };
  const attributes: Json = { operation: planned.operation, ...extra };
  if (planned.removeData !== undefined) attributes.removeData = planned.removeData;
  return { data: { type, attributes, relationships } };
}

/** `POST /api/tenant-module-plans` (spec p4/03 C2); asserts nothing. */
export function planOf(request: APIRequestContext, client: Client, planned: PlanRequest): Promise<ApiResult> {
  return call(request, client, 'POST', PLANS, planBody('tenant-module-plans', planned, {}));
}

/** `POST /api/tenant-module-applies` with the plan's digest (spec p4/03 C3); asserts nothing. */
export function applyOf(request: APIRequestContext, client: Client, planned: PlanRequest, digest: string, allowDestructive = false): Promise<ApiResult> {
  return call(request, client, 'POST', APPLIES, planBody('tenant-module-applies', planned, { planDigest: digest, allowDestructive }));
}

/** A `200` plan's attributes. */
export function planAttributes(result: ApiResult): Json {
  expect(result.status, show(result)).toBe(200);
  return resourceOf(result).attributes;
}

/** A plan's `consent` section. */
export function consentOf(result: ApiResult): Json {
  const consent = planAttributes(result).consent;
  expect(isRecord(consent), show(result)).toBe(true);
  return consent as Json;
}

/** A plan's blockers or warnings (`{code, pointer?, meta?}`). */
export function findingsOf(result: ApiResult, name: 'blockers' | 'warnings'): Json[] {
  const value = planAttributes(result)[name];
  return Array.isArray(value) ? value.filter(isRecord) : [];
}

/** Waits until the install's attributes satisfy `accept` (default 60 s); returns it. */
export async function awaitInstall(
  request: APIRequestContext,
  client: Client,
  id: string,
  accept: (attributes: Json) => boolean,
  timeoutMs = 60_000,
): Promise<Resource> {
  const read = await until(
    () => call(request, client, 'GET', `${INSTALLS}/${id}`),
    (result) => result.status === 200 && accept(resourceOf(result).attributes),
    timeoutMs,
  );
  expect(read.status, show(read)).toBe(200);
  const install = resourceOf(read);
  expect(accept(install.attributes), show(read)).toBe(true);
  return install;
}

function settled(attributes: Json): boolean {
  return attributes.deliveredSequence === attributes.noticeSequence;
}

export interface Install {
  readonly installId: string;
  readonly moduleId: string;
  /** The install's `SERVICE` user (spec p4/02 C14): the token's `act.sub`. */
  readonly principalId: string;
  readonly versionId: string;
  readonly space: FixtureSpace;
}

const ACKNOWLEDGE: FixtureResponse = { status: 200, body: '{}', contentType: 'application/json' };

/** Publishes, fetches, plans and applies `spec` with no blocker; waits until it is active. */
export async function install(
  request: APIRequestContext,
  client: Client,
  fixture: ModuleFixture,
  label: string,
  spec: ModuleSpec,
): Promise<Install> {
  const space = fixture.space(label);
  space.serve('lifecycle', ACKNOWLEDGE);
  const published = publish(fixture, space, spec);
  const versionId = await storeVersion(request, client, published);
  const planned: PlanRequest = { operation: 'install', versionId };
  const plan = await planOf(request, client, planned);
  expect(findingsOf(plan, 'blockers'), show(plan)).toEqual([]);
  const applied = await applyOf(request, client, planned, resourceOf(plan).id);
  expect(applied.status, show(applied)).toBe(201);
  const installId = relatedId(resourceOf(applied), 'tenantModule');
  expect(typeof installId, show(applied)).toBe('string');
  const active = await awaitInstall(request, client, installId as string, (a) => a.status === 'active' && settled(a));
  const principalId = relatedId(active, 'principal');
  expect(principalId, `install ${String(installId)} names no principal`).not.toBeNull();
  return { installId: installId as string, moduleId: published.id, principalId: principalId as string, versionId, space };
}

/** Disables or enables an install and waits until it settles. */
export async function setEnabled(request: APIRequestContext, client: Client, target: Install, enabled: boolean): Promise<void> {
  const changed = await call(request, client, 'PATCH', `${INSTALLS}/${target.installId}`, {
    data: { type: 'tenant-modules', id: target.installId, attributes: { enabled } },
  });
  expect(changed.status, show(changed)).toBe(200);
  await awaitInstall(request, client, target.installId, (a) => a.status === (enabled ? 'active' : 'disabled') && settled(a));
}

/** Uninstalls with its data and deletes the stored version; any outcome is accepted (cleanup). */
export async function uninstall(request: APIRequestContext, client: Client, target: Install | null): Promise<void> {
  if (target === null) return;
  const planned: PlanRequest = { operation: 'uninstall', installId: target.installId, removeData: true };
  const plan = await planOf(request, client, planned);
  if (plan.status === 200) await applyOf(request, client, planned, resourceOf(plan).id, true);
  await call(request, client, 'DELETE', `${VERSIONS}/${target.versionId}`);
}

/** Deletes a stored version; any outcome is accepted (cleanup). */
export async function dropVersion(request: APIRequestContext, client: Client, versionId: string | null): Promise<void> {
  if (versionId !== null) await call(request, client, 'DELETE', `${VERSIONS}/${versionId}`);
}

// ---------------------------------------------------------------------------------------------
// Route calls and the tokens the module receives
// ---------------------------------------------------------------------------------------------

/** The public URL of `rest` below a module's prefix (spec p4/06 C9). */
export function routeUrl(client: Client, id: string, rest: string): string {
  return `${client.base}/modules/${id}${rest}`;
}

/** One `GET` to a module route through the edge with `token` (default the client's); asserts nothing. */
export async function routeGet(
  request: APIRequestContext,
  client: Client,
  id: string,
  rest: string,
  token = client.token,
  accept = 'application/json',
  extra: Readonly<Record<string, string>> = {},
): Promise<number> {
  const headers: Record<string, string> = { ...extra, Accept: accept };
  if (token !== null && token !== '') headers.Authorization = `Bearer ${registerSecret(token)}`;
  const response = await request.fetch(routeUrl(client, id, rest), { method: 'GET', headers, failOnStatusCode: false, maxRedirects: 0 });
  return response.status();
}

/** The route calls `space` received at `routes{rest}`, oldest first. */
export function routeCallsOf(space: FixtureSpace, rest: string): RecordedRequest[] {
  const path = `${space.prefix}routes${rest}`;
  return space.requests().filter((received) => received.path === path);
}

/**
 * Serves `routes{rest}` with `200 {"ok":true}`, calls it through the edge as `client`, and returns
 * the call the module received.
 */
export async function callRoute(request: APIRequestContext, client: Client, target: Install, rest: string): Promise<RecordedRequest> {
  target.space.serve(`routes/${rest.replace(/^\//, '')}`, { status: 200, contentType: 'application/json', body: '{"ok":true}' });
  const before = routeCallsOf(target.space, rest).length;
  const status = await routeGet(request, client, target.moduleId, rest);
  expect(status, `GET ${rest} as ${client.label}`).toBe(200);
  const calls = routeCallsOf(target.space, rest);
  expect(calls.length, `route calls of ${rest}`).toBe(before + 1);
  return calls[calls.length - 1];
}

export interface Jwt {
  readonly header: Json;
  readonly claims: Json;
}

/** The header and claims of a compact JWS, unverified (the edge verifies tokens). */
export function decodeJwt(token: string): Jwt {
  const parts = token.split('.');
  expect(parts.length, 'a compact JWS has three parts').toBe(3);
  const json = (part: string): Json => {
    const parsed: unknown = JSON.parse(Buffer.from(part, 'base64url').toString('utf8'));
    if (!isRecord(parsed)) throw new Error('a JWT part is not a JSON object');
    return parsed;
  };
  return { header: json(parts[0]), claims: json(parts[1]) };
}

/** The assertion of a module call (`Authorization: Bearer …`). */
export function assertionOf(received: RecordedRequest): string {
  const match = /^Bearer ([^\s]+)$/.exec(received.headers.authorization ?? '');
  expect(match, 'the module call carries an assertion').not.toBeNull();
  return (match as RegExpExecArray)[1];
}

/** The `Kn-Access-Token` of a module call, registered as a run secret. */
export function accessTokenOf(received: RecordedRequest): string {
  const token = received.headers['kn-access-token'];
  expect(typeof token, 'the module call carries Kn-Access-Token').toBe('string');
  return registerSecret(token as string);
}

/** The base64url SHA-256 of `value`: the assertion's `ath` (spec p4/02 C8). */
export function athOf(value: string): string {
  return createHash('sha256').update(value, 'utf8').digest('base64url');
}

/** Calls `path` with `token` until it answers `status`, at most `timeoutMs`; returns the last status. */
export async function awaitStatus(
  request: APIRequestContext,
  client: Client,
  path: string,
  status: number,
  timeoutMs = 5_000,
): Promise<number> {
  const last = await until(() => call(request, client, 'GET', path), (result) => result.status === status, timeoutMs);
  return last.status;
}

export interface Scratch {
  readonly id: string;
  readonly name: string;
  /** The id of its `label` field. */
  readonly fieldId: string;
  readonly recordAccessGrant?: string;
}

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  if (!await until(check, (ok) => ok, 60_000)) throw new Error(`timed out: ${description}`);
}

/** A user collection with one `STRING` field `label`, once its record route answers. */
export async function scratchCollection(request: APIRequestContext, client: Client, prefix: string, trackHistory = false, access: RecordAccess = { canRead: true }): Promise<Scratch> {
  const name = `${prefix}_${randomBytes(4).toString('hex')}`;
  const created = await withCollectionPrefix(name, (idPrefix) => create(request, client, '/api/collections', 'collections', { name, displayName: `Acc ${name}`, idPrefix }));
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => call(request, client, method, path, body), settleFixture,
    sliceBuilt('p2/14'), { id, name }, access,
  );
  const field = await create(
    request,
    client,
    '/api/fields',
    'fields',
    { name: 'label', displayName: 'Label', fieldType: 'STRING' },
    { collectionId: { data: { type: 'collections', id } } },
  );
  expect(field.status, show(field)).toBe(201);
  if (trackHistory) {
    const tracked = await call(request, client, 'PATCH', `/api/collections/${id}`, {
      data: { type: 'collections', id, attributes: { trackHistory: true } },
    });
    expect(tracked.status, show(tracked)).toBe(200);
  }
  const ready = await until(() => call(request, client, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name, fieldId: resourceOf(field).id, recordAccessGrant };
}

/** Deletes a scratch collection; any status is accepted (cleanup). */
export async function dropScratch(request: APIRequestContext, client: Client, scratch: Scratch | null): Promise<void> {
  if (scratch === null) return;
  try {
    if (scratch.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
      (method, path, body) => call(request, client, method, path, body), settleFixture, scratch.recordAccessGrant,
    );
  } finally {
    await call(request, client, 'DELETE', `/api/collections/${scratch.id}?confirmDestructive=true`);
  }
}

/** The status of a realtime socket handshake (spec p2/02) with `token`: `101` if it opens. */
export async function realtimeHandshake(base: string, token: string): Promise<number> {
  const url = new URL(`${base}/ws/realtime`);
  const send = url.protocol === 'https:' ? httpsRequest : httpRequest;
  return new Promise((resolve, reject) => {
    const outgoing = send(url, {
      method: 'GET',
      headers: {
        Authorization: `Bearer ${registerSecret(token)}`,
        Connection: 'Upgrade',
        Upgrade: 'websocket',
        'Sec-WebSocket-Version': '13',
        'Sec-WebSocket-Key': randomBytes(16).toString('base64'),
        'Sec-WebSocket-Protocol': 'kn.realtime.v1',
      },
    });
    outgoing.on('upgrade', (response, socket) => {
      socket.destroy();
      resolve(response.statusCode ?? 101);
    });
    outgoing.on('response', (response) => {
      response.resume();
      resolve(response.statusCode ?? 0);
    });
    outgoing.on('error', reject);
    outgoing.end();
  });
}
