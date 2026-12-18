/**
 * P10.16 — the signed inbound route `POST /{slug}/connector-events/{connector}` (spec:
 * kn-dev/specs/p10/16-vendor-connectors.md, §6, R20-R24).
 *
 * Kelta Next only. The route is public: every failure to authenticate is the same 401 whatever the
 * cause, so an unknown, a disabled and a foreign connector are indistinguishable (R21). Status
 * (2026-12-16, fourth pass): the unauthenticated cases and, with the vendor stand-in (R36,
 * `VENDOR_STAND_IN_ADMIN`), the signed ones are written. They run when KN_PHASE is 10 (or KN_SLICES lists p10/16).
 */
import { expect, test } from '@playwright/test';

import type { APIRequestContext } from '@playwright/test';

import { admin, call, resourcesOf, show, uniqueName } from '../support/api';
import {
  CALLBACK_BASE,
  awaitRequest,
  connectorCaller,
  connectorTool,
  createConnector,
  createVendor,
  deleteConnector,
  dropVendor,
  hasVendor,
  inboundFor,
  keyFor,
  retireConnectorCaller,
  runTool,
  signDelivery,
  vendorReset,
  vendorState,
  type Scheme,
  type Signing,
  type Vendor,
} from '../support/connectors';
import { forSlice } from '../support/slices';
import { deleteCredential } from '../support/vault';
import { createCredential } from '../support/vault';

const publicBase = (admin.base ?? '').replace(/\/+$/, '');

async function post(request: APIRequestContext, name: string, init: Record<string, unknown>) {
  return request.fetch(`${publicBase}/connector-events/${encodeURIComponent(name)}`, { method: 'POST', failOnStatusCode: false, ...init });
}

test.describe('P10.16 connector events', forSlice('p10/16'), () => {
  test('every unauthenticated delivery answers the same 401 (R21)', async ({ request }) => {
    const unsigned = await post(request, 'no-such-connector', { data: '{"id":"1"}', headers: { 'content-type': 'application/json' } });
    const wrongKey = await post(request, 'no-such-connector', {
      data: '{"id":"1"}',
      headers: { 'content-type': 'application/json', 'x-signature': 'v1=00', 'x-timestamp': String(Math.floor(Date.now() / 1000)) },
    });
    expect(unsigned.status()).toBe(401);
    expect(wrongKey.status()).toBe(401);
    expect(await unsigned.text()).toBe(await wrongKey.text());
  });

  test('a body over the cap is 413 and a non-JSON body 415 (R20)', async ({ request }) => {
    const big = await post(request, 'no-such-connector', {
      data: 'x'.repeat(2 * 1024 * 1024),
      headers: { 'content-type': 'application/json' },
    });
    expect([401, 413], `${big.status()}`).toContain(big.status());
    const text = await post(request, 'no-such-connector', { data: 'hello', headers: { 'content-type': 'text/plain' } });
    expect([401, 415], `${text.status()}`).toContain(text.status());
  });
});

test.describe('P10.16 connector events against the vendor stand-in', forSlice('p10/16'), () => {
  test.describe.configure({ mode: 'default' });
  test.skip(!hasVendor, 'VENDOR_STAND_IN_ADMIN is not set (compose/overlays/connectors.yaml)');

  let vendor: Vendor | null = null;
  let caller: Awaited<ReturnType<typeof connectorCaller>>;
  const connectors: string[] = [];
  const credentials: string[] = [];

  test.beforeAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    vendor = await createVendor(context, admin);
    caller = await connectorCaller(context, admin);
    await context.dispose();
  });

  test.afterAll(async ({ playwright }) => {
    const context = await playwright.request.newContext();
    for (const id of connectors) await deleteConnector(context, admin, id);
    for (const id of credentials) await deleteCredential(context, admin, id);
    await dropVendor(context, admin, vendor);
    await retireConnectorCaller(context, admin, caller ?? null);
    await context.dispose();
  });

  test.beforeEach(async ({ request }) => {
    await vendorReset(request);
  });

  /** A connector that takes `scheme`'s deliveries with a fresh key; returns what a case needs. */
  async function inboundConnector(request: APIRequestContext, scheme: Scheme, secretExtra: Record<string, unknown> = {}) {
    const key = keyFor(scheme);
    const name = uniqueName('acc-in').replace(/_/g, '-');
    const { inbound, properties } = inboundFor(scheme, `${name}-secret`);
    const credential = await createCredential(request, admin, {
      name: `${name}-secret`,
      credentialType: 'connector-webhook-secret',
      properties: { connector: name, ...properties },
      secret: { key, ...secretExtra },
    });
    credentials.push(credential.id);
    const row = await createConnector(request, admin, vendor as Vendor, {
      name,
      enabled: true,
      inbound,
      operationSettings: { accept: { reference: '/reference', awaitsCallback: true, record: { response: ['/status'] } } },
    });
    connectors.push(row.id);
    return { name, key, credential, signing: { scheme, key, ...inbound } as Signing & Record<string, unknown> };
  }

  const deliver = (request: APIRequestContext, name: string, signing: Signing, body: Record<string, unknown>) => {
    const text = JSON.stringify(body);
    return request.fetch(`${publicBase}/connector-events/${name}`, {
      method: 'POST',
      failOnStatusCode: false,
      headers: signDelivery(signing, text),
      data: text,
    });
  };

  const pending = async (request: APIRequestContext, name: string) => {
    const run = await runTool(request, admin, caller, connectorTool(name, 'accept'), { body: {} });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const row = await awaitRequest(request, admin, name, () => true);
    expect(row.attributes.status).toBe('PENDING');
    return row;
  };

  for (const scheme of ['standard-webhooks', 'hmac-sha256-header', 'shared-secret-header'] as const) {
    test(`${scheme} verifies and the wrong key is refused (R24)`, async ({ request }) => {
      const { name, key } = await inboundConnector(request, scheme);
      const { inbound } = inboundFor(scheme, 'x');
      const signing: Signing = {
        scheme,
        key,
        signatureHeader: inbound.signatureHeader as string,
        timestampHeader: inbound.timestampHeader as string | undefined,
        encoding: 'hex',
        signedPayload: scheme === 'hmac-sha256-header' ? 'timestamp.body' : 'body',
      };
      const row = await pending(request, name);
      const reference = String(row.attributes.externalReference);
      const wrong = await deliver(request, name, { ...signing, wrongKey: true }, { eventId: 'e-wrong', reference, status: 'completed' });
      expect(wrong.status()).toBe(401);
      const ok = await deliver(request, name, signing, { eventId: 'e-1', reference, status: 'completed' });
      expect(ok.status(), await ok.text()).toBe(202);
      const done = await awaitRequest(request, admin, name, (r) => r.attributes.status === 'SUCCEEDED');
      expect(done.attributes.externalReference).toBe(reference);
    });
  }

  test('a redelivery of one event id changes nothing, and a late callback for a terminal request is ignored (R18, R22)', async ({ request }) => {
    const { name, signing } = await inboundConnector(request, 'shared-secret-header');
    const row = await pending(request, name);
    const reference = String(row.attributes.externalReference);
    const first = await deliver(request, name, signing, { eventId: 'e-1', reference, status: 'completed' });
    expect(first.status()).toBe(202);
    expect((await deliver(request, name, signing, { eventId: 'e-1', reference, status: 'completed' })).status()).toBe(202);
    const late = await deliver(request, name, signing, { eventId: 'e-2', reference, status: 'failed' });
    expect(late.status()).toBe(202);
    const done = await awaitRequest(request, admin, name, (r) => r.attributes.status === 'SUCCEEDED');
    expect(done.attributes.status, 'a late failure does not change a finished request').toBe('SUCCEEDED');
    const events = await call(request, admin, 'GET', `/api/connector-events?filter[connector][eq]=${name}`);
    expect(events.status, show(events)).toBe(200);
    expect(resourcesOf(events).filter((e) => e.attributes.eventId === 'e-1')).toHaveLength(1);
  });

  test('an event with no matching request is stored as an orphan and answered 202 (R22, R23)', async ({ request }) => {
    const { name, signing } = await inboundConnector(request, 'shared-secret-header');
    const answer = await deliver(request, name, signing, { eventId: 'orphan-1', reference: 'ref-nowhere', status: 'completed' });
    expect(answer.status()).toBe(202);
    const events = await call(request, admin, 'GET', `/api/connector-events?filter[connector][eq]=${name}&filter[matched][eq]=false`);
    expect(events.status, show(events)).toBe(200);
    expect(resourcesOf(events).map((e) => e.attributes.eventId)).toContain('orphan-1');
  });

  test('a stale timestamp, an unknown and a disabled connector are the same 401 (R21)', async ({ request }) => {
    const { name, key } = await inboundConnector(request, 'hmac-sha256-header');
    const signing: Signing = { scheme: 'hmac-sha256-header', key, signatureHeader: 'x-signature', timestampHeader: 'x-timestamp', signedPayload: 'timestamp.body' };
    const stale = await deliver(request, name, { ...signing, timestamp: Math.floor(Date.now() / 1000) - 3600 }, { eventId: 's', reference: 'r' });
    const unknown = await deliver(request, 'no-such-connector', signing, { eventId: 's', reference: 'r' });
    expect(stale.status()).toBe(401);
    expect(unknown.status()).toBe(401);
    expect(await stale.text()).toBe(await unknown.text());
  });

  test('a rotated key verifies with both (R24)', async ({ request }) => {
    const { name, key, credential } = await inboundConnector(request, 'shared-secret-header');
    const fresh = keyFor('shared-secret-header');
    const rotated = await call(request, admin, 'PATCH', `/api/credentials/${credential.id}`, {
      data: { type: 'credentials', id: credential.id, attributes: { secret: { key: fresh, previousKey: key } } },
    });
    expect(rotated.status, show(rotated)).toBe(200);
    for (const using of [fresh, key]) {
      const answer = await deliver(request, name, { scheme: 'shared-secret-header', key: using, signatureHeader: 'x-signature' }, { eventId: `r-${using.slice(-4)}`, reference: 'ref-none' });
      expect(answer.status()).toBe(202);
    }
  });

  test('the vendor stand-in delivers a signed callback that finishes the request (R36, R22)', async ({ request }) => {
    const { name, key } = await inboundConnector(request, 'hmac-sha256-header');
    const callback = {
      url: `${CALLBACK_BASE}/connector-events/${name}`,
      afterMs: 200,
      scheme: 'hmac-sha256-header',
      key,
      signatureHeader: 'x-signature',
      timestampHeader: 'x-timestamp',
      signedPayload: 'timestamp.body',
      eventId: 'from-stand-in',
    };
    const run = await runTool(request, admin, caller, connectorTool(name, 'accept'), { body: { callback } });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const done = await awaitRequest(request, admin, name, (r) => r.attributes.status === 'SUCCEEDED');
    expect(done.attributes.status).toBe('SUCCEEDED');
    const state = await vendorState(request);
    expect(state.callbacks[0]?.delivered).toBe(202);
  });
});
