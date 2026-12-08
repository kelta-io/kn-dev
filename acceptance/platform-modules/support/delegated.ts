/**
 * A raw delegated token for the p8/06 cases that kn-mcp cannot send (spec p8/06 R5): a DELETE or
 * POST no kn-mcp tool makes, or a read through an install whose delegation grant lacks the
 * read-only permissions. Not a test file.
 *
 * A fixture module (acceptance/modules' module fixture, `../../modules/support/module-fixture.mjs`,
 * framework-free) is installed in tenant A with one acting route (spec p5/01 C1) and the delegated
 * grants a case asks for. A call to that route as a person makes core mint the person's delegated
 * token for the install and send it to the module as `Kn-Access-Token`; the fixture records it, and
 * the case sends it as a bearer token. acceptance/auth's `support/delegation.ts` is the model; this
 * suite keeps its own copy, since a suite never imports another suite's file that imports
 * `@playwright/test`.
 *
 * Environment: `MODULE_FIXTURE_ORIGIN` (default `https://module-fixture:8443`), `MODULE_FIXTURE_PORT`,
 * `MODULE_FIXTURE_BIND`, as the module fixture documents. The stack must trust the fixture's
 * test-only CA and list `module-fixture:8443` in `net.egress.allowed-hosts`, as `../gate/fixtures.sh`
 * does from `KN_PHASE=4`. Every token is registered with the run's secret inventory.
 */
import { randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import {
  sha256Hex,
  startModuleFixture,
  type FixtureSpace,
  type ModuleFixture,
  type RecordedRequest,
} from '../../modules/support/module-fixture.mjs';

import { call, isRecord, resourceOf, show, until, type Client, type Resource } from './api';
import { registerSecret } from './run-secrets';

/** The delegated grant set of `permissions.delegated` (spec p5/01 C2, p8/06 R3). */
export interface DelegatedGrants {
  readonly system?: readonly string[];
  /** Read-only delegated permissions (spec p8/06 R3). */
  readonly readOnlySystem?: readonly string[];
  /** The other modules' `delegatedCallers` routes it may read for a caller (spec p8/05 C9, p8/06 R7). */
  readonly moduleRoutes?: readonly { readonly module: string; readonly routes: readonly string[] }[];
}

export interface FixtureInstall {
  readonly installId: string;
  readonly moduleId: string;
  readonly versionId: string;
  readonly space: FixtureSpace;
}

const ACT = '/act';

let started: ModuleFixture | null = null;

/** The worker's module fixture, started on first use. */
export async function fixture(): Promise<ModuleFixture> {
  if (started === null) started = await startModuleFixture();
  return started;
}

/** Stops the fixture, if it started. */
export async function closeFixture(): Promise<void> {
  if (started !== null) await started.close();
  started = null;
}

function relatedId(resource: Resource, name: string): string | null {
  const data = resource.relationships?.[name]?.data;
  return isRecord(data) && typeof data.id === 'string' ? data.id : null;
}

function relationships(versionId?: string, installId?: string): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  if (versionId !== undefined) out.moduleVersion = { data: { type: 'module-versions', id: versionId } };
  if (installId !== undefined) out.tenantModule = { data: { type: 'tenant-modules', id: installId } };
  return out;
}

/**
 * Publishes, fetches, plans and applies a fixture module with one acting `GET` route (`/act`,
 * `API_ACCESS`) and `delegated`, as `client` (a session); waits until it is active.
 */
export async function installActing(request: APIRequestContext, client: Client, label: string, delegated: DelegatedGrants): Promise<FixtureInstall> {
  const host = await fixture();
  const space = host.space(label);
  space.serve('lifecycle', { status: 200, body: '{}', contentType: 'application/json' });
  const id = `acc-${randomBytes(6).toString('hex')}`;
  const files = host.space(`${label}-files`);
  const routes = JSON.stringify({
    formatVersion: 1,
    routes: [{ key: 'act', path: ACT, methods: ['GET'], auth: 'required', permission: 'API_ACCESS', actsFor: 'caller' }],
  });
  const packageBody = JSON.stringify({
    formatVersion: 1,
    files: [
      { path: 'package.json', content: JSON.stringify({ formatVersion: 1, id, settingNamespaces: [] }) },
      { path: 'module-routes.json', content: routes },
    ],
  });
  files.serve('kn-package.json', { body: packageBody });
  const manifest = {
    protocolVersion: 2,
    id,
    version: '1.0.0',
    name: `Acceptance ${id}`,
    description: 'A module version a p8/06 case made.',
    tier: 'tenant',
    baseUrl: space.url('').replace(/\/+$/, ''),
    package: { path: 'kn-package.json', sha256: sha256Hex(packageBody) },
    permissions: {
      delegated: {
        ...(delegated.system === undefined ? {} : { system: [...delegated.system] }),
        ...(delegated.readOnlySystem === undefined ? {} : { readOnlySystem: [...delegated.readOnlySystem] }),
        ...(delegated.moduleRoutes === undefined
          ? {}
          : { moduleRoutes: delegated.moduleRoutes.map((grant) => ({ module: grant.module, routes: [...grant.routes] })) }),
      },
    },
  };
  const url = files.serve('kn-module.json', { body: JSON.stringify(manifest) });
  const stored = await call(request, client, 'POST', '/api/module-versions', { data: { type: 'module-versions', attributes: { url } } });
  expect(stored.status, show(stored)).toBe(201);
  const versionId = resourceOf(stored).id;
  const plan = await call(request, client, 'POST', '/api/tenant-module-plans', {
    data: { type: 'tenant-module-plans', attributes: { operation: 'install' }, relationships: relationships(versionId) },
  });
  expect(plan.status, show(plan)).toBe(200);
  const applied = await call(request, client, 'POST', '/api/tenant-module-applies', {
    data: {
      type: 'tenant-module-applies',
      attributes: { operation: 'install', planDigest: resourceOf(plan).id, allowDestructive: false },
      relationships: relationships(versionId),
    },
  });
  expect(applied.status, show(applied)).toBe(201);
  const installId = relatedId(resourceOf(applied), 'tenantModule');
  expect(installId, show(applied)).not.toBeNull();
  const active = await until(
    () => call(request, client, 'GET', `/api/tenant-modules/${installId}`),
    (read) => read.status === 200 && resourceOf(read).attributes.status === 'active',
    60_000,
  );
  expect(active.status, show(active)).toBe(200);
  return { installId: installId as string, moduleId: id, versionId, space };
}

/** Uninstalls the fixture module with its data and deletes its version; any outcome is accepted (cleanup). */
export async function uninstall(request: APIRequestContext, client: Client, target: FixtureInstall | null): Promise<void> {
  if (target === null) return;
  const body = (type: string, extra: Record<string, unknown>): unknown => ({
    data: { type, attributes: { operation: 'uninstall', removeData: true, ...extra }, relationships: relationships(undefined, target.installId) },
  });
  const plan = await call(request, client, 'POST', '/api/tenant-module-plans', body('tenant-module-plans', {}));
  if (plan.status === 200) {
    await call(request, client, 'POST', '/api/tenant-module-applies', body('tenant-module-applies', { planDigest: resourceOf(plan).id, allowDestructive: true }));
  }
  await call(request, client, 'DELETE', `/api/module-versions/${target.versionId}`);
}

function routeCalls(space: FixtureSpace): RecordedRequest[] {
  return space.requests().filter((received) => received.path === `${space.prefix}routes${ACT}`);
}

/** Calls the acting route as `caller` and answers a client holding the delegated token the module received. */
export async function delegatedClient(request: APIRequestContext, caller: Client, target: FixtureInstall): Promise<Client> {
  target.space.serve(`routes${ACT}`, { status: 200, contentType: 'application/json', body: '{"ok":true}' });
  const before = routeCalls(target.space).length;
  const headers: Record<string, string> = { Accept: 'application/json' };
  if (caller.token !== null) headers.Authorization = `Bearer ${registerSecret(caller.token)}`;
  const response = await request.fetch(`${caller.base}/modules/${target.moduleId}${ACT}`, {
    method: 'GET',
    headers,
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  expect(response.status(), `GET ${ACT} as ${caller.label}`).toBe(200);
  const calls = routeCalls(target.space);
  expect(calls.length, 'the module received the call').toBe(before + 1);
  const token = calls[calls.length - 1].headers['kn-access-token'];
  expect(typeof token, 'the module call carries Kn-Access-Token').toBe('string');
  return { label: `delegated token of ${caller.label}`, base: caller.base, token: registerSecret(token as string) };
}
