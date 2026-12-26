/**
 * P4.02 helpers: signed calls the fixture received, the signing-key routes, scratch collections and
 * a WebSocket upgrade probe (spec kn-dev specs/p4/02-service-principals.md). Not a test file.
 * Tokens are never printed: every token a case sends is registered as a run secret.
 *
 * Environment:
 *   OIDC_ISSUER  optional. Tenant A's issuer, `{issuer base}/{tenant A slug}`. The checks against
 *                the public token endpoint, discovery and userinfo skip without it.
 */
import { withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { fixtureCall, settle } from './no-ui';
import { sliceBuilt } from './slices';
import { request as httpRequest } from 'node:http';
import { request as httpsRequest } from 'node:https';
import { randomBytes } from 'node:crypto';

import { expect, type APIRequestContext } from '@playwright/test';

import { call, create, resourceOf, resourcesOf, show, sleep, uniqueName, until, type Client, type Resource } from './api';
import type { FixtureSpace, RecordedRequest } from './module-fixture.mjs';
import { assertionOf } from './module-call';
import { registerSecret } from './run-secrets';

function optional(name: string): string | null {
  const value = process.env[name];
  return value === undefined || value.trim() === '' ? null : value.trim().replace(/\/+$/, '');
}

export const oidcIssuer: string | null = optional('OIDC_ISSUER');

/** The calls `space` received that carry an assertion, oldest first. */
export function signedCalls(space: FixtureSpace): RecordedRequest[] {
  return space.requests().filter((received) => assertionOf(received) !== null);
}

/** Waits until `space` has received more than `after` signed calls; returns them all. */
export async function awaitSignedCalls(space: FixtureSpace, after = 0, timeoutMs = 60_000): Promise<RecordedRequest[]> {
  const deadline = Date.now() + timeoutMs;
  while (signedCalls(space).length <= after && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
  }
  const calls = signedCalls(space);
  expect(calls.length, `signed calls to ${space.prefix} after ${after}`).toBeGreaterThan(after);
  return calls;
}

/** A client that calls tenant A's API with a principal token. */
export function principalClient(base: string, token: string): Client {
  return { label: 'service principal', base, token: registerSecret(token) };
}

export type Purpose = 'module-call' | 'principal-grant';

export interface SigningKey {
  readonly id: string;
  readonly purpose: Purpose;
  readonly kid: string;
  readonly state: 'next' | 'current' | 'previous';
  readonly attributes: Record<string, unknown>;
}

/** Every `module-signing-keys` resource, as the platform admin reads them (C5). */
export async function signingKeys(request: APIRequestContext, platform: Client): Promise<SigningKey[]> {
  const listed = await call(request, platform, 'GET', '/api/admin/module-signing-keys');
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).map((resource: Resource) => ({
    id: resource.id,
    purpose: resource.attributes.purpose as Purpose,
    kid: String(resource.attributes.kid),
    state: resource.attributes.state as SigningKey['state'],
    attributes: resource.attributes,
  }));
}

/** The kid of `purpose`'s key in `state`, or null. */
export function kidIn(keys: readonly SigningKey[], purpose: Purpose, state: SigningKey['state']): string | null {
  return keys.find((key) => key.purpose === purpose && key.state === state)?.kid ?? null;
}

export interface Rotation {
  readonly id: string;
  readonly location: string | undefined;
  readonly activatedKid: string;
  readonly retiredKid: string | null;
  readonly discardedKids: readonly string[];
  readonly nextKid: string;
  readonly attributes: Record<string, unknown>;
}

/**
 * `POST /api/admin/module-signing-key-rotations`; asserts `201` and returns the rotation (C5). A
 * normal rotation retries a `409` for up to 4 min (`modules.signing.min-rotation-interval-seconds`
 * is at most 3600, default 60).
 */
export async function rotate(
  request: APIRequestContext,
  platform: Client,
  purpose: Purpose,
  emergency = false,
): Promise<Rotation> {
  // A normal rotation soon after the last one is refused (C3, `409` ROTATION_TOO_SOON): wait it out.
  const send = () =>
    create(request, platform, '/api/admin/module-signing-key-rotations', 'module-signing-key-rotations', {
      purpose,
      emergency,
      reason: 'acceptance p4/02',
    });
  const deadline = Date.now() + 4 * 60_000;
  let rotated = await send();
  while (rotated.status === 409 && !emergency && Date.now() < deadline) {
    await sleep(5_000);
    rotated = await send();
  }
  expect(rotated.status, show(rotated)).toBe(201);
  const resource = resourceOf(rotated);
  const attributes = resource.attributes;
  return {
    id: resource.id,
    location: rotated.headers.location,
    activatedKid: String(attributes.activatedKid),
    retiredKid: typeof attributes.retiredKid === 'string' ? attributes.retiredKid : null,
    discardedKids: Array.isArray(attributes.discardedKids) ? attributes.discardedKids.map(String) : [],
    nextKid: String(attributes.nextKid),
    attributes,
  };
}

export interface Scratch {
  readonly id: string;
  readonly name: string;
  readonly recordAccessGrant?: string;
}

/** A user collection with one `STRING` field `label`, once its record route answers. */
export async function scratchCollection(request: APIRequestContext, client: Client, access: RecordAccess = { canRead: true }, name = uniqueName('acc_p402')): Promise<Scratch> {
  const created = await withCollectionPrefix(name, (idPrefix) => create(request, client, '/api/collections', 'collections', { name, displayName: `Acc ${name}`, idPrefix }));
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const recordAccessGrant = await grantOwnedRecordAccess(fixtureCall(request, client), settle,
    sliceBuilt('p2/14'), { id, name }, access);
  const field = await create(
    request,
    client,
    '/api/fields',
    'fields',
    { name: 'label', displayName: 'Label', fieldType: 'STRING' },
    { collectionId: { data: { type: 'collections', id } } },
  );
  expect(field.status, show(field)).toBe(201);
  const ready = await until(() => call(request, client, 'GET', `/api/${name}?page[size]=1`), (r) => r.status === 200, 60_000);
  expect(ready.status, show(ready)).toBe(200);
  return { id, name, recordAccessGrant };
}

/** Deletes a scratch collection; any status is accepted (cleanup). */
export async function dropScratch(request: APIRequestContext, client: Client, scratch: Scratch | null): Promise<void> {
  if (scratch === null) return;
  try {
    if (scratch.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(fixtureCall(request, client), settle, scratch.recordAccessGrant);
  } finally {
    await call(request, client, 'DELETE', `/api/collections/${scratch.id}?confirmDestructive=true`);
  }
}

/**
 * Opens tenant A's realtime socket (spec p2/02) with `token` in `Authorization` and answers the
 * handshake's status: `101` when it was accepted (the socket is closed at once).
 */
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

/** The last path segment of `API_BASE_URL`: tenant A's slug. */
export function tenantSlug(base: string): string {
  const segments = new URL(base).pathname.split('/').filter((segment) => segment !== '');
  return segments[segments.length - 1] ?? '';
}
