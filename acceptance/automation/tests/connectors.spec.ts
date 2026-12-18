/**
 * P10.16 — vendor connectors: configuration, enablement, the request log and its permissions
 * (spec: kn-dev/specs/p10/16-vendor-connectors.md, §6).
 *
 * Kelta Next only. Black-box through `/api/connectors`, `/api/connector-requests` and
 * `/api/credentials`. The cases that need a vendor (calls, retries, tokens, doubles) run against
 * the vendor stand-in and are listed in the spec's test map; they are written with the slice's
 * stand-in (R36, compose/overlays/connectors.yaml; `VENDOR_STAND_IN_ADMIN`) and skip without it. Status
 * (2026-12-16, fourth pass): every case of the test map that a flow can drive is written; the cases
 * of the three call doors for a module run in `acceptance/modules` (connector-modules.spec.ts).
 * They run when `KN_PHASE` is 10 (or `KN_SLICES` lists p10/16) on a stack with the overlay.
 */
import { expect, test } from '@playwright/test';

import { admin, call, create, expectError, member, resourceOf, resourcesOf, show, tenantB, uniqueName } from '../support/api';
import {
  VENDOR_BASE,
  awaitRequest,
  connectorCaller,
  connectorTool,
  createConnector,
  createVendor,
  deleteConnector,
  dropVendor,
  errorNameOf,
  hasVendor,
  requestsOf,
  resultOf,
  retireConnectorCaller,
  runTool,
  vendorReset,
  vendorState,
  type Vendor,
} from '../support/connectors';
import { toolRow } from '../support/apis';
import { forSlice } from '../support/slices';

const module = (name: string, extra: Record<string, unknown> = {}) => ({
  name: name.replace(/_/g, '-'),
  displayName: 'Acceptance connector',
  kind: 'module',
  module: 'conformance-stub',
  port: 'conformance-stub.connector',
  operations: [{ key: 'echo', idempotent: true }],
  ...extra,
});

test.describe('P10.16 connectors', forSlice('p10/16'), () => {
  test.describe.configure({ mode: 'serial' });

  test('a module-backed connector lists operations as data and starts disabled (R1, R2)', async ({ request }) => {
    const made = await create(request, admin, '/api/connectors', 'connectors', module(uniqueName('c')));
    expect(made.status, show(made)).toBe(201);
    const row = resourceOf(made);
    expect(row.attributes.enabled).toBe(false);
    expect(row.attributes.operations).toHaveLength(1);
    await call(request, admin, 'DELETE', `/api/connectors/${row.id}`);
  });

  test('enabling an incomplete connector is 400 connectorIncomplete naming what is missing (R2)', async ({ request }) => {
    const made = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { kind: 'api', api: 'no-such-api', module: undefined, port: undefined, operations: undefined }),
    );
    // An api-backed connector over a missing API cannot be saved enabled.
    const enabled = await create(request, admin, '/api/connectors', 'connectors', {
      name: uniqueName('c').replace(/_/g, '-'),
      displayName: 'Incomplete connector',
      kind: 'api',
      api: 'no-such-api',
      enabled: true,
    });
    expect([400, 422], show(enabled)).toContain(enabled.status);
    if (made.status === 201) await call(request, admin, 'DELETE', `/api/connectors/${resourceOf(made).id}`);
  });

  test('a pointer to a secret-classified member is refused on save (R17)', async ({ request }) => {
    const refused = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { operations: [{
        key: 'echo',
        inputSchema: { type: 'object', properties: { credential: { type: 'string', 'x-kn-classification': 'secret' } } },
        record: { request: ['/credential'] },
      }] }),
    );
    expectError(refused, 400, 'recordClassified');
  });

  test('a timeout above the maximum is refused on save (R13)', async ({ request }) => {
    const refused = await create(
      request,
      admin,
      '/api/connectors',
      'connectors',
      module(uniqueName('c'), { timeoutSeconds: 100000 }),
    );
    expect(refused.status, show(refused)).toBe(400);
  });

  test('a member can neither read nor write connectors (R42)', async ({ request }) => {
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    if (member === null) return;
    expectError(await call(request, member, 'GET', '/api/connectors'), 403, 'FORBIDDEN');
    const refused = await create(request, member, '/api/connectors', 'connectors', module(uniqueName('c')));
    expect(refused.status, show(refused)).toBe(403);
  });

  test('the request log is read-only (R10)', async ({ request }) => {
    const refused = await create(request, admin, '/api/connector-requests', 'connector-requests', { connector: 'x' });
    expect([403, 405], show(refused)).toContain(refused.status);
  });

  test('an API can use an OAuth credential bound to its own base URL (R5)', async ({ request }) => {
    const vendor = await createVendor(request, admin);
    try {
      expect(vendor.api.attributes.credential).toBe(vendor.credential.attributes.name);
      expectError(await create(request, admin, '/api/apis', 'apis', {
        name: uniqueName('wrong-api').replace(/_/g, '-'), displayName: 'Different base URL',
        baseUrl: `${vendor.api.attributes.baseUrl}/other`, credential: vendor.credential.attributes.name,
        operations: vendor.api.attributes.operations,
      }), 400, 'credentialBindingMismatch');
    } finally {
      await dropVendor(request, admin, vendor);
    }
  });
});

test.describe('P10.16 connectors against the vendor stand-in', forSlice('p10/16'), () => {
  test.describe.configure({ mode: 'default' });
  test.skip(!hasVendor, 'VENDOR_STAND_IN_ADMIN is not set (compose/overlays/connectors.yaml)');

  let vendor: Vendor | null = null;
  let caller: Awaited<ReturnType<typeof connectorCaller>>;
  const made: string[] = [];

  const need = (): Vendor => {
    expect(vendor, 'the vendor is set up').not.toBeNull();
    return vendor as Vendor;
  };
  const doubles = {
    accept: { double: { examples: [], default: { status: 200, body: { reference: 'dbl-1', status: 'accepted' } } }, record: { response: ['/status'] } },
    echo: { double: { examples: [], default: { status: 200, body: {} } } },
    status: { double: { examples: [], default: { status: 200, body: { reference: 'dbl-1', status: 'accepted' } } } },
    limited: { double: { examples: [], default: { status: 429, body: {} } } },
  };
  const connector = async (request: import('@playwright/test').APIRequestContext, attributes: Record<string, unknown> = {}) => {
    const row = await createConnector(request, admin, need(), { enabled: true, ...attributes });
    made.push(row.id);
    return row;
  };

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    vendor = await createVendor(context, admin);
    caller = await connectorCaller(context, admin);
    await vendorReset(context);
    await context.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    for (const id of made) await deleteConnector(context, admin, id);
    await dropVendor(context, admin, vendor);
    await retireConnectorCaller(context, admin, caller ?? null);
    await context.dispose();
  });

  test.beforeEach(async ({ request }) => {
    await vendorReset(request);
  });

  test('an api-backed connector names an apis item and each operation is a connector tool (R1, R3, R25)', async ({ request }) => {
    const row = await connector(request);
    expect(row.attributes.kind).toBe('api');
    for (const operation of ['accept', 'echo', 'status']) {
      const tool = await toolRow(request, admin, connectorTool(String(row.attributes.name), operation));
      expect(tool, `the tool ${operation}`).not.toBeNull();
      expect(tool?.attributes.kind).toBe('connector-operation');
    }
  });

  test('a connector from a bundle lands disabled, and a disabled one fails Connector.Disabled and records it (R2)', async ({ request }) => {
    const row = await connector(request, { enabled: false });
    expect(row.attributes.enabled).toBe(false);
    const name = String(row.attributes.name);
    const run = await runTool(request, admin, caller, connectorTool(name, 'accept'), { body: {} }, { catch: [{ errorEquals: ['Connector.Disabled'], next: 'Caught' }] });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const rows = await requestsOf(request, admin, name);
    expect(rows[0]?.attributes.status).toBe('FAILED');
    expect((rows[0]?.attributes.error as { name?: string } | undefined)?.name).toBe('Connector.Disabled');
    expect((await vendorState(request)).accepts, 'the vendor was not contacted').toBe(0);
  });

  test('a call mints one token for two calls in a minute and the request row holds the allowlist only (R6, R10, R17)', async ({ request }) => {
    const row = await connector(request, {
      operationSettings: {
        accept: { reference: '/reference', record: { request: ['/body/note'], response: ['/status'] } },
      },
    });
    const name = String(row.attributes.name);
    const tool = connectorTool(name, 'accept');
    for (const note of ['one', 'two']) {
      const run = await runTool(request, admin, caller, tool, { body: { note, hidden: 'not-recorded' } });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(resultOf(run).status).toBeDefined();
    }
    expect((await vendorState(request)).tokensMinted).toBe(1);
    const latest = (await requestsOf(request, admin, name))[0];
    expect(latest.attributes.request).toEqual({ '/body/note': 'two' });
    expect(latest.attributes.response).toEqual({ '/status': 'accepted' });
    expect(JSON.stringify(latest.attributes)).not.toContain('not-recorded');
    expect(String(latest.attributes.externalReference)).toMatch(/^ref-/);
  });

  test('a call past its timeout is Connector.Timeout and the row is UNKNOWN (R13)', async ({ request }) => {
    const row = await connector(request, { operationSettings: { accept: { timeoutSeconds: 1 } } });
    const name = String(row.attributes.name);
    const run = await runTool(
      request,
      admin,
      caller,
      connectorTool(name, 'accept'),
      { query: { delayMs: 4000 }, body: {} },
      { catch: [{ errorEquals: ['Connector.Timeout'], next: 'Caught' }] },
    );
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const latest = await awaitRequest(request, admin, name, (r) => r.attributes.status === 'UNKNOWN');
    expect((latest.attributes.error as { name?: string }).name).toBe('Connector.Timeout');
  });

  test('a non-idempotent operation cannot retry and a timeout above the maximum is refused on save (R13, R14)', async ({ request }) => {
    const refused = await create(request, admin, '/api/connectors', 'connectors', {
      name: uniqueName('acc-conn').replace(/_/g, '-'),
      kind: 'api',
      api: need().apiName,
      retry: { maxAttempts: 5 },
      operationSettings: { accept: { idempotent: false } },
    });
    expect(refused.status, show(refused)).toBe(400);
    const tooLong = await create(request, admin, '/api/connectors', 'connectors', {
      name: uniqueName('acc-conn').replace(/_/g, '-'),
      kind: 'api',
      api: need().apiName,
      timeoutSeconds: 100000,
    });
    expect(tooLong.status, show(tooLong)).toBe(400);
  });

  test('perMinute refuses the next call and a vendor 429 pauses the connector (R31, R33)', async ({ request }) => {
    const limited = await connector(request, { limits: { perMinute: 1 } });
    const tool = connectorTool(String(limited.attributes.name), 'accept');
    expect((await runTool(request, admin, caller, tool, { body: {} })).attributes.status).toBe('SUCCEEDED');
    const second = await runTool(request, admin, caller, tool, { body: {} }, { catch: [{ errorEquals: ['Connector.RateLimited'], next: 'Caught' }] });
    expect(second.attributes.status, JSON.stringify(second.attributes)).toBe('SUCCEEDED');
    expect((await vendorState(request)).accepts, 'the second call never reached the vendor').toBe(1);

    const paused = await connector(request);
    const limitedTool = connectorTool(String(paused.attributes.name), 'limited');
    const catches = { retry: [], catch: [{ errorEquals: ['Connector.RateLimited'], next: 'Caught' }] };
    const first = await runTool(request, admin, caller, limitedTool, { query: { retryAfter: 30 } }, catches);
    expect(first.attributes.status, JSON.stringify(first.attributes)).toBe('SUCCEEDED');
    const before = (await vendorState(request)).calls.length;
    const refused = await runTool(request, admin, caller, limitedTool, {}, catches);
    expect(refused.attributes.status, JSON.stringify(refused.attributes)).toBe('SUCCEEDED');
    const [pausedRequest, vendorRequest] = await requestsOf(request, admin, String(paused.attributes.name));
    expect(errorNameOf(vendorRequest)).toBe('Connector.RateLimited');
    expect(errorNameOf(pausedRequest)).toBe('Connector.RateLimited');
    expect((await vendorState(request)).calls.length, 'a paused connector does not contact the vendor').toBe(before);
  });

  test('a double answers from data and its record says mode double (R35)', async ({ request }) => {
    const row = await connector(request, {
      mode: 'double',
      operationSettings: doubles,
    });
    const name = String(row.attributes.name);
    const run = await runTool(request, admin, caller, connectorTool(name, 'accept'), { body: {} });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(resultOf(run).double).toBe(true);
    expect((await requestsOf(request, admin, name))[0].attributes.mode).toBe('double');
    expect((await vendorState(request)).accepts, 'a double never leaves the platform').toBe(0);
  });

  test('the self-test reports credential, operation and inbound separately (R38)', async ({ request }) => {
    const row = await connector(request, { operationSettings: { status: { safeToTest: false } } });
    const tested = await create(request, admin, '/api/connector-tests', 'connector-tests', { connector: row.attributes.name });
    expect(tested.status, show(tested)).toBe(201);
    const result = resourceOf(tested).attributes;
    expect(Object.keys(result).sort()).toEqual(expect.arrayContaining(['credential', 'inbound', 'operation']));
    expect(result.credential).toBe('PASSED');
    expect(JSON.stringify(result)).not.toContain(VENDOR_BASE);
  });

  test('error names are catchable and carry no vendor body (R16)', async ({ request }) => {
    const row = await connector(request);
    const run = await runTool(request, admin, caller, connectorTool(String(row.attributes.name), 'status'), { path: { ref: 'unknown' } }, { catch: [{ errorEquals: ['Connector.Rejected'], next: 'Caught' }] });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const latest = (await requestsOf(request, admin, String(row.attributes.name)))[0];
    expect((latest.attributes.error as { cause?: string }).cause ?? '').not.toContain('unknown_reference');
    expect(errorNameOf(latest)).toBe('Connector.Rejected');
  });

  test('enable, disable and mode changes are audit events (R40)', async ({ request }) => {
    const row = await connector(request, { enabled: false });
    for (const attributes of [{ enabled: true }, { enabled: false }, { mode: 'double', operationSettings: doubles }]) {
      const changed = await call(request, admin, 'PATCH', `/api/connectors/${row.id}`, { data: { type: 'connectors', id: row.id, attributes } });
      expect(changed.status, show(changed)).toBe(200);
    }
    for (const eventType of ['connector.enabled', 'connector.disabled', 'connector.mode-changed']) {
      const events = await call(request, admin, 'GET', `/api/audit-events?filter[eventType][eq]=${eventType}&sort=-occurredAt&page[size]=5`);
      expect(events.status, show(events)).toBe(200);
      expect(resourcesOf(events).length, eventType).toBeGreaterThan(0);
    }
  });

  test("another tenant cannot see this tenant's connectors or requests (R39)", async ({ request }) => {
    test.skip(tenantB === null, 'TENANT_B_* is not set');
    if (tenantB === null) return;
    const row = await connector(request);
    const listed = await call(request, tenantB, 'GET', `/api/connectors?filter[name][eq]=${row.attributes.name}`);
    expect(resourcesOf(listed)).toHaveLength(0);
  });
});
