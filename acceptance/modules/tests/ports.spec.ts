/**
 * P4.07 ports between modules, and kn-notify on module v2 (kn-dev specs/p4/07-ports-notify.md §6).
 *
 * Kelta Next only. Every port case installs fixture modules by URL, so it also needs slices
 * p4/01–04. A provider serves `ports/<port>/<op>` in its install's space; a requirer calls
 * `POST /api/port-calls` as its principal (the token of its `installed` notice), and the case checks
 * what the provider received: each call signed (support/module-call.ts, M1–M12). The kn-notify
 * cases read kn-notify's email log and make their own templates.
 *
 * Status (2026-11-13): slice p4/07 is built (kn-core v0.55.0, kn-notify v2.0.0, kn-identity v0.8.0);
 * all 25 passed on a local all-in-one Phase 4 test stack. The isolation case needs `TENANT_B_*`.
 *
 * Tokens are never printed: a principal token is used only as a client's bearer.
 */
import { storedId } from '../../support/wire';
import type { APIRequestContext } from '@playwright/test';
import { readFileSync } from 'node:fs';

import { admin, call, errorsOf, expectError, isRecord, resourceOf, resourcesOf, show, tenantB, type Client } from '../support/api';
import {
  ACKNOWLEDGE,
  awaitInstall,
  baseUrlOf,
  blockersOf,
  dropVersionQuietly,
  installVersion,
  noticesSettled,
  planOf,
  relatedId,
  section,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  type Finding,
  type FixtureInstall,
} from '../support/installs';
import { recordsFile, runTask } from '../support/invocation';
import { moduleIssuer, principalTokenOf, readJwks, verifyCall } from '../support/module-call';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from '../support/module-fixture.mjs';
import { fetchVersion, metaOf, moduleId, versionsOf } from '../support/modules';
import {
  MODULE_MAIL_CAP,
  NOTIFY_SEND,
  bodyOf,
  callPort,
  createTemplate,
  deleteTemplate,
  deleteTenantSetting,
  freshKey,
  freshRecipient,
  installPorts,
  message,
  messages,
  moduleMailInLastHour,
  outcomeOf,
  portCallsOf,
  portOf,
  principalFor,
  publishPorts,
  sendInput,
  servePort,
  writeTenantSetting,
  type PortModule,
} from '../support/ports';
import { principalClient } from '../support/principals';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** M1–M12 on one call the fixture received; returns its claims. */
async function claimsOf(request: APIRequestContext, fixture: ModuleFixture, space: FixtureSpace, received: RecordedRequest): Promise<Record<string, unknown>> {
  const jwks = await readJwks(request);
  expect(jwks.status).toBe(200);
  const verdict = verifyCall(received, {
    issuer: moduleIssuer(),
    audience: baseUrlOf(space),
    origin: fixture.origin,
    keys: jwks.keys,
    now: Math.floor(received.at / 1000),
  });
  expect(verdict.ok, `${received.method} ${received.path}: ${JSON.stringify(verdict)}`).toBe(true);
  return verdict.ok ? verdict.claims : {};
}

function expectFinding(found: readonly Finding[], code: string, where: Partial<Finding> = {}): void {
  const match = found.find(
    (finding) =>
      finding.code === code &&
      (where.pointer === undefined || finding.pointer === where.pointer) &&
      (where.meta === undefined || Object.entries(where.meta).every(([key, value]) => finding.meta?.[key] === value)),
  );
  expect(match, `${code} ${JSON.stringify(where)} in ${JSON.stringify(found)}`).toBeDefined();
}

/** A provider of one port `<id>.lookup` with the operation `find`, served from a fresh space. */
async function provider(
  request: APIRequestContext,
  fixture: ModuleFixture,
  more: Partial<PortModule> = {},
): Promise<{ install: FixtureInstall; port: string }> {
  const id = more.id ?? moduleId();
  const port = portOf(id);
  const install = await installPorts(request, admin, fixture, {
    space: fixture.space('provider'),
    id,
    provides: [{ port, version: 1, description: 'Looks up a customer.', operations: [{ op: 'find', timeoutMs: 3000 }] }],
    ...more,
  });
  return { install, port };
}

/** A requirer of `port` and its principal. */
async function requirer(
  request: APIRequestContext,
  fixture: ModuleFixture,
  port: string,
  more: Partial<PortModule> = {},
): Promise<{ install: FixtureInstall; principal: Client }> {
  const space = fixture.space('requirer');
  const install = await installPorts(request, admin, fixture, { space, requires: [{ port, version: 1 }], ...more });
  return { install, principal: await principalFor(admin, space) };
}

/** Stores `declared` and plans its install; the caller drops `versionId`. */
async function planned(request: APIRequestContext, fixture: ModuleFixture, declared: PortModule) {
  const versionId = await storeVersion(request, admin, publishPorts(fixture, declared));
  return { versionId, plan: await planOf(request, admin, { operation: 'install', versionId }) };
}

/** The fetch's `INVALID_MANIFEST` error at `pointer` with `constraint`. */
function expectManifestError(result: { status: number; body: Record<string, unknown> }, pointer: string, constraint: string): void {
  expect(result.status, JSON.stringify(result.body)).toBe(422);
  const errors = (Array.isArray(result.body.errors) ? result.body.errors : []) as { code?: string; meta?: Record<string, unknown> }[];
  const match = errors.find((e) => e.code === 'INVALID_MANIFEST' && metaOf(e).pointer === pointer);
  expect(match, `INVALID_MANIFEST at ${pointer} in ${JSON.stringify(result.body)}`).toBeDefined();
  expect(metaOf(match ?? {}).constraint).toBe(constraint);
}

/** Tenant A's own user id. */
async function ownId(request: APIRequestContext): Promise<string> {
  const me = await call(request, admin, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

/** The distribution's kn-notify version as tenant A reads it, with its manifest. */
async function notifyVersion(request: APIRequestContext): Promise<Record<string, unknown>> {
  const listed = (await versionsOf(request, admin, 'kn-notify')).filter((version) => version.attributes.withdrawn === false);
  expect(listed, 'one non-withdrawn kn-notify version').toHaveLength(1);
  const read = await call(request, admin, 'GET', `/api/module-versions/${listed[0].id}`);
  expect(read.status, show(read)).toBe(200);
  return resourceOf(read).attributes;
}

test.describe('P4.07 ports in the manifest and the plan', forSlice('p4/07'), () => {
  test("a port outside the module's namespace is refused at fetch", async ({ request, moduleFixture }) => {
    // C1
    const space = moduleFixture.space('namespace');
    const published = publishPorts(moduleFixture, {
      space,
      provides: [{ port: 'acc-someone-else.lookup', version: 1, operations: [{ op: 'find' }] }],
    });
    expectManifestError(await fetchVersion(request, admin, published.url), '/provides/0/port', 'portNamespace');
    const distribution = publishPorts(moduleFixture, {
      space: moduleFixture.space('namespace-kn'),
      provides: [{ port: NOTIFY_SEND, version: 1, operations: [{ op: 'send' }] }],
    });
    expectManifestError(await fetchVersion(request, admin, distribution.url), '/provides/0/port', 'portNamespace');
  });

  test('a module that requires a port it provides is refused at fetch', async ({ request, moduleFixture }) => {
    // C1
    const id = moduleId();
    const published = publishPorts(moduleFixture, {
      space: moduleFixture.space('self'),
      id,
      provides: [{ port: portOf(id), version: 1, operations: [{ op: 'find' }] }],
      requires: [{ port: portOf(id), version: 1 }],
    });
    expectManifestError(await fetchVersion(request, admin, published.url), '/requires/0/port', 'portSelf');
  });

  test("a provider's plan lists its ports, and it installs", async ({ request, moduleFixture }) => {
    // C2
    const id = moduleId();
    const declared: PortModule = {
      space: moduleFixture.space('listed'),
      id,
      provides: [{ port: portOf(id), version: 2, operations: [{ op: 'find' }, { op: 'list' }] }],
    };
    const { versionId, plan } = await planned(request, moduleFixture, declared);
    let install: FixtureInstall | null = null;
    try {
      expect(blockersOf(plan), show(plan)).toEqual([]);
      expect(section(plan, 'consent').capabilities).toEqual(
        expect.arrayContaining([expect.objectContaining({ kind: 'port', port: portOf(id), version: 2, operations: ['find', 'list'] })]),
      );
      declared.space.serve('lifecycle', ACKNOWLEDGE);
      const installId = await installVersion(request, admin, versionId);
      const active = await awaitInstall(request, admin, installId, (a) => a.status === 'active' && noticesSettled(a));
      install = { installId, moduleId: id, principalId: relatedId(active, 'principal') ?? '', space: declared.space, versionId };
    } finally {
      await uninstallModule(request, admin, install);
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a required port is met by an active provider at the version or later', async ({ request, moduleFixture }) => {
    // C3
    const { install, port } = await provider(request, moduleFixture);
    const met = await planned(request, moduleFixture, { space: moduleFixture.space('met'), requires: [{ port, version: 1 }] });
    const unmet = await planned(request, moduleFixture, { space: moduleFixture.space('unmet'), requires: [{ port, version: 2 }] });
    try {
      expect(blockersOf(met.plan), show(met.plan)).toEqual([]);
      const consented = section(met.plan, 'consent').requires;
      expect(consented).toEqual([expect.objectContaining({ port, version: 1, optional: false, provider: install.moduleId, description: 'Looks up a customer.' })]);
      expectFinding(blockersOf(unmet.plan), 'PORT_UNAVAILABLE', { pointer: '/requires/0' });
    } finally {
      await dropVersionQuietly(request, admin, met.versionId);
      await dropVersionQuietly(request, admin, unmet.versionId);
      await uninstallModule(request, admin, install);
    }
  });

  test("kn-notify.send is met by the distribution's kn-notify", async ({ request, moduleFixture }) => {
    // C3, C19
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('needs-notify'),
      requires: [{ port: NOTIFY_SEND, version: 1 }],
    });
    try {
      expect(blockersOf(plan), show(plan)).toEqual([]);
      expect(section(plan, 'consent').requires).toEqual([expect.objectContaining({ port: NOTIFY_SEND, version: 1, provider: 'kn-notify' })]);
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a provider that an enabled install requires cannot be uninstalled', async ({ request, moduleFixture }) => {
    // C5
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: dependant } = await requirer(request, moduleFixture, port);
    try {
      const plan = await planOf(request, admin, { operation: 'uninstall', installId: provided.installId });
      expectFinding(blockersOf(plan), 'MODULE_PORT_IN_USE');
      const found = blockersOf(plan).find((finding) => finding.code === 'MODULE_PORT_IN_USE');
      const dependants = Array.isArray(found?.meta?.dependants) ? found.meta.dependants : [];
      expect(dependants).toEqual([expect.objectContaining({ tenantModule: dependant.installId, moduleId: dependant.moduleId, port, version: 1 })]);
    } finally {
      await uninstallModule(request, admin, dependant);
      await uninstallModule(request, admin, provided);
    }
  });

  test('an upgrade that drops a port an install requires, or lowers its version, is refused', async ({ request, moduleFixture }) => {
    // C5
    const id = moduleId();
    const port = portOf(id);
    const provided = await installPorts(request, admin, moduleFixture, {
      space: moduleFixture.space('provider'),
      id,
      provides: [{ port, version: 2, operations: [{ op: 'find' }] }],
    });
    const { install: dependant } = await requirer(request, moduleFixture, port, { requires: [{ port, version: 2 }] });
    const dropped = await storeVersion(request, admin, publishPorts(moduleFixture, { space: provided.space, id, version: '2.0.0', provides: [] }));
    const lowered = await storeVersion(
      request,
      admin,
      publishPorts(moduleFixture, { space: provided.space, id, version: '2.1.0', provides: [{ port, version: 1, operations: [{ op: 'find' }] }] }),
    );
    try {
      for (const versionId of [dropped, lowered]) {
        const plan = await planOf(request, admin, { operation: 'upgrade', installId: provided.installId, versionId });
        const found = blockersOf(plan).find((finding) => finding.code === 'MODULE_PORT_IN_USE');
        expect(found, show(plan)).toBeDefined();
        const dependants = Array.isArray(found?.meta?.dependants) ? found.meta.dependants : [];
        expect(dependants).toEqual([expect.objectContaining({ tenantModule: dependant.installId, moduleId: dependant.moduleId, port, version: 2 })]);
      }
    } finally {
      await uninstallModule(request, admin, dependant);
      await uninstallModule(request, admin, provided);
      await dropVersionQuietly(request, admin, dropped);
      await dropVersionQuietly(request, admin, lowered);
    }
  });

  test("a packaged template outside the module's namespace blocks the plan", async ({ request, moduleFixture }) => {
    // C29
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('template'),
      requires: [{ port: NOTIFY_SEND, version: 1 }],
      packageFiles: [
        recordsFile('message-templates', [
          {
            key: 'someone_else.welcome',
            locale: 'en',
            name: 'Welcome',
            subject: 'Welcome',
            html: '<p>Welcome</p>',
            variables: { type: 'object', properties: {} },
          },
        ]),
      ],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_TEMPLATE_KEY_NOT_OWN', { meta: { file: 'records/message-templates.json', key: 'someone_else.welcome' } });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });
});

test.describe('P4.07 the broker', forSlice('p4/07'), () => {
  test("a module calls another module's port through core, signed, with its own token", async ({ request, moduleFixture }) => {
    // R1, R2, C6–C8, C11, C12
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { output: { customerId: 'C-9' } });
      const answered = outcomeOf(await callPort(request, principal, { port, op: 'find', input: { email: 'ada@example.com' } }));
      expect(answered).toMatchObject({ port, op: 'find', version: 1, provider: provided.moduleId, outcome: 'output', output: { customerId: 'C-9' }, error: null });
      expect(typeof answered.durationMs).toBe('number');

      const calls = portCallsOf(provided.space, port, 'find');
      expect(calls).toHaveLength(1);
      const claims = await claimsOf(request, moduleFixture, provided.space, calls[0]);
      expect(claims.sub, "the provider's install").toBe(storedId('tmo', provided.installId));
      // `aid` and `nid`: the assignment and the node the call acts at (kn-dev spec p9/06 R47).
      expect(claims.caller).toEqual({
        sub: storedId('usr', caller.principalId),
        user_type: 'SERVICE',
        source: 'port',
        aid: expect.any(String),
        nid: expect.any(String),
      });
      const body = bodyOf(calls[0]);
      expect(body).toMatchObject({
        port,
        version: 1,
        op: 'find',
        input: { email: 'ada@example.com' },
        caller: { module: caller.moduleId, tier: 'tenant', tenantModule: storedId('tmo', caller.installId) },
      });
      expect(calls[0].headers['idempotency-key']).toBe(body.callId);
      expect(body.tenantId, 'the tenant is in the assertion').toBeUndefined();

      const token = principalTokenOf(calls[0]);
      expect(token, 'the provider gets a principal token').not.toBeNull();
      const me = await call(request, principalClient(admin.base, token as string), 'GET', '/api/me');
      expect(me.status, show(me)).toBe(200);
      expect(resourceOf(me).id, "the token is the provider's own, never the caller's").toBe(provided.principalId);
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test("a provider's named error is the call's error outcome", async ({ request, moduleFixture }) => {
    // R3, C12
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { error: { name: 'Crm.NotFound', cause: 'no such customer' } });
      const answered = outcomeOf(await callPort(request, principal, { port, op: 'find', input: {} }));
      expect(answered).toMatchObject({ outcome: 'error', output: null, error: { name: 'Crm.NotFound', cause: 'no such customer' } });
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test('a port the caller did not require is 403 PORT_NOT_DECLARED', async ({ request, moduleFixture }) => {
    // C8
    const { install: provided, port } = await provider(request, moduleFixture);
    const space = moduleFixture.space('undeclared');
    const caller = await installPorts(request, admin, moduleFixture, { space });
    try {
      servePort(provided.space, port, 'find', { output: {} });
      const principal = await principalFor(admin, space);
      const refused = await callPort(request, principal, { port, op: 'find', input: {} });
      const error = expectError(refused, 403, 'PORT_NOT_DECLARED');
      expect(metaOf(error).port).toBe(port);
      expect(portCallsOf(provided.space, port, 'find'), 'the provider is not called').toEqual([]);
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test("a user's token cannot call a port", async ({ request, moduleFixture }) => {
    // C8
    const { install: provided, port } = await provider(request, moduleFixture);
    try {
      servePort(provided.space, port, 'find', { output: {} });
      expectError(await callPort(request, admin, { port, op: 'find', input: {} }), 403, 'FORBIDDEN');
      expect(portCallsOf(provided.space, port, 'find')).toEqual([]);
    } finally {
      await uninstallModule(request, admin, provided);
    }
  });

  test('a malformed port call is 400 at its pointer', async ({ request, moduleFixture }) => {
    // C8
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      const notObject = await callPort(request, principal, { port, op: 'find', input: ['not', 'an', 'object'] });
      expect(notObject.status, show(notObject)).toBe(400);
      expect(errorsOf(notObject).some((error) => error.source?.pointer === '/data/attributes/input')).toBe(true);
      const badKey = await callPort(request, principal, { port, op: 'find', input: {}, idempotencyKey: 'has spaces' });
      expect(badKey.status, show(badKey)).toBe(400);
      expect(errorsOf(badKey).some((error) => error.source?.pointer === '/data/attributes/idempotencyKey')).toBe(true);
      expect(portCallsOf(provided.space, port, 'find')).toEqual([]);
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test('an operation the provider does not offer is 422 PORT_OPERATION_UNKNOWN', async ({ request, moduleFixture }) => {
    // C10
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      const error = expectError(await callPort(request, principal, { port, op: 'delete', input: {} }), 422, 'PORT_OPERATION_UNKNOWN');
      expect(metaOf(error).op).toBe('delete');
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test('a disabled provider is PORT_PROVIDER_UNAVAILABLE and is not called', async ({ request, moduleFixture }) => {
    // R1, R3, C5, C10
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { output: {} });
      await setInstallEnabled(request, admin, provided, false);
      const error = expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 503, 'PORT_PROVIDER_UNAVAILABLE');
      expect(metaOf(error).reason).toBe('not-active');
      expect(portCallsOf(provided.space, port, 'find')).toEqual([]);

      await setInstallEnabled(request, admin, provided, true);
      expect(outcomeOf(await callPort(request, principal, { port, op: 'find', input: {} })).outcome).toBe('output');
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test('a slow provider is 504 PORT_TIMEOUT', async ({ request, moduleFixture }) => {
    // C12: the operation's timeoutMs is 3000
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { output: {} }, 200, 6000);
      const started = Date.now();
      expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 504, 'PORT_TIMEOUT');
      expect(Date.now() - started, 'answered at the deadline, not after the module').toBeLessThan(5800);
      const call_ = portCallsOf(provided.space, port, 'find')[0];
      expect(bodyOf(call_).timeoutMs).toBe(3000);
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test("a provider's 503 is PORT_PROVIDER_UNAVAILABLE and a malformed answer is 502 PORT_ANSWER_INVALID", async ({ request, moduleFixture }) => {
    // C12
    const { install: provided, port } = await provider(request, moduleFixture);
    const { install: caller, principal } = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { errors: [{ status: '503' }] }, 503);
      const unavailable = expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 503, 'PORT_PROVIDER_UNAVAILABLE');
      expect(metaOf(unavailable).reason).toBe('unreachable');

      servePort(provided.space, port, 'find', { output: {}, error: { name: 'Crm.Both' } });
      expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 502, 'PORT_ANSWER_INVALID');
      servePort(provided.space, port, 'find', { error: { name: 'Module.Unavailable' } });
      expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 502, 'PORT_ANSWER_INVALID');
      servePort(provided.space, port, 'find', { output: {} }, 400);
      const status = expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 502, 'PORT_ANSWER_INVALID');
      expect(metaOf(status).status).toBe(400);
    } finally {
      await uninstallModule(request, admin, caller);
      await uninstallModule(request, admin, provided);
    }
  });

  test('an idempotency key reaches the provider as one key per caller', async ({ request, moduleFixture }) => {
    // C11
    const { install: provided, port } = await provider(request, moduleFixture);
    const first = await requirer(request, moduleFixture, port);
    const second = await requirer(request, moduleFixture, port);
    try {
      servePort(provided.space, port, 'find', { output: {} });
      const asked = { port, op: 'find', input: {}, idempotencyKey: 'order-17' };
      const a1 = outcomeOf(await callPort(request, first.principal, asked));
      const a2 = outcomeOf(await callPort(request, first.principal, asked));
      const b1 = outcomeOf(await callPort(request, second.principal, asked));
      const keyed = outcomeOf(await callPort(request, first.principal, { port, op: 'find', input: {} }));
      expect(a1.outcome).toBe('output');
      const keys = portCallsOf(provided.space, port, 'find').map((received) => received.headers['idempotency-key']);
      expect(keys).toHaveLength(4);
      expect(keys[0], "one caller's repeated key is one key").toBe(keys[1]);
      expect(keys[2], "another caller's equal key is another").not.toBe(keys[0]);
      expect(keys[3], 'no key: a fresh one').not.toBe(keys[0]);
      expect([a2.outcome, b1.outcome, keyed.outcome]).toEqual(['output', 'output', 'output']);
    } finally {
      await uninstallModule(request, admin, first.install);
      await uninstallModule(request, admin, second.install);
      await uninstallModule(request, admin, provided);
    }
  });

  test("another tenant's provider is never called", async ({ request, moduleFixture }) => {
    // C10
    test.skip(tenantB === null, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const other = tenantB as Client;
    const { install: provided, port } = await provider(request, moduleFixture);
    const space = moduleFixture.space('tenant-b');
    let installB: FixtureInstall | null = null;
    try {
      servePort(provided.space, port, 'find', { output: {} });
      const versionId = await storeVersion(request, other, publishPorts(moduleFixture, { space, requires: [{ port, version: 1, optional: true }] }));
      const plan = await planOf(request, other, { operation: 'install', versionId });
      expect(blockersOf(plan), show(plan)).toEqual([]);
      expect(section(plan, 'consent').requires).toEqual([expect.objectContaining({ port, provider: null })]);
      installB = await installPorts(request, other, moduleFixture, { space, requires: [{ port, version: 1, optional: true }] });
      await dropVersionQuietly(request, other, versionId);
      const principal = await principalFor(other, space);
      const error = expectError(await callPort(request, principal, { port, op: 'find', input: {} }), 503, 'PORT_PROVIDER_UNAVAILABLE');
      expect(metaOf(error).reason).toBe('no-provider');
      expect(portCallsOf(provided.space, port, 'find')).toEqual([]);
    } finally {
      await uninstallModule(request, other, installB);
      await uninstallModule(request, admin, provided);
    }
  });
});

test.describe('P4.07 kn-notify on module v2', forSlice('p4/07'), () => {
  test("kn-notify's registry version declares its action, its job and kn-notify.send", async ({ request }) => {
    // C19
    const version = await notifyVersion(request);
    expect(version).toMatchObject({ moduleId: 'kn-notify', source: 'platform', origin: 'distribution' });
    const manifest = isRecord(version.manifest) ? version.manifest : {};
    // The distribution verifier checks this conformance copy byte-for-byte against kn-protocol.
    const pinned = JSON.parse(readFileSync(new URL('../conformance/inputs/kn-notify/kn-module.json', import.meta.url), 'utf8'));
    expect(manifest).toMatchObject({
      id: 'kn-notify',
      tier: 'platform',
      actions: pinned.actions,
      jobs: pinned.jobs,
      provides: pinned.provides,
    });
    expect(manifest.baseUrl, 'a native module has no base URL').toBeUndefined();
  });

  test('the email tool is kn-notify.email, a module tool, and notify.email is gone', async ({ request }) => {
    // C20, C30
    const listed = await call(request, admin, 'GET', '/api/flow-tools?filter[owner]=module:kn-notify');
    expect(listed.status, show(listed)).toBe(200);
    const tools = resourcesOf(listed).map((tool) => tool.attributes);
    expect(tools).toEqual([
      expect.objectContaining({ key: 'kn-notify.email', kind: 'module', owner: 'module:kn-notify' }),
      expect.objectContaining({ key: 'kn-notify.notify', kind: 'module', owner: 'module:kn-notify' }),
    ]);
    const email = tools.find((tool) => tool.key === 'kn-notify.email');
    const errors = Array.isArray(email?.errors) ? email.errors : [];
    expect(errors).toEqual(expect.arrayContaining(['Notify.UnknownTemplate', 'Notify.Invalid', 'Notify.LimitExceeded']));
    expect(errors).not.toContain('Port.Unavailable');
    const old = await call(request, admin, 'GET', '/api/flow-tools?filter[key]=notify.email');
    expect(old.status, show(old)).toBe(200);
    expect(resourcesOf(old)).toEqual([]);
  });

  test("a flow's kn-notify.email step queues its mail with its run and its actor", async ({ request }) => {
    // R6, C20
    const key = freshKey();
    const templateId = await createTemplate(request, admin, key);
    try {
      const to = freshRecipient();
      const run = await runTask(request, admin, 'kn-notify.email', {
        parameters: { 'to.$': '$.input.to', templateKey: key, variables: { 'name.$': '$.input.name' } },
      }, { to, name: 'Ada' });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const listed = await messages(request, admin, `filter[flowRun]=${run.id}`);
      expect(listed).toHaveLength(1);
      expect(listed[0].attributes).toMatchObject({ to, templateKey: key, source: 'flow' });
      expect(relatedId(listed[0], 'sentBy'), "the run's actor").toBe(storedId('usr', await ownId(request)));
    } finally {
      await deleteTemplate(request, admin, templateId);
    }
  });

  test('a module sends mail through kn-notify.send, logged as its own', async ({ request, moduleFixture }) => {
    // R4, C22
    const space = moduleFixture.space('sender');
    const install = await installPorts(request, admin, moduleFixture, { space, requires: [{ port: NOTIFY_SEND, version: 1 }] });
    const key = freshKey();
    const templateId = await createTemplate(request, admin, key);
    try {
      const principal = await principalFor(admin, space);
      const to = freshRecipient();
      const asked = { port: NOTIFY_SEND, op: 'send', input: sendInput(to, key), idempotencyKey: `welcome-${to.split('@')[0]}` };
      const sent = outcomeOf(await callPort(request, principal, asked));
      expect(sent).toMatchObject({ provider: 'kn-notify', outcome: 'output', output: expect.objectContaining({ replayed: false, locale: 'en' }) });
      const id = String((sent.output as Record<string, unknown>).id);
      const logged = await message(request, admin, id);
      expect(logged.attributes).toMatchObject({ to, templateKey: key, source: 'module', module: install.moduleId });
      expect(relatedId(logged, 'sentBy'), "the module's principal").toBe(storedId('usr', install.principalId));
      expect((await messages(request, admin, `filter[module]=${install.moduleId}`)).map((item) => item.id)).toEqual([id]);

      const replayed = outcomeOf(await callPort(request, principal, asked));
      expect(replayed.output).toMatchObject({ id, replayed: true });

      const forged = outcomeOf(await callPort(request, principal, { port: NOTIFY_SEND, op: 'send', input: { ...sendInput(to, key), source: 'kn-identity' } }));
      expect(forged).toMatchObject({ outcome: 'error', error: expect.objectContaining({ name: 'Notify.Invalid' }) });
    } finally {
      await deleteTemplate(request, admin, templateId);
      await uninstallModule(request, admin, install);
    }
  });

  test('a module cannot send a template with a secret variable', async ({ request, moduleFixture }) => {
    // R9, C22: user.invite declares its claim link secret in every variant
    const space = moduleFixture.space('secret');
    const install = await installPorts(request, admin, moduleFixture, { space, requires: [{ port: NOTIFY_SEND, version: 1 }] });
    try {
      const principal = await principalFor(admin, space);
      const to = freshRecipient();
      const refused = outcomeOf(
        await callPort(request, principal, {
          port: NOTIFY_SEND,
          op: 'send',
          input: sendInput(to, 'user.invite', { firstName: 'Ada', actionUrl: 'https://example.com/claim', expiresAt: '2030-01-01T00:00:00Z' }),
        }),
      );
      expect(refused).toMatchObject({ outcome: 'error', error: { name: 'Notify.Invalid', cause: expect.stringContaining('secretVariable at /templateKey') } });
      expect(await messages(request, admin, `filter[module]=${install.moduleId}`)).toEqual([]);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("module mail over the tenant's hourly cap is Notify.LimitExceeded", async ({ request, moduleFixture }) => {
    // C22
    const space = moduleFixture.space('capped');
    const install = await installPorts(request, admin, moduleFixture, { space, requires: [{ port: NOTIFY_SEND, version: 1 }] });
    const key = freshKey();
    const templateId = await createTemplate(request, admin, key);
    let capId: string | null = null;
    try {
      capId = await writeTenantSetting(request, admin, MODULE_MAIL_CAP, (await moduleMailInLastHour(request, admin)) + 1);
      const principal = await principalFor(admin, space);
      const first = outcomeOf(await callPort(request, principal, { port: NOTIFY_SEND, op: 'send', input: sendInput(freshRecipient(), key) }));
      expect(first.outcome, JSON.stringify(first)).toBe('output');
      const second = outcomeOf(await callPort(request, principal, { port: NOTIFY_SEND, op: 'send', input: sendInput(freshRecipient(), key) }));
      expect(second).toMatchObject({ outcome: 'error', error: expect.objectContaining({ name: 'Notify.LimitExceeded' }) });
      expect(Number((second.error as Record<string, unknown>).cause)).toBeGreaterThan(0);
    } finally {
      await deleteTenantSetting(request, admin, capId);
      await deleteTemplate(request, admin, templateId);
      await uninstallModule(request, admin, install);
    }
  });
});
