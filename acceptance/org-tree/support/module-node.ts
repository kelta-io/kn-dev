/**
 * P9.14 — a fixture module at the gate tree (kn-dev/specs/p9/14-gate.md R23–R27). Not a test file.
 *
 * One install in tenant A, served from `acceptance/modules/support/module-fixture.mjs` (the stack
 * reaches it as `MODULE_FIXTURE_ORIGIN`, by default `https://module-fixture:8443`). The module:
 *
 *  - subscribes to `gateCol`'s record events at `{space}events/records` (R23), with read on
 *    `gateCol` for its install principal;
 *  - serves `self`, an acting route (`actsFor: caller`, `tree: self`, permission API_ACCESS) whose
 *    call carries the caller's delegated token (`Kn-Access-Token`) and the call assertion's
 *    `caller.nid`/`caller.aid` (R24, R26); its delegated grant is read on user collections;
 *  - serves `closed`, the same route with no `tree` (root-only, R25);
 *  - publishes `<id>.gate-ping` (an `event-types` row of its package) that a flow triggers on (R27).
 *
 * Its own install and delegation helpers, written here: the suite imports no other suite's file
 * that imports playwright (the fixture itself is plain Node). Every token it handles is
 * registered with the run-secret inventory before use.
 */
import { randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { sha256Hex, startModuleFixture, type FixtureSpace, type ModuleFixture, type RecordedRequest } from '../../modules/support/module-fixture.mjs';

import { admin, call, isRecord, resourceOf, sleep, type Client, type Resource } from './org-tree';
import { registerSecret } from './run-secrets';

export const SELF_PATH = '/self';
export const CLOSED_PATH = '/closed';
export const RECORDS_KEY = 'records';
export const PING = 'gate-ping';

export interface GateModule {
  readonly fixture: ModuleFixture;
  readonly space: FixtureSpace;
  readonly moduleId: string;
  readonly installId: string;
  readonly versionId: string;
  /** `<id>.gate-ping`. */
  readonly event: string;
}

function show(result: { status: number; body: unknown }): string {
  return `${result.status} ${JSON.stringify(result.body)}`;
}

async function until<T>(read: () => Promise<T>, accept: (value: T) => boolean, ms = 60_000): Promise<T> {
  const deadline = Date.now() + ms;
  let last = await read();
  while (!accept(last) && Date.now() < deadline) {
    await sleep(250);
    last = await read();
  }
  return last;
}

function relatedOf(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

function relationships(versionId?: string, installId?: string): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (versionId !== undefined) out.moduleVersion = { data: { type: 'module-versions', id: versionId } };
  if (installId !== undefined) out.tenantModule = { data: { type: 'tenant-modules', id: installId } };
  return out;
}

const JSON_OK = { status: 200, contentType: 'application/json', body: '{"ok":true}' };

/** Starts the fixture and installs the gate module for `collection` in tenant A as the root. */
export async function installGateModule(request: APIRequestContext, collection: string): Promise<GateModule> {
  const fixture = await startModuleFixture();
  const space = fixture.space('gate-module');
  const files = fixture.space('gate-module-files');
  space.serve('lifecycle', JSON_OK);
  space.serve(`events/${RECORDS_KEY}`, JSON_OK);
  space.serve(`routes${SELF_PATH}`, JSON_OK);
  space.serve(`routes${CLOSED_PATH}`, JSON_OK);
  const id = `acc-g14-${randomBytes(5).toString('hex')}`;
  const event = `${id}.${PING}`;
  const routes = {
    formatVersion: 1,
    routes: [
      { key: 'self', path: SELF_PATH, methods: ['GET'], auth: 'required', permission: 'API_ACCESS', actsFor: 'caller', tree: 'self' },
      { key: 'closed', path: CLOSED_PATH, methods: ['GET'], auth: 'required', permission: 'API_ACCESS' },
    ],
  };
  const eventTypes = {
    collection: 'event-types',
    records: [
      {
        name: event,
        displayName: 'Gate ping',
        description: 'The event the p9/14 gate publishes at a node.',
        category: id,
        owner: `module:${id}`,
        producers: [`module:${id}`],
        scope: 'tenant',
        stream: 'KELTA_EVENTS',
        subject: `kelta.event.<tenantId>.${event}`,
        audit: false,
        triggerable: true,
        inputSchema: { type: 'object', required: ['order'], properties: { order: { type: 'string' } }, additionalProperties: false },
      },
    ],
  };
  const packageBody = JSON.stringify({
    formatVersion: 1,
    files: [
      { path: 'package.json', content: JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }) },
      { path: 'module-routes.json', content: JSON.stringify(routes) },
      { path: 'records/event-types.json', content: JSON.stringify(eventTypes) },
    ],
  });
  files.serve('kn-package.json', { body: packageBody });
  const manifest = {
    protocolVersion: 2,
    id,
    version: '1.0.0',
    name: `Acceptance ${id}`,
    description: 'The p9/14 gate module.',
    tier: 'tenant',
    baseUrl: space.url('').replace(/\/+$/, ''),
    package: { path: 'kn-package.json', sha256: sha256Hex(packageBody) },
    permissions: {
      objects: [{ collection, actions: ['read'] }],
      delegated: { userCollections: { actions: ['read'] } },
    },
    subscriptions: [{ key: RECORDS_KEY, eventTypes: ['record.created', 'record.updated'], collections: [collection] }],
  };
  const url = files.serve('kn-module.json', { body: JSON.stringify(manifest) });
  try {
    const stored = await call(request, admin, 'POST', '/api/module-versions', { data: { type: 'module-versions', attributes: { url } } });
    expect(stored.status, show(stored)).toBe(201);
    const versionId = resourceOf(stored).id;
    const plan = await call(request, admin, 'POST', '/api/tenant-module-plans', {
      data: { type: 'tenant-module-plans', attributes: { operation: 'install' }, relationships: relationships(versionId) },
    });
    expect(plan.status, show(plan)).toBe(200);
    const applied = await call(request, admin, 'POST', '/api/tenant-module-applies', {
      data: {
        type: 'tenant-module-applies',
        attributes: { operation: 'install', planDigest: resourceOf(plan).id, allowDestructive: false },
        relationships: relationships(versionId),
      },
    });
    expect(applied.status, show(applied)).toBe(201);
    const installId = relatedOf(resourceOf(applied), 'tenantModule');
    expect(installId, show(applied)).not.toBeNull();
    const active = await until(
      () => call(request, admin, 'GET', `/api/tenant-modules/${installId}`),
      (read) => read.status === 200 && resourceOf(read).attributes.status === 'active',
    );
    expect(active.status === 200 && resourceOf(active).attributes.status, show(active)).toBe('active');
    return { fixture, space, moduleId: id, installId: installId as string, versionId, event };
  } catch (error) {
    await fixture.close();
    throw error;
  }
}

/** Uninstalls the module and stops the fixture. */
export async function removeGateModule(request: APIRequestContext, module: GateModule | undefined): Promise<void> {
  if (module === undefined) return;
  try {
    const body = (type: string, extra: Record<string, unknown>): unknown => ({
      data: { type, attributes: { operation: 'uninstall', removeData: true, ...extra }, relationships: relationships(undefined, module.installId) },
    });
    const plan = await call(request, admin, 'POST', '/api/tenant-module-plans', body('tenant-module-plans', {}));
    if (plan.status === 200) {
      await call(request, admin, 'POST', '/api/tenant-module-applies', body('tenant-module-applies', { planDigest: resourceOf(plan).id, allowDestructive: true }));
    }
    await call(request, admin, 'DELETE', `/api/module-versions/${module.versionId}`);
  } finally {
    await module.fixture.close();
  }
}

/** The requests the module received at `routes<path>`. */
export function routeCalls(module: GateModule, path: string): RecordedRequest[] {
  return module.space.requests().filter((received) => received.path === `${module.space.prefix}routes${path}`);
}

/** The record deliveries the module received, oldest first. */
export function deliveries(module: GateModule): RecordedRequest[] {
  return module.space.requests().filter((received) => received.method === 'POST' && received.path === `${module.space.prefix}events/${RECORDS_KEY}`);
}

/** A recorded request's JSON body, or `{}`. */
export function bodyOf(received: RecordedRequest): Record<string, unknown> {
  try {
    const parsed: unknown = JSON.parse(received.body.toString('utf8'));
    return isRecord(parsed) ? parsed : {};
  } catch {
    return {};
  }
}

/** The claims of the call assertion (`Authorization: Bearer <jws>`) a module call carried. */
export function assertionClaims(received: RecordedRequest): Record<string, unknown> {
  const match = /^Bearer ([^\s]+)$/.exec(received.headers.authorization ?? '');
  expect(match, 'the module call carries an assertion').not.toBeNull();
  const parts = (match as RegExpExecArray)[1].split('.');
  expect(parts.length, 'a compact JWS').toBe(3);
  const parsed: unknown = JSON.parse(Buffer.from(parts[1], 'base64url').toString('utf8'));
  return isRecord(parsed) ? parsed : {};
}

/** `GET /modules/<id><path>` as `caller`: the status. */
export async function callRoute(request: APIRequestContext, module: GateModule, caller: Client, path: string): Promise<number> {
  const response = await request.fetch(`${caller.base}/modules/${module.moduleId}${path}`, {
    method: 'GET',
    headers: { Accept: 'application/json', Authorization: `Bearer ${caller.token}` },
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  await response.body();
  return response.status();
}

/** Calls `self` as `caller`; returns the recorded call and the delegated token it carried. */
export async function selfCall(request: APIRequestContext, module: GateModule, caller: Client): Promise<{ received: RecordedRequest; delegated: Client }> {
  const before = routeCalls(module, SELF_PATH).length;
  expect(await callRoute(request, module, caller, SELF_PATH), `GET ${SELF_PATH} as ${caller.label}`).toBe(200);
  const calls = routeCalls(module, SELF_PATH);
  expect(calls.length, 'the module received the call').toBe(before + 1);
  const received = calls[calls.length - 1];
  const token = received.headers['kn-access-token'];
  expect(typeof token, 'the call carries Kn-Access-Token').toBe('string');
  return { received, delegated: { label: `delegated token of ${caller.label}`, base: caller.base, token: registerSecret(token as string) } };
}

/** The install principal's client, from the token a lifecycle notice or delivery carried. */
export async function principalOf(module: GateModule): Promise<Client> {
  const found = await until(
    async () => module.space.requests().find((received) => typeof received.headers['kn-access-token'] === 'string' && !received.path.includes('/routes/')),
    (value) => value !== undefined,
    30_000,
  );
  expect(found, 'a notice or delivery carried the principal token').toBeDefined();
  return { label: 'install principal', base: admin.base, token: registerSecret(found!.headers['kn-access-token'] as string) };
}

/** Publishes the module's event at `node` as the install principal; returns the event id. */
export async function publishAt(request: APIRequestContext, module: GateModule, principal: Client, node: string): Promise<string> {
  const published = await call(request, principal, 'POST', '/api/module-events', {
    data: {
      type: 'module-events',
      attributes: { eventType: module.event, payload: { order: `g14-${randomBytes(3).toString('hex')}` } },
      relationships: { orgNode: { data: { type: 'org-nodes', id: node } } },
    },
  });
  expect([200, 201, 202], show(published)).toContain(published.status);
  return isRecord(published.body.data) ? String(published.body.data.id) : '';
}
