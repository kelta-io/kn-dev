/**
 * Helpers for the connector cases (spec p10/16 §6): the vendor stand-in (compose/vendor-stand-in,
 * R36), a connector over an API at its host, and a flow that calls an operation. Not a test file.
 *
 * Environment (besides support/api.ts):
 *   VENDOR_STAND_IN_ADMIN  the stand-in's admin API (plain HTTP), e.g. http://127.0.0.1:8031
 *                          (compose/overlays/connectors.yaml). The cases that need a vendor skip
 *                          without it.
 *   VENDOR_STAND_IN_HOST   the vendor's host as the stack reaches it (default `vendor.stand-in.test`).
 *   VENDOR_CALLBACK_BASE   the tenant's API base as the *stand-in* reaches core, up to the tenant
 *                          slug (default `http://kn:8080/<slug of API_BASE_URL>`): where it sends
 *                          a signed callback to `/connector-events/<connector>`.
 *   VENDOR_CLIENT_ID, VENDOR_CLIENT_SECRET  the stand-in's OAuth 2.0 client (defaults
 *                          `stand-in-client` / `stand-in-secret`).
 */
import { createHmac, randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  create,
  dropScratch,
  scratchCollection,
  resourceOf,
  resourcesOf,
  show,
  uniqueName,
  until,
  update,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
} from './api';
import { callDefinition, createApi, deleteApi, deleteEgressHost } from './apis';
import { createCredential, deleteCredential } from './vault';
import { createFlow, deleteFlow, finishedRun, outputOf, errorNameOf, runSteps } from './flows';
import { grantProfile } from './bulk';
import { registerSecret } from './run-secrets';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim();
}

export const VENDOR_ADMIN = (optional('VENDOR_STAND_IN_ADMIN') ?? '').replace(/\/+$/, '');
export const VENDOR_HOST = optional('VENDOR_STAND_IN_HOST') ?? 'vendor.stand-in.test';
export const VENDOR_BASE = `https://${VENDOR_HOST}`;
export const VENDOR_CLIENT_ID = optional('VENDOR_CLIENT_ID') ?? 'stand-in-client';
export const VENDOR_CLIENT_SECRET = optional('VENDOR_CLIENT_SECRET') ?? 'stand-in-secret';
export const hasVendor = VENDOR_ADMIN !== '';

/** The tenant's slug, the last segment of API_BASE_URL. */
export function slugOf(client: Client): string {
  return client.base.split('/').filter(Boolean).pop() ?? '';
}

export const CALLBACK_BASE = (optional('VENDOR_CALLBACK_BASE') ?? `http://kn:8080/${slugOf(admin)}`).replace(/\/+$/, '');

export interface VendorState {
  readonly accepts: number;
  readonly tokensMinted: number;
  readonly effects: Record<string, number>;
  readonly references: Record<string, { status: string }>;
  readonly callbacks: { reference: string; status: string; delivered: number | string | null }[];
  readonly calls: { method: string; path: string; status: number; idempotencyKey?: string }[];
}

export async function vendorState(request: APIRequestContext): Promise<VendorState> {
  const answer = await request.get(`${VENDOR_ADMIN}/_admin/state`);
  expect(answer.status()).toBe(200);
  return (await answer.json()) as VendorState;
}

export async function vendorReset(request: APIRequestContext): Promise<void> {
  expect((await request.post(`${VENDOR_ADMIN}/_admin/reset`)).status()).toBe(200);
}

/** Approves the vendor's host for the tenant; returns the item (existing or new). */
export async function approveVendorHost(request: APIRequestContext, client: Client): Promise<Resource> {
  const existing = await call(request, client, 'GET', `/api/egress-hosts?filter[host][eq]=${VENDOR_HOST}`);
  expect(existing.status, show(existing)).toBe(200);
  const rows = resourcesOf(existing);
  if (rows.length > 0) return rows[0];
  const created = await create(request, client, '/api/egress-hosts', 'egress-hosts', {
    host: VENDOR_HOST,
    description: 'Acceptance vendor stand-in',
  });
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created);
}

/** The stand-in's operations as an `apis` item holds them. */
export function vendorOperations(): Record<string, unknown>[] {
  const json = { type: 'object' };
  return [
    {
      key: 'accept',
      displayName: 'Accept',
      method: 'POST',
      path: '/accept',
      parameters: {
        query: {
          type: 'object',
          properties: { failTimes: { type: 'integer' }, delayMs: { type: 'integer' }, retryAfter: { type: 'integer' }, failKey: { type: 'string' } },
        },
      },
      body: { type: 'object' },
      response: { schema: json },
    },
    {
      key: 'echo',
      displayName: 'Echo idempotent',
      method: 'POST',
      path: '/echo-idempotent',
      body: { type: 'object' },
      response: { schema: json },
    },
    {
      key: 'status',
      displayName: 'Status',
      method: 'GET',
      path: '/status/{ref}',
      parameters: { path: { type: 'object', required: ['ref'], properties: { ref: { type: 'string' } } } },
      response: { schema: json },
    },
    {
      key: 'limited',
      displayName: 'Rate limited',
      method: 'GET',
      path: '/rate-limited',
      parameters: { query: { type: 'object', properties: { retryAfter: { type: 'integer' } } } },
      response: { schema: json },
    },
  ];
}

export interface Vendor {
  readonly host: Resource;
  readonly credential: Resource;
  readonly api: Resource;
  readonly apiName: string;
}

/** An OAuth 2.0 credential for the stand-in, an `apis` item over it, and the host approved. */
export async function createVendor(request: APIRequestContext, client: Client, prefix = 'acc-vendor'): Promise<Vendor> {
  const host = await approveVendorHost(request, client);
  const credential = await createCredential(request, client, {
    credentialType: 'oauth2-client-credentials',
    properties: {
      tokenUrl: `${VENDOR_BASE}/oauth/token`,
      clientId: VENDOR_CLIENT_ID,
      apiBaseUrl: VENDOR_BASE,
    },
    secret: { clientSecret: VENDOR_CLIENT_SECRET },
  });
  const name = uniqueName(prefix).replace(/_/g, '-');
  const api = await createApi(request, client, {
    name,
    baseUrl: VENDOR_BASE,
    credential: credential.attributes.name,
    operations: vendorOperations(),
  });
  return { host, credential, api, apiName: name };
}

export async function dropVendor(request: APIRequestContext, client: Client, vendor: Vendor | null): Promise<void> {
  if (vendor === null) return;
  await deleteApi(request, client, vendor.api.id);
  await deleteCredential(request, client, vendor.credential.id);
}

export function postConnector(request: APIRequestContext, client: Client, attributes: Record<string, unknown>): Promise<ApiResult> {
  return create(request, client, '/api/connectors', 'connectors', {
    name: uniqueName('acc-conn').replace(/_/g, '-'),
    displayName: 'Acceptance connector',
    ...attributes,
  });
}

/** An api-backed connector over `vendor`, enabled; asserts 201. */
export async function createConnector(
  request: APIRequestContext,
  client: Client,
  vendor: Vendor,
  attributes: Record<string, unknown> = {},
): Promise<Resource> {
  const made = await postConnector(request, client, { kind: 'api', api: vendor.apiName, ...attributes });
  expect(made.status, show(made)).toBe(201);
  return resourceOf(made);
}

export async function deleteConnector(request: APIRequestContext, client: Client, id: string): Promise<void> {
  await call(request, client, 'DELETE', `/api/connectors/${id}`);
}

export const connectorTool = (connector: string, operation: string): string => `connector.${connector}.${operation}`;

interface ConnectorCaller {
  readonly id: string;
  readonly profile: string;
  readonly client: Client;
  readonly collection: Scratch;
  readonly record: string;
}

export async function connectorCaller(request: APIRequestContext, client: Client): Promise<ConnectorCaller> {
  const profile = uniqueName('Vendor caller');
  const made = await create(request, client, '/api/profiles', 'profiles', { name: profile });
  expect(made.status, show(made)).toBe(201);
  const profileId = resourceOf(made).id;
  const relationships = { profileId: { data: { type: 'profiles', id: profileId } } };
  for (const permissionName of ['API_ACCESS', 'CALL_CONNECTORS']) {
    const grant = await create(request, client, '/api/profile-system-permissions', 'profile-system-permissions', {
      permissionName,
    }, relationships);
    expect(grant.status, show(grant)).toBe(201);
  }
  const caller = await create(request, client, '/api/users', 'users', {
    email: `${uniqueName('acc-vendor-caller').replace(/_/g, '-')}@example.test`, userType: 'INTERNAL', status: 'ACTIVE',
  }, relationships);
  expect(caller.status, show(caller)).toBe(201);
  const id = resourceOf(caller).id;
  const minted = await create(request, client, `/api/admin/users/${id}/tokens`, 'personal-access-tokens', {
    name: uniqueName('acc-connector-caller'), expiresAt: new Date(Date.now() + 86_400_000).toISOString(),
  });
  expect(minted.status, 'mint the connector caller a PAT').toBe(201);
  const actor = { label: 'connector caller', base: client.base, token: registerSecret(String(resourceOf(minted).attributes.token)) };
  const collection = await scratchCollection(request, client, [{ name: 'title', type: 'STRING' }]);
  await grantProfile(request, client, profileId, collection, { canRead: true }, actor);
  const madeRecord = await create(request, client, `/api/${collection.name}`, collection.name, { title: 'Vendor call fixture' });
  expect(madeRecord.status, show(madeRecord)).toBe(201);
  return { id, profile, client: actor, collection, record: resourceOf(madeRecord).id };
}

export async function retireConnectorCaller(request: APIRequestContext, client: Client, caller: ConnectorCaller | null) {
  if (caller === null) return;
  await update(request, client, `/api/users/${caller.id}`, 'users', caller.id, { status: 'INACTIVE' });
  await dropScratch(request, client, caller.collection);
}

/** The admin authors the flow. Its authorized launcher runs it about the test record. */
export async function runTool(
  request: APIRequestContext,
  client: Client,
  caller: ConnectorCaller,
  tool: string,
  parameters: Record<string, unknown>,
  task: Record<string, unknown> = {},
): Promise<Resource> {
  const flow = await createFlow(request, client, {
    trigger: { type: 'manual', config: {
      collection: caller.collection.name, launchers: { profiles: [caller.profile], recordAccess: 'read' },
    } },
    definition: callDefinition(tool, parameters, task),
  });
  try {
    const started = await create(request, caller.client, '/api/flow-runs', 'flow-runs', { input: {} }, {
      flow: { data: { type: 'flows', id: flow.id } },
      record: { data: { type: caller.collection.name, id: caller.record } },
    });
    expect(started.status, show(started)).toBe(201);
    return await finishedRun(request, client, resourceOf(started).id);
  } finally {
    await update(request, client, `/api/flows/${flow.id}`, 'flows', flow.id, { active: false });
    await deleteFlow(request, client, flow.id);
  }
}

/** The result member of a run that called a connector tool. */
export function resultOf(run: Resource): Record<string, unknown> {
  const output = outputOf(run);
  const result = output.result;
  return typeof result === 'object' && result !== null ? (result as Record<string, unknown>) : {};
}

/** The request rows of a connector, newest first. */
export async function requestsOf(request: APIRequestContext, client: Client, connector: string): Promise<Resource[]> {
  const result = await call(request, client, 'GET', `/api/connector-requests?filter[connector][eq]=${connector}&sort=-createdAt`);
  expect(result.status, show(result)).toBe(200);
  return resourcesOf(result);
}

/** Waits for the newest request of `connector` to satisfy `accept`. */
export async function awaitRequest(
  request: APIRequestContext,
  client: Client,
  connector: string,
  accept: (row: Resource) => boolean,
): Promise<Resource> {
  const rows = await until(
    () => requestsOf(request, client, connector),
    (found) => found.length > 0 && accept(found[0]),
    RUN_WAIT_MS,
  );
  expect(rows.length, `no request of ${connector}`).toBeGreaterThan(0);
  expect(accept(rows[0]), `request of ${connector} ended in ${String(rows[0].attributes.status)}`).toBe(true);
  return rows[0];
}

export { errorNameOf, runSteps, deleteEgressHost };

// ---------------------------------------------------------------------------------------------
// Inbound deliveries (R20-R24): the signature the stand-in's `sign` makes, for a delivery the
// case posts itself.
// ---------------------------------------------------------------------------------------------


export type Scheme = 'standard-webhooks' | 'hmac-sha256-header' | 'shared-secret-header';

export interface Signing {
  readonly scheme: Scheme;
  readonly key: string;
  readonly signatureHeader?: string;
  readonly timestampHeader?: string;
  readonly encoding?: 'hex' | 'base64';
  readonly signedPayload?: 'body' | 'timestamp.body';
  readonly wrongKey?: boolean;
  /** Unix seconds; default now. */
  readonly timestamp?: number;
}

/** The headers of a delivery of `body` signed as `signing`. */
export function signDelivery(signing: Signing, body: string): Record<string, string> {
  const stamp = String(signing.timestamp ?? Math.floor(Date.now() / 1000));
  const key = signing.wrongKey ? `wrong-${signing.key}` : signing.key;
  const headers: Record<string, string> = { 'content-type': 'application/json' };
  if (signing.scheme === 'standard-webhooks') {
    const id = `msg_${randomBytes(6).toString('hex')}`;
    const raw = key.startsWith('whsec_') ? key.slice(6) : key;
    headers['webhook-id'] = id;
    headers['webhook-timestamp'] = stamp;
    headers['webhook-signature'] = `v1,${createHmac('sha256', Buffer.from(raw, 'base64')).update(`${id}.${stamp}.${body}`).digest('base64')}`;
  } else if (signing.scheme === 'hmac-sha256-header') {
    const payload = signing.signedPayload === 'timestamp.body' ? `${stamp}.${body}` : body;
    headers[signing.signatureHeader ?? 'x-signature'] = createHmac('sha256', key)
      .update(payload)
      .digest(signing.encoding === 'base64' ? 'base64' : 'hex');
    if (signing.signedPayload === 'timestamp.body') headers[signing.timestampHeader ?? 'x-timestamp'] = stamp;
  } else {
    headers[signing.signatureHeader ?? 'x-signature'] = key;
  }
  return headers;
}

/** The inbound member of a connector for `scheme`, and the credential properties that go with it. */
export function inboundFor(scheme: Scheme, secretName: string): { inbound: Record<string, unknown>; properties: Record<string, unknown> } {
  const base = {
    enabled: true,
    scheme,
    secret: secretName,
    toleranceSeconds: 300,
    eventIdPath: '/eventId',
    referencePath: '/reference',
    statusPath: '/status',
    statusMap: { completed: 'SUCCEEDED', failed: 'FAILED', working: 'PENDING' },
  };
  if (scheme === 'standard-webhooks') {
    return { inbound: { ...base, signatureHeader: 'webhook-signature', timestampHeader: 'webhook-timestamp' }, properties: { scheme, signedPayload: 'body' } };
  }
  if (scheme === 'hmac-sha256-header') {
    return {
      inbound: { ...base, signatureHeader: 'x-signature', timestampHeader: 'x-timestamp' },
      properties: { scheme, encoding: 'hex', signedPayload: 'timestamp.body' },
    };
  }
  return { inbound: { ...base, signatureHeader: 'x-signature' }, properties: { scheme } };
}

/** A key that suits `scheme`. */
export function keyFor(scheme: Scheme): string {
  return scheme === 'standard-webhooks' ? `whsec_${randomBytes(24).toString('base64')}` : `k-${randomBytes(16).toString('hex')}`;
}
