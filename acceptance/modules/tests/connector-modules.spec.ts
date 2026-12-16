/**
 * P10.16 module-backed connectors (spec: kn-dev/specs/p10/16-vendor-connectors.md, §6, R4, R23,
 * R29, R30): the conformance stub's port `conformance-stub.connector` (kn-sdk-rust `kn-module-stub`,
 * R37) named by a connector, called by a flow task as the system requester `kn-core`, and
 * reporting an inbound result through `POST /api/connector-inbound` as its install's principal.
 *
 * Kelta Next only. The stub is reached through the module fixture's proxy (support/stub.ts), so
 * every case skips without `CONFORMANCE_STUB_URL`. One install in `beforeAll`, removed in `afterAll`.
 * Status (2026-12-16, fourth pass): written with the slice; runs when KN_PHASE is 10 (or KN_SLICES
 * lists p10/16) on a stack that serves the stub.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, create, resourceOf, resourcesOf, show, uniqueName, until } from '../support/api';
import { awaitInstall, noticesSettled, patchEnabled } from '../support/installs';
import { errorNameOf, outputMember, patchSettings, runTask } from '../support/invocation';
import { forSlice, sliceBuilt } from '../support/slices';
import { STUB_ID, installStub, proxyStub, removeStub, stubCalls, stubUnavailable, type StubInstall } from '../support/stub';
import { expect, test } from '../support/test';

const PORT = 'conformance-stub.connector';
const tool = (connector: string): string => `connector.${connector}.charge`;

test.describe('P10.16 module-backed connectors', forSlice('p10/16'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(!['p4/07', 'p4/10'].every(sliceBuilt), 'needs ports and the module SDK (p4/07, p4/10)');

  let context: APIRequestContext | null = null;
  let stub: StubInstall | null = null;
  const connectors: string[] = [];

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = stubUnavailable(moduleFixture);
    test.skip(why !== null, why ?? '');
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    stub = await installStub(context, admin, proxyStub(moduleFixture));
  });

  test.afterAll(async () => {
    if (context === null) return;
    for (const id of connectors) await call(context, admin, 'DELETE', `/api/connectors/${id}`);
    await removeStub(context, admin, stub);
    await context.dispose();
  });

  /** A connector over the stub's port, enabled; asserts 201. */
  async function connector(request: APIRequestContext, extra: Record<string, unknown> = {}) {
    const name = uniqueName('acc-mod').replace(/_/g, '-');
    const made = await create(request, admin, '/api/connectors', 'connectors', {
      name,
      displayName: 'Acceptance module connector',
      kind: 'module',
      module: STUB_ID,
      port: PORT,
      enabled: true,
      operations: [
        {
          key: 'charge',
          idempotent: true,
          inputSchema: { type: 'object', properties: { amount: { type: 'integer' }, callback: { type: 'boolean' } }, additionalProperties: false },
          record: { response: ['/chargeId'] },
          awaitsCallback: true,
          reference: '/chargeId',
        },
      ],
      ...extra,
    });
    expect(made.status, show(made)).toBe(201);
    const row = resourceOf(made);
    connectors.push(row.id);
    return { id: row.id, name };
  }

  const requestsOf = async (request: APIRequestContext, name: string) => {
    const rows = await call(request, admin, 'GET', `/api/connector-requests?filter[connector][eq]=${name}&sort=-createdAt`);
    expect(rows.status, show(rows)).toBe(200);
    return resourcesOf(rows);
  };

  test('a module provides the connector port and core records the call (R4, R30)', async ({ request }) => {
    const { name } = await connector(request);
    const run = await runTask(request, admin, tool(name), { parameters: { amount: 100 } });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const result = outputMember(run, 'result') as Record<string, unknown> | undefined;
    expect(result?.status).toBe('PENDING');
    const row = (await requestsOf(request, name))[0];
    expect(row.attributes.callerKind).toBe('flow');
    expect(String(row.attributes.externalReference)).toMatch(/^stub-/);
    const calls = await stubCalls(request, admin, 'port', 'connector');
    expect(calls.length).toBeGreaterThan(0);
  });

  test('a module reports an inbound result through connector-inbound (R23)', async ({ request }) => {
    const { name } = await connector(request, { allowedCallers: { flows: true, modules: [STUB_ID] } });
    const changed = await patchSettings(request, admin, (stub as StubInstall).installId, { connector: name });
    expect(changed.status, show(changed)).toBe(200);
    const run = await runTask(request, admin, tool(name), { parameters: { amount: 100, callback: true } });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const done = await until(
      () => requestsOf(request, name),
      (rows) => rows[0]?.attributes.status === 'SUCCEEDED',
      60_000,
    );
    expect(done[0].attributes.status).toBe('SUCCEEDED');
  });

  test('a module not listed is 403 on connector-inbound (R29)', async ({ request }) => {
    const { name } = await connector(request, { allowedCallers: { flows: true, modules: [] } });
    const changed = await patchSettings(request, admin, (stub as StubInstall).installId, { connector: name });
    expect(changed.status, show(changed)).toBe(200);
    const run = await runTask(request, admin, tool(name), { parameters: { amount: 100, callback: true }, catchErrors: ['Connector.Unavailable'] });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(errorNameOf(run)).toBe('Connector.Unavailable');
    const rows = await requestsOf(request, name);
    expect(rows.every((r) => r.attributes.status !== 'SUCCEEDED')).toBe(true);
  });

  test('a provider that is down is Connector.Unavailable (R4)', async ({ request }) => {
    const { name } = await connector(request);
    const off = await patchEnabled(request, admin, (stub as StubInstall).installId, false);
    expect(off.status, show(off)).toBe(200);
    try {
      const run = await runTask(request, admin, tool(name), { parameters: { amount: 100 }, catchErrors: ['Connector.Unavailable'] });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(errorNameOf(run)).toBe('Connector.Unavailable');
    } finally {
      const on = await patchEnabled(request, admin, (stub as StubInstall).installId, true);
      expect(on.status, show(on)).toBe(200);
      await awaitInstall(request, admin, (stub as StubInstall).installId, (a) => a.status === 'active' && noticesSettled(a));
    }
  });
});
